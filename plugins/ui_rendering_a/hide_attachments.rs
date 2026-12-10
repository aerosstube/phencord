use std::collections::BTreeSet;
use std::sync::{LazyLock, RwLock};

use serde_json::{Value, json};

use crate::plugins::api::{HookCaps, NativePlugin, PluginContext, PluginSpec};

// ---------------------------------------------------------------------------
// 10. HideMedia (id: "hideAttachments")
// ---------------------------------------------------------------------------

pub const HIDE_ATTACHMENTS_SPEC: PluginSpec = PluginSpec {
    id: "hideAttachments",
    name: "HideMedia",
    description: "Hide attachments and embeds for individual messages via hover button",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/messageUpdater"],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: &[],
};

pub(super) const MSG_FLAG_SUPPRESS_EMBEDS: u64 = 1 << 2;
const MAX_HIDE_MEDIA_IDS: usize = 2048;

#[derive(Default)]
struct HideMediaState {
    hydrated: bool,
    hidden_ids: BTreeSet<String>,
    revealed_ids: BTreeSet<String>,
}

static HIDE_MEDIA_STATE: LazyLock<RwLock<HideMediaState>> =
    LazyLock::new(|| RwLock::new(HideMediaState::default()));

fn insert_bounded_id(set: &mut BTreeSet<String>, id: String) {
    if !set.contains(&id) && set.len() >= MAX_HIDE_MEDIA_IDS {
        if let Some(oldest) = set.iter().next().cloned() {
            set.remove(&oldest);
        }
    }
    set.insert(id);
}

fn hydrate_hide_media_if_needed(ctx: &PluginContext<'_>) {
    let already = HIDE_MEDIA_STATE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .hydrated;
    if already {
        return;
    }
    let val = ctx.load_store();
    let loaded_hidden: Vec<String> = val
        .get("hidden_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(MAX_HIDE_MEDIA_IDS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let loaded_revealed: Vec<String> = val
        .get("revealed_ids")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(MAX_HIDE_MEDIA_IDS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut st = HIDE_MEDIA_STATE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !st.hydrated {
        for id in loaded_hidden {
            insert_bounded_id(&mut st.hidden_ids, id);
        }
        for id in loaded_revealed {
            insert_bounded_id(&mut st.revealed_ids, id);
        }
        st.hydrated = true;
    }
}

/// Marks a specific message ID as revealed so `HideMedia` does not strip its media previews.
#[allow(dead_code)]
pub fn reveal_message_media(message_id: &str, ctx: &PluginContext<'_>) {
    hydrate_hide_media_if_needed(ctx);
    let snapshot = {
        let mut st = HIDE_MEDIA_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.hidden_ids.remove(message_id);
        insert_bounded_id(&mut st.revealed_ids, message_id.to_owned());
        json!({
            "hidden_ids": st.hidden_ids,
            "revealed_ids": st.revealed_ids,
        })
    };
    ctx.save_store(&snapshot);
}

/// Explicitly hides media for an individual message ID via user action.
#[allow(dead_code)]
pub fn hide_message_media(message_id: &str, ctx: &PluginContext<'_>) {
    hydrate_hide_media_if_needed(ctx);
    let snapshot = {
        let mut st = HIDE_MEDIA_STATE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.revealed_ids.remove(message_id);
        insert_bounded_id(&mut st.hidden_ids, message_id.to_owned());
        json!({
            "hidden_ids": st.hidden_ids,
            "revealed_ids": st.revealed_ids,
        })
    };
    ctx.save_store(&snapshot);
}

pub struct HideAttachmentsPlugin;

impl NativePlugin for HideAttachmentsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &HIDE_ATTACHMENTS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        hydrate_hide_media_if_needed(ctx);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = HIDE_MEDIA_STATE
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.hidden_ids.clear();
            st.revealed_ids.clear();
            st.hydrated = false;
        }
        ctx.clear_css();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: HideMedia (hideAttachments) */\n\
             :root {\n\
               --phencord-hide-media: 1;\n\
             }\n\
             .vc-hideAttachments-hidden [class*=\"messageAttachment_\"],\n\
             .vc-hideAttachments-hidden [class*=\"embedWrapper_\"],\n\
             .vc-hideAttachments-hidden [class*=\"mediaAttachmentsContainer_\"],\n\
             .vc-hideAttachments-hidden [class*=\"mosaicItem_\"] {\n\
               display: none !important;\n\
             }\n\
             .vc-hideAttachments-btn {\n\
               cursor: pointer;\n\
               opacity: 0.85;\n\
             }\n\
             .vc-hideAttachments-btn:hover {\n\
               opacity: 1;\n\
             }\n"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(msg_id) = msg.get("id").and_then(Value::as_str) else {
            return false;
        };
        let is_explicitly_hidden = {
            let st = HIDE_MEDIA_STATE
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.hidden_ids.contains(msg_id) && !st.revealed_ids.contains(msg_id)
        };
        if !is_explicitly_hidden {
            return false;
        }

        let has_attachments = msg
            .get("attachments")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let has_embeds = msg
            .get("embeds")
            .and_then(Value::as_array)
            .is_some_and(|e| !e.is_empty());

        if !has_attachments && !has_embeds {
            return false;
        }

        let mut modified = false;

        let cur_flags = msg.get("flags").and_then(Value::as_u64).unwrap_or(0);
        let new_flags = cur_flags | MSG_FLAG_SUPPRESS_EMBEDS;
        if let Some(root) = msg.as_object_mut() {
            if new_flags != cur_flags || !root.contains_key("flags") {
                root.insert("flags".to_owned(), Value::from(new_flags));
                modified = true;
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            if !embeds.is_empty() {
                embeds.clear();
                modified = true;
            }
        }

        if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
            for att in attachments {
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };
                // Only strip optional preview-dimension/placeholder hints; never remove required
                // Discord `Attachment` fields (`id`, `filename`, `size`, `url`, `proxy_url`).
                for preview_field in ["width", "height", "placeholder", "placeholder_version"] {
                    if att_obj.remove(preview_field).is_some() {
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}
