use std::collections::{HashMap, HashSet};

use super::incoming::{IncomingTransformCfg, transform_incoming_message_json};
use super::outgoing::{RewriteContext, rewrite_emojis_in_text, rewrite_message_json_with_ctx};
use super::state::{ChatEmojiCtx, EmojiInfo};

fn base_ctx() -> RewriteContext {
    RewriteContext {
        emoji_bypass: true,
        emoji_size: 48,
        sticker_bypass: true,
        sticker_size: 160,
        use_hyperlinks: true,
        hyperlink_text: "{{NAME}}".to_owned(),
        disable_embed_check: false,
        has_embed_perm: true,
        real_can_animated: false,
        real_can_external: false,
        real_can_stickers: false,
        last_ctx: ChatEmojiCtx {
            valid: true,
            has_channel_guild: true,
            channel_guild_id: 111,
            is_guild_channel: true,
            has_ext_perm: true,
        },
        known_emojis: HashMap::new(),
        bypassed_emojis: HashSet::new(),
    }
}

#[test]
fn rewrites_animated_emoji_with_hyperlinks() {
    let ctx = base_ctx();
    let out = rewrite_emojis_in_text("<a:party:123456789012345678>", &ctx).unwrap();
    assert_eq!(
        out,
        "[party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true)"
    );
}

#[test]
fn rewrites_external_static_emoji_and_preserves_same_guild_static() {
    let mut ctx = base_ctx();
    ctx.known_emojis.insert(
        222222222222222222,
        EmojiInfo {
            guild_id: 999,
            animated: false,
        },
    );
    ctx.known_emojis.insert(
        333333333333333333,
        EmojiInfo {
            guild_id: 111,
            animated: false,
        },
    );
    let input = "local <:local_ok:333333333333333333> ext <:pepe:222222222222222222>";
    let out = rewrite_emojis_in_text(input, &ctx).unwrap();
    assert_eq!(
        out,
        "local <:local_ok:333333333333333333> ext [pepe](https://cdn.discordapp.com/emojis/222222222222222222.webp?size=48&name=pepe&lossless=true)"
    );
}

#[test]
fn preserves_real_nitro_user_emojis_when_permitted() {
    let mut ctx = base_ctx();
    ctx.real_can_animated = true;
    ctx.real_can_external = true;
    ctx.known_emojis.insert(
        222222222222222222,
        EmojiInfo {
            guild_id: 999,
            animated: true,
        },
    );
    assert!(rewrite_emojis_in_text("<a:pepe:222222222222222222>", &ctx).is_none());
}

#[test]
fn rewrites_real_nitro_external_emoji_when_channel_lacks_ext_perm() {
    let mut ctx = base_ctx();
    ctx.real_can_animated = true;
    ctx.real_can_external = true;
    ctx.last_ctx.has_ext_perm = false;
    ctx.known_emojis.insert(
        222222222222222222,
        EmojiInfo {
            guild_id: 999,
            animated: false,
        },
    );
    let out = rewrite_emojis_in_text("<:pepe:222222222222222222>", &ctx).unwrap();
    assert!(out.contains("cdn.discordapp.com/emojis/222222222222222222.webp"));
}

#[test]
fn respects_embed_links_permission_and_disable_check_override() {
    let mut ctx = base_ctx();
    ctx.has_embed_perm = false;
    ctx.disable_embed_check = false;
    let payload = br#"{"content":"<a:party:123456789012345678>"}"#;
    assert!(rewrite_message_json_with_ctx(payload, &ctx).is_none());

    ctx.disable_embed_check = true;
    let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(v["content"].as_str().unwrap().contains("cdn.discordapp.com/emojis/"));
}

#[test]
fn respects_escaped_emojis_and_code_blocks() {
    let ctx = base_ctx();
    assert!(rewrite_emojis_in_text(r"\<a:party:123456789012345678>", &ctx).is_none());
    assert!(rewrite_emojis_in_text("`<a:party:123456789012345678>`", &ctx).is_none());
    assert!(rewrite_emojis_in_text("```\n<a:party:123456789012345678>\n```", &ctx).is_none());
}

#[test]
fn inserts_word_boundary_spaces_like_vencord() {
    let mut ctx = base_ctx();
    ctx.use_hyperlinks = false;
    let out = rewrite_emojis_in_text("hi<a:party:123456789012345678>yo", &ctx).unwrap();
    assert_eq!(
        out,
        "hi https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true yo"
    );
}

