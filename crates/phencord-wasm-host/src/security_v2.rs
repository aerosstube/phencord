//! ABI v2 URL scheme, SSRF, Discord CDN attachment, and confirm-policy security guards.

#![forbid(unsafe_code)]

use std::net::{Ipv4Addr, Ipv6Addr};

use phencord_sdk::types::HostError;
use phencord_sdk::types_v2::{UrlConfirmPolicy, UrlConfirmPrompt, UrlVerdict};

use crate::limits::CallBudget;

/// Budget for `guest-urls::evaluate-open-url`, menus, mouse, composer, and async callbacks.
pub const BUDGET_V2_EVENT: CallBudget = CallBudget {
    fuel: 500_000,
    epoch_ticks: 5,
};
/// Budget for frame-bound `guest-ui-tap::{on-ui,on-ui-text}` callbacks.
pub const BUDGET_UI_FRAME: CallBudget = CallBudget {
    fuel: 250_000,
    epoch_ticks: 2,
};

pub const MAX_URL_BYTES: usize = 2_048;
pub const MAX_LISTENBRAINZ_URL_BYTES: usize = 256;
pub const MAX_TRUSTED_DOMAINS: usize = 128;
pub const MAX_ATTACHMENT_BYTES: usize = 512 * 1024;
pub const MAX_REST_INTERCEPT_BODY_BYTES: usize = 256 * 1024;
pub const MAX_COMPOSER_INSERT_BYTES: usize = 4 * 1024;
pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
pub const MAX_PANEL_SNAPSHOT_BYTES: usize = 32 * 1024;
pub const MAX_PANELS: usize = 4;
pub const MAX_STORE_READ_BATCH: usize = 16;
pub const MAX_IN_FLIGHT_REQUESTS: usize = 8;

/// Immutable host-compiled allowlist of non-HTTPS external application schemes.
pub const ALLOWED_APP_SCHEMES: &[&str] = &[
    "spotify",
    "steam",
    "epicgames",
    "tidal",
    "itunes",
    "applemusic",
    "vscode",
    "vscodium",
    "obsidian",
    "notion",
    "figma",
    "linear",
    "zoommtg",
    "tg",
    "mailto",
];

/// Hard-blocked schemes that can never be rewritten, trusted, or launched.
pub const BLOCKED_URL_SCHEMES: &[&str] = &[
    "file",
    "javascript",
    "data",
    "vbscript",
    "smb",
    "shell",
    "ms-msdt",
    "search-ms",
    "applescript",
];

/// Exact Discord CDN hostnames permitted for `host-rest::fetch-attachment`.
pub const ALLOWED_ATTACHMENT_HOSTS: &[&str] = &["cdn.discordapp.com", "media.discordapp.net"];

/// Parsed ASCII scheme, optional host, and optional port extracted from a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl<'a> {
    pub scheme: String,
    pub host: Option<&'a str>,
    pub port: Option<u16>,
    pub has_userinfo: bool,
}

/// Validates and parses an absolute URL, rejecting control chars, UNC paths, and overlong strings.
pub fn parse_safe_url(raw: &str, max_bytes: usize) -> Result<ParsedUrl<'_>, HostError> {
    if raw.is_empty() || raw.len() > max_bytes {
        return Err(if raw.is_empty() {
            HostError::InvalidArgument
        } else {
            HostError::LimitExceeded
        });
    }
    if raw.bytes().any(|b| b <= 0x1F || b == 0x7F) || raw.starts_with(r"\\") || raw.starts_with("//")
    {
        return Err(HostError::InvalidArgument);
    }
    let Some((raw_scheme, after_scheme)) = raw.split_once(':') else {
        return Err(HostError::InvalidArgument);
    };
    if raw_scheme.is_empty()
        || !raw_scheme.bytes().enumerate().all(|(i, b)| {
            if i == 0 {
                b.is_ascii_alphabetic()
            } else {
                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')
            }
        })
    {
        return Err(HostError::InvalidArgument);
    }
    let scheme = raw_scheme.to_ascii_lowercase();
    if BLOCKED_URL_SCHEMES.contains(&scheme.as_str()) {
        return Err(HostError::InvalidArgument);
    }

    let Some(rest) = after_scheme.strip_prefix("//") else {
        return Ok(ParsedUrl {
            scheme,
            host: None,
            port: None,
            has_userinfo: false,
        });
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('\\') {
        return Err(HostError::InvalidArgument);
    }

    let (has_userinfo, host_port) = match authority.rsplit_once('@') {
        Some((_, hp)) => (true, hp),
        None => (false, authority),
    };
    let (host, port) = parse_host_port(host_port)?;
    Ok(ParsedUrl {
        scheme,
        host: Some(host),
        port,
        has_userinfo,
    })
}

