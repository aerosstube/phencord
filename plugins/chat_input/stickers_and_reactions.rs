use serde_json::{Value, json};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
    transform_outside_code,
};

use super::helpers::is_snowflake;

const GREET_STICKER_IDS: [&str; 3] = [
    "749054660769218631",
    "816087132447178774",
    "816087792290529300",
];

// ---------------------------------------------------------------------------
// 12. GreetStickerPicker
// ---------------------------------------------------------------------------

pub(super) struct GreetStickerPicker;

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
    requires_restart: false,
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

pub(super) struct MoreQuickReactions;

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
// 21. StickerPaste
// ---------------------------------------------------------------------------

pub(super) struct StickerPaste;

static STICKER_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "stickerPaste",
    name: "StickerPaste",
    description: "Makes picking a sticker in the sticker picker insert it into the chatbox instead of instantly sending",
    authors: &["aerosstube"],
    tags: &["Emotes", "Chat"],
    required: false,
    hidden: false,
    requires_restart: false,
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

pub(super) struct SuperReactionTweaks;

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
    requires_restart: false,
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
