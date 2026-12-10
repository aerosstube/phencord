use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::state::{
    BOOT_HOOKED, CURRENT_CHAT_HAS_EMBED_PERM, ChatEmojiCtx, DISABLE_EMBED_CHECK, EMOJI_BYPASS,
    EMOJI_SIZE, EMOJI_TRACKER, EmojiInfo, HYPERLINK_TEXT, MASTER_ENABLED, REAL_CAN_ANIMATED_EMOJIS,
    REAL_CAN_CUSTOM_STICKERS, REAL_CAN_EXTERNAL_EMOJIS, STICKER_BYPASS, STICKER_SIZE,
    USE_HYPERLINKS,
};

/// Entry point invoked by `plugin_bus` on outgoing `CreateMessage` / `ScheduledMessage` JSON.
pub fn rewrite_outgoing_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    if !BOOT_HOOKED.load(Ordering::Relaxed)
        || !MASTER_ENABLED.load(Ordering::Relaxed)
        || (!EMOJI_BYPASS.load(Ordering::Relaxed) && !STICKER_BYPASS.load(Ordering::Relaxed))
    {
        return None;
    }
    // Fast byte pre-filter so plain text messages never lock `EMOJI_TRACKER`.
    let maybe_emoji = raw.windows(2).any(|w| w == b"<:" || w == b"<a");
    let maybe_sticker = raw.windows(11).any(|w| w == b"sticker_ids");
    if !maybe_emoji && !maybe_sticker {
        return None;
    }
    rewrite_outgoing_message_json(raw)
}

/// Entry point invoked by `plugin_bus` on edited message content text.
pub fn rewrite_edit_text(content: &str) -> Option<String> {
    if !BOOT_HOOKED.load(Ordering::Relaxed)
        || !MASTER_ENABLED.load(Ordering::Relaxed)
        || !EMOJI_BYPASS.load(Ordering::Relaxed)
    {
        return None;
    }
    if !content.contains("<:") && !content.contains("<a:") {
        return None;
    }
    rewrite_current_message_content(content)
}

// ---------------------------------------------------------------------------
// Outgoing Message JSON & Content Rewriter (Vencord-compatible format)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(super) struct RewriteContext {
    pub(super) emoji_bypass: bool,
    pub(super) emoji_size: u32,
    pub(super) sticker_bypass: bool,
    pub(super) sticker_size: u32,
    pub(super) use_hyperlinks: bool,
    pub(super) hyperlink_text: String,
    pub(super) disable_embed_check: bool,
    pub(super) has_embed_perm: bool,
    pub(super) real_can_animated: bool,
    pub(super) real_can_external: bool,
    pub(super) real_can_stickers: bool,
    pub(super) last_ctx: ChatEmojiCtx,
    pub(super) known_emojis: HashMap<u64, EmojiInfo>,
    pub(super) bypassed_emojis: HashSet<u64>,
}

fn collect_referenced_emoji_ids(text: &str) -> Vec<u64> {
    if !text.contains("<:") && !text.contains("<a:") {
        return Vec::new();
    }
    let mut ids = Vec::new();
    let mut rest = text;
    let mut offset = 0usize;
    while let Some(rel) = rest.find('<') {
        let pos = offset + rel;
        if let Some((end, _, _, _, id_u64)) = parse_custom_emoji(text, pos) {
            if !ids.contains(&id_u64) {
                ids.push(id_u64);
            }
            offset = end;
        } else {
            offset = pos + 1;
        }
        rest = &text[offset..];
    }
    ids
}