fn parse_host_port(host_port: &str) -> Result<(&str, Option<u16>), HostError> {
    if host_port.is_empty() {
        return Err(HostError::InvalidArgument);
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let Some((inner, tail)) = rest.split_once(']') else {
            return Err(HostError::InvalidArgument);
        };
        if inner.is_empty() {
            return Err(HostError::InvalidArgument);
        }
        let port = parse_optional_port(tail)?;
        return Ok((inner, port));
    }
    match host_port.split_once(':') {
        Some((host, port_str)) => {
            if host.is_empty() || port_str.contains(':') {
                return Err(HostError::InvalidArgument);
            }
            let port = parse_optional_port(&format!(":{port_str}"))?;
            Ok((host, port))
        }
        None => Ok((host_port, None)),
    }
}

fn parse_optional_port(tail: &str) -> Result<Option<u16>, HostError> {
    if tail.is_empty() {
        return Ok(None);
    }
    let Some(digits) = tail.strip_prefix(':') else {
        return Err(HostError::InvalidArgument);
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(HostError::InvalidArgument);
    }
    let port = digits.parse::<u16>().map_err(|_| HostError::InvalidArgument)?;
    if port == 0 {
        return Err(HostError::InvalidArgument);
    }
    Ok(Some(port))
}

/// Returns `true` when `ipv4` is loopback, RFC1918, link-local, CGNAT, multicast, unspecified, or reserved.
pub fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || a >= 224
}

/// Returns `true` when `ipv6` is loopback, unspecified, ULA, link-local, multicast, or blocked IPv4-mapped.
pub fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    let seg0 = ip.segments()[0];
    if (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80 {
        return true;
    }
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(mapped);
    }
    false
}

/// Rejects localhost, `.local`, `.internal`, non-canonical numeric IPv4 encodings, and private IPs.
pub fn is_public_hostname(raw_host: &str) -> bool {
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return false;
    }
    if let Ok(ip6) = host.parse::<Ipv6Addr>() {
        return !is_blocked_ipv6(ip6);
    }
    if let Ok(ip4) = host.parse::<Ipv4Addr>() {
        return !is_blocked_ipv4(ip4);
    }
    if host.contains(':') {
        return false;
    }
    // Reject hex, octal, or single-integer IPv4 obfuscations (e.g. 0x7f000001, 2130706433, 0177.0.0.1).
    let labels: Vec<&str> = host.split('.').collect();
    if labels.iter().any(|l| {
        l.is_empty()
            || l.len() > 63
            || l.starts_with('-')
            || l.ends_with('-')
            || !l
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return false;
    }
    if let Some(last) = labels.last() {
        let all_digits = last.bytes().all(|b| b.is_ascii_digit());
        let looks_hex = last.starts_with("0x")
            && last.len() > 2
            && last[2..].bytes().all(|b| b.is_ascii_hexdigit());
        if all_digits || looks_hex {
            return false;
        }
    }
    true
}

