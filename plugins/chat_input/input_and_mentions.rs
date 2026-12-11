use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
    parse_id_list,
};

use super::helpers::read_setting_bool_tolerant;

// ---------------------------------------------------------------------------
// 14. NoF1
// ---------------------------------------------------------------------------

static NO_F1_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` when the `NoF1` plugin is enabled and active.
pub fn is_no_f1_active() -> bool {
    NO_F1_ACTIVE.load(Ordering::Relaxed)
}

pub(super) struct NoF1;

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
        crate::native_input::sync_no_f1();
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        NO_F1_ACTIVE.store(false, Ordering::Release);
        crate::native_input::sync_no_f1();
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
// 16. NoMiddleClickPaste (hidden: true)
// ---------------------------------------------------------------------------

static NO_MIDDLE_CLICK_PASTE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` when the `NoMiddleClickPaste` plugin is enabled and active.
#[allow(dead_code)]
pub fn is_no_middle_click_paste_active() -> bool {
    NO_MIDDLE_CLICK_PASTE_ACTIVE.load(Ordering::Relaxed)
}

pub(super) struct NoMiddleClickPaste;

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

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        NO_MIDDLE_CLICK_PASTE_ACTIVE.store(true, Ordering::Release);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        NO_MIDDLE_CLICK_PASTE_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(":root { --vc-no-middle-click-paste: 1; }\n".to_owned())
    }
}

// ---------------------------------------------------------------------------
// 17. NoReplyMention
// ---------------------------------------------------------------------------

pub(super) struct NoReplyMention;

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
    requires_restart: false,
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