fn snapshot_rewrite_ctx_for_ids(referenced_ids: &[u64]) -> Option<RewriteContext> {
    if !MASTER_ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    let emoji_bypass = EMOJI_BYPASS.load(Ordering::Relaxed);
    let sticker_bypass = STICKER_BYPASS.load(Ordering::Relaxed);
    if !emoji_bypass && !sticker_bypass {
        return None;
    }
    let hyperlink_text = HYPERLINK_TEXT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (last_ctx, known_emojis, bypassed_emojis) = {
        let tr = EMOJI_TRACKER
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut known = HashMap::with_capacity(referenced_ids.len());
        let mut bypassed = HashSet::with_capacity(referenced_ids.len());
        for &id in referenced_ids {
            if let Some(&info) = tr.known.get(&id) {
                known.insert(id, info);
            }
            if tr.bypassed.contains(&id) {
                bypassed.insert(id);
            }
        }
        (tr.last_ctx, known, bypassed)
    };
    Some(RewriteContext {
        emoji_bypass,
        emoji_size: EMOJI_SIZE.load(Ordering::Relaxed),
        sticker_bypass,
        sticker_size: STICKER_SIZE.load(Ordering::Relaxed),
        use_hyperlinks: USE_HYPERLINKS.load(Ordering::Relaxed),
        hyperlink_text,
        disable_embed_check: DISABLE_EMBED_CHECK.load(Ordering::Relaxed),
        has_embed_perm: CURRENT_CHAT_HAS_EMBED_PERM.load(Ordering::Relaxed),
        real_can_animated: REAL_CAN_ANIMATED_EMOJIS.load(Ordering::Relaxed),
        real_can_external: REAL_CAN_EXTERNAL_EMOJIS.load(Ordering::Relaxed),
        real_can_stickers: REAL_CAN_CUSTOM_STICKERS.load(Ordering::Relaxed),
        last_ctx,
        known_emojis,
        bypassed_emojis,
    })
}

fn can_embed_links(ctx: &RewriteContext) -> bool {
    ctx.disable_embed_check || !ctx.last_ctx.is_guild_channel || ctx.has_embed_perm
}

fn rewrite_outgoing_message_json(raw: &[u8]) -> Option<Vec<u8>> {
    let raw_str = std::str::from_utf8(raw).ok()?;
    let ids = collect_referenced_emoji_ids(raw_str);
    let maybe_sticker = raw_str.contains("\"sticker_ids\"");
    if ids.is_empty() && !maybe_sticker {
        return None;
    }
    let ctx = snapshot_rewrite_ctx_for_ids(&ids)?;
    rewrite_message_json_with_ctx(raw, &ctx)
}

fn rewrite_current_message_content(content: &str) -> Option<String> {
    let ids = collect_referenced_emoji_ids(content);
    if ids.is_empty() {
        return None;
    }
    let ctx = snapshot_rewrite_ctx_for_ids(&ids)?;
    if !ctx.emoji_bypass || !can_embed_links(&ctx) {
        return None;
    }
    rewrite_emojis_in_text(content, &ctx)
}

fn is_emoji_unusable(id: u64, animated: bool, ctx: &RewriteContext) -> bool {
    if animated && !ctx.real_can_animated {
        return true;
    }
    if let Some(info) = ctx.known_emojis.get(&id) {
        if ctx.last_ctx.valid {
            let same_guild = ctx.last_ctx.has_channel_guild
                && info.guild_id != 0
                && info.guild_id == ctx.last_ctx.channel_guild_id;
            let anim = animated || info.animated;
            let usable = (!anim || ctx.real_can_animated)
                && (same_guild
                    || (ctx.real_can_external
                        && (!ctx.last_ctx.is_guild_channel || ctx.last_ctx.has_ext_perm)));
            return !usable;
        }
    }
    ctx.bypassed_emojis.contains(&id)
}

fn format_fake_link(url: &str, name: &str, use_hyperlinks: bool, template: &str) -> String {
    if !use_hyperlinks {
        return url.to_owned();
    }
    let label = template.replace("{{NAME}}", name);
    if label.is_empty() {
        url.to_owned()
    } else {
        format!("[{label}]({url})")
    }
}

/// Parses an unescaped custom Discord emoji `<(a?):([A-Za-z0-9_]+):([0-9]+)>` at `s[start..]`.
/// Returns `(end_byte_idx, animated, name, id_str, id_u64)`.
fn parse_custom_emoji(s: &str, start: usize) -> Option<(usize, bool, &str, &str, u64)> {
    let rest = s.get(start..)?;
    if !rest.starts_with('<') {
        return None;
    }
    let (animated, after_prefix) = if let Some(r) = rest.strip_prefix("<a:") {
        (true, r)
    } else {
        (false, rest.strip_prefix("<:")?)
    };

    let colon = after_prefix.find(':')?;
    if colon == 0 || colon > 64 {
        return None;
    }
    let name = &after_prefix[..colon];
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }

    let after_colon = &after_prefix[colon + 1..];
    let gt = after_colon.find('>')?;
    if !(15..=22).contains(&gt) {
        return None;
    }
    let id_str = &after_colon[..gt];
    if !id_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id_u64 = id_str.parse::<u64>().ok()?;
    let prefix_len = if animated { 3 } else { 2 };
    let total_len = prefix_len + colon + 1 + gt + 1;
    Some((start + total_len, animated, name, id_str, id_u64))
}