/// Validates a public `https://` URL with no embedded userinfo and full SSRF blocking.
pub fn validate_public_https_url(raw: &str, max_bytes: usize) -> Result<String, HostError> {
    let parsed = parse_safe_url(raw, max_bytes)?;
    if parsed.scheme != "https" || parsed.has_userinfo {
        return Err(HostError::InvalidArgument);
    }
    let Some(host) = parsed.host else {
        return Err(HostError::InvalidArgument);
    };
    if !is_public_hostname(host) {
        return Err(HostError::InvalidArgument);
    }
    Ok(raw.to_owned())
}

/// Validates an external URL allowed for `open-url` (`https` public host or allowlisted app scheme).
pub fn validate_open_url(raw: &str) -> Result<(), HostError> {
    let parsed = parse_safe_url(raw, MAX_URL_BYTES)?;
    if parsed.scheme == "https" {
        if parsed.has_userinfo {
            return Err(HostError::InvalidArgument);
        }
        let Some(host) = parsed.host else {
            return Err(HostError::InvalidArgument);
        };
        if !is_public_hostname(host) {
            return Err(HostError::InvalidArgument);
        }
        return Ok(());
    }
    if ALLOWED_APP_SCHEMES.contains(&parsed.scheme.as_str()) {
        return Ok(());
    }
    Err(HostError::InvalidArgument)
}

/// Re-validates a guest `UrlVerdict`, downgrading invalid rewrites or prompts to `Block`.
pub fn validate_url_verdict(verdict: UrlVerdict) -> UrlVerdict {
    match verdict {
        UrlVerdict::Pass => UrlVerdict::Pass,
        UrlVerdict::Block => UrlVerdict::Block,
        UrlVerdict::Rewrite(next) => {
            if validate_open_url(&next).is_ok() {
                UrlVerdict::Rewrite(next)
            } else {
                UrlVerdict::Block
            }
        }
        UrlVerdict::Confirm(prompt) => {
            if validate_open_url(&prompt.proceed_url).is_ok()
                && prompt.title.len() <= 256
                && prompt.body.len() <= 1024
            {
                UrlVerdict::Confirm(UrlConfirmPrompt {
                    title: prompt.title,
                    body: prompt.body,
                    proceed_url: prompt.proceed_url,
                })
            } else {
                UrlVerdict::Block
            }
        }
    }
}

/// Validates a push-based `url-confirm-policy` (strict exact lowercase public hostnames).
pub fn validate_url_confirm_policy(policy: &UrlConfirmPolicy) -> Result<(), HostError> {
    if policy.trusted_domains.len() > MAX_TRUSTED_DOMAINS {
        return Err(HostError::LimitExceeded);
    }
    for domain in &policy.trusted_domains {
        if domain != &domain.to_ascii_lowercase()
            || domain.contains('*')
            || domain.contains('/')
            || !is_public_hostname(domain)
        {
            return Err(HostError::InvalidArgument);
        }
    }
    Ok(())
}

/// Strict validator for Discord CDN attachment URLs (`https://`, port 443 only, exact CDN hosts).
pub fn is_valid_attachment_url(raw: &str) -> bool {
    let Ok(parsed) = parse_safe_url(raw, MAX_URL_BYTES) else {
        return false;
    };
    if parsed.scheme != "https" || parsed.has_userinfo {
        return false;
    }
    if matches!(parsed.port, Some(p) if p != 443) {
        return false;
    }
    let Some(host) = parsed.host else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    ALLOWED_ATTACHMENT_HOSTS.contains(&lower.as_str()) && is_public_hostname(&lower)
}

/// Validates a ListenBrainz API base URL (`https://`, public host, no credentials, `<= 256 B`).
pub fn validate_listenbrainz_base(raw: &str) -> Result<Option<String>, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let validated = validate_public_https_url(trimmed, MAX_LISTENBRAINZ_URL_BYTES)?;
    Ok(Some(validated.trim_end_matches('/').to_owned()))
}
