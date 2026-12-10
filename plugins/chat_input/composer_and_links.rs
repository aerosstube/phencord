use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
    mutate_json_content, transform_outside_code,
};

static LAST_CHAR_COUNT: AtomicUsize = AtomicUsize::new(0);
const DISCORD_CHAR_LIMIT: usize = 2000;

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

// ---------------------------------------------------------------------------
// 4. CharacterCounter
// ---------------------------------------------------------------------------

pub(super) struct CharacterCounter;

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
    requires_restart: false,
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
// 11. GifPaste
// ---------------------------------------------------------------------------

pub(super) struct GifPaste;

static GIF_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "gifPaste",
    name: "GifPaste",
    description: "Makes picking a gif in the gif picker insert a link into the chatbox instead of instantly sending it",
    authors: &["aerosstube"],
    tags: &["Media", "Chat"],
    required: false,
    hidden: false,
    requires_restart: false,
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
// 15. NoMaskedUrlPaste
// ---------------------------------------------------------------------------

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

pub(super) struct NoMaskedUrlPaste;

static NO_MASKED_URL_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "noMaskedUrlPaste",
    name: "NoMaskedUrlPaste",
    description: "Pasting a link while having text selected will not paste as masked URL",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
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