pub(super) fn is_escaped_at(s: &str, byte_idx: usize) -> bool {
    let bytes = s.as_bytes();
    let mut backslashes = 0usize;
    let mut i = byte_idx;
    while i > 0 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 1
}

/// Rewrites unusable custom emojis in `content` using Vencord's exact CDN URL and word-boundary
/// spacing rules. Returns `None` if no changes are needed.
pub(super) fn rewrite_emojis_in_text(content: &str, ctx: &RewriteContext) -> Option<String> {
    if !content.contains("<:") && !content.contains("<a:") {
        return None;
    }

    let bytes = content.as_bytes();
    let mut out = String::with_capacity(content.len() + 64);
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let mut changed = false;

    let mut in_fenced_code = false;
    let mut in_inline_code = false;

    while i < bytes.len() {
        if !in_inline_code && bytes[i..].starts_with(b"```") && !is_escaped_at(content, i) {
            in_fenced_code = !in_fenced_code;
            i += 3;
            continue;
        }
        if !in_fenced_code && bytes[i] == b'`' && !is_escaped_at(content, i) {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }

        if !in_fenced_code && !in_inline_code && bytes[i] == b'<' && !is_escaped_at(content, i) {
            if let Some((end, animated, name, id_str, id_u64)) = parse_custom_emoji(content, i) {
                if is_emoji_unusable(id_u64, animated, ctx) {
                    out.push_str(&content[last_copied..i]);

                    let need_leading_space = out
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace());
                    if need_leading_space {
                        out.push(' ');
                    }

                    let ext = if animated { "gif" } else { "webp" };
                    let url = format!(
                        "https://cdn.discordapp.com/emojis/{id_str}.{ext}?size={}&name={name}&lossless=true",
                        ctx.emoji_size
                    );
                    out.push_str(&format_fake_link(
                        &url,
                        name,
                        ctx.use_hyperlinks,
                        &ctx.hyperlink_text,
                    ));

                    let need_trailing_space = content[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_whitespace());
                    if need_trailing_space {
                        out.push(' ');
                    }

                    last_copied = end;
                    i = end;
                    changed = true;
                    continue;
                }
                i = end;
                continue;
            }
        }

        let ch_len = content[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    if !changed {
        return None;
    }
    out.push_str(&content[last_copied..]);
    Some(out)
}

pub(super) fn rewrite_message_json_with_ctx(raw: &[u8], ctx: &RewriteContext) -> Option<Vec<u8>> {
    if !can_embed_links(ctx) {
        return None;
    }
    let raw_str = std::str::from_utf8(raw).ok()?;
    let might_have_emoji =
        ctx.emoji_bypass && (raw_str.contains("<:") || raw_str.contains("<a:"));
    let might_have_sticker =
        ctx.sticker_bypass && !ctx.real_can_stickers && raw_str.contains("\"sticker_ids\"");
    if !might_have_emoji && !might_have_sticker {
        return None;
    }

    let mut val: serde_json::Value = serde_json::from_str(raw_str).ok()?;
    let obj = val.as_object_mut()?;
    let mut modified = false;

    if might_have_emoji {
        if let Some(content_str) = obj.get("content").and_then(|v| v.as_str()) {
            if let Some(rewritten) = rewrite_emojis_in_text(content_str, ctx) {
                obj.insert("content".to_owned(), serde_json::Value::String(rewritten));
                modified = true;
            }
        }
    }

    if might_have_sticker {
        let sticker_id = obj
            .get("sticker_ids")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .or_else(|| item.as_u64().map(|n| n.to_string()))
            })
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));

        if let Some(sid) = sticker_id {
            let url = format!(
                "https://media.discordapp.net/stickers/{sid}.png?size={}&lossless=true",
                ctx.sticker_size
            );
            let link = format_fake_link(&url, "sticker", ctx.use_hyperlinks, &ctx.hyperlink_text);

            let existing = obj
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let next_content = if existing.is_empty() {
                link
            } else if existing.chars().next_back().is_some_and(char::is_whitespace) {
                format!("{existing}{link}")
            } else {
                format!("{existing} {link}")
            };

            obj.insert(
                "content".to_owned(),
                serde_json::Value::String(next_content),
            );
            obj.remove("sticker_ids");
            modified = true;
        }
    }

    if !modified {
        return None;
    }
    serde_json::to_vec(&val).ok()
}