#[test]
fn supports_custom_hyperlink_text() {
    let mut ctx = base_ctx();
    ctx.hyperlink_text = "✨ {{NAME}}".to_owned();
    ctx.emoji_size = 64;
    let out = rewrite_emojis_in_text("<a:cat:123456789012345678>", &ctx).unwrap();
    assert_eq!(
        out,
        "[✨ cat](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=64&name=cat&lossless=true)"
    );
}

#[test]
fn rewrites_sticker_ids_in_create_message_json() {
    let ctx = base_ctx();
    let payload = br#"{"content":"","sticker_ids":["749054660769218631"],"nonce":"123"}"#;
    let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(v.get("sticker_ids").is_none());
    assert_eq!(
        v["content"].as_str().unwrap(),
        "[sticker](https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true)"
    );
    assert_eq!(v["nonce"].as_str().unwrap(), "123");
}

#[test]
fn appends_sticker_to_non_empty_content_and_keeps_bypass_disabled_clean() {
    let mut ctx = base_ctx();
    ctx.use_hyperlinks = false;
    let payload = br#"{"content":"hello","sticker_ids":[749054660769218631]}"#;
    let out = rewrite_message_json_with_ctx(payload, &ctx).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(v.get("sticker_ids").is_none());
    assert_eq!(
        v["content"].as_str().unwrap(),
        "hello https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true"
    );

    ctx.sticker_bypass = false;
    assert!(rewrite_message_json_with_ctx(payload, &ctx).is_none());
}

#[test]
fn handles_utf8_and_adjacent_emojis_without_double_spaces() {
    let mut ctx = base_ctx();
    ctx.use_hyperlinks = true;
    let out = rewrite_emojis_in_text(
        "привет<a:one:111111111111111111><a:two:222222222222222222>🔥",
        &ctx,
    )
    .unwrap();
    assert_eq!(
        out,
        "привет [one](https://cdn.discordapp.com/emojis/111111111111111111.gif?size=48&name=one&lossless=true) [two](https://cdn.discordapp.com/emojis/222222222222222222.gif?size=48&name=two&lossless=true) 🔥"
    );
}

#[test]
fn transforms_incoming_fake_emoji_and_strips_image_embed() {
    let cfg = IncomingTransformCfg {
        transform_emojis: true,
        transform_stickers: true,
        transform_compound: false,
    };
    let payload = br#"{"id":"1","content":"[party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true)","embeds":[{"type":"image","url":"https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party&lossless=true"}]}"#;
    let out = transform_incoming_message_json(payload, &cfg).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["content"].as_str().unwrap(), "<a:party:123456789012345678>");
    assert!(v["embeds"].as_array().unwrap().is_empty());
}

#[test]
fn transforms_incoming_fake_sticker_into_sticker_items() {
    let cfg = IncomingTransformCfg {
        transform_emojis: true,
        transform_stickers: true,
        transform_compound: false,
    };
    let payload = br#"{"id":"2","content":"https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true","embeds":[{"type":"image","url":"https://media.discordapp.net/stickers/749054660769218631.png?size=160&lossless=true"}]}"#;
    let out = transform_incoming_message_json(payload, &cfg).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["content"].as_str().unwrap(), "");
    assert!(v["embeds"].as_array().unwrap().is_empty());
    let stickers = v["sticker_items"].as_array().unwrap();
    assert_eq!(stickers.len(), 1);
    assert_eq!(stickers[0]["id"].as_str().unwrap(), "749054660769218631");
    assert_eq!(stickers[0]["format_type"].as_u64().unwrap(), 1);
}

#[test]
fn respects_transform_compound_sentence_setting() {
    let payload = br#"{"id":"3","content":"check this out [party](https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party) cool","embeds":[]}"#;

    let off = IncomingTransformCfg {
        transform_emojis: true,
        transform_stickers: true,
        transform_compound: false,
    };
    assert!(transform_incoming_message_json(payload, &off).is_none());

    let on = IncomingTransformCfg {
        transform_emojis: true,
        transform_stickers: true,
        transform_compound: true,
    };
    let out = transform_incoming_message_json(payload, &on).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v["content"].as_str().unwrap(),
        "check this out <a:party:123456789012345678> cool"
    );
}

#[test]
fn ignores_angle_bracket_suppressed_embed_links() {
    let cfg = IncomingTransformCfg {
        transform_emojis: true,
        transform_stickers: true,
        transform_compound: true,
    };
    let payload = br#"{"id":"4","content":"<https://cdn.discordapp.com/emojis/123456789012345678.gif?size=48&name=party>","embeds":[]}"#;
    assert!(transform_incoming_message_json(payload, &cfg).is_none());
}
