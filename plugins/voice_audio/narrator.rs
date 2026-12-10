use std::sync::{LazyLock, Mutex, PoisonError, RwLock};

use serde_json::Value;

use crate::plugins::api::{NativePlugin, PluginContext, PluginSpec};

use super::narrator_format::{
    NarratorEvent, NarratorIdentity, VC_NARRATOR_SPEC, VcNarratorConfig,
    format_narrator_announcement,
};
use super::shared::{
    BoundedVoiceCache, MAX_VOICE_STATE_ENTRIES, json_id_str, lookup_channel_name,
    record_gateway_channel_names,
};

static VC_NARRATOR_STATE: LazyLock<RwLock<Option<VcNarratorConfig>>> =
    LazyLock::new(|| RwLock::new(None));

/// Returns the active `VcNarratorConfig` snapshot when the plugin is enabled.
#[allow(dead_code)]
pub fn active_vc_narrator_config() -> Option<VcNarratorConfig> {
    VC_NARRATOR_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[derive(Clone, Debug, Default)]
struct TrackedVoiceState {
    channel_id: Option<String>,
    self_mute: bool,
    self_deaf: bool,
}

static NARRATOR_VOICE_STATES: LazyLock<Mutex<BoundedVoiceCache<TrackedVoiceState>>> =
    LazyLock::new(|| Mutex::new(BoundedVoiceCache::new(MAX_VOICE_STATE_ENTRIES)));

pub(super) struct VcNarratorPlugin;

impl NativePlugin for VcNarratorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VC_NARRATOR_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let cfg = VcNarratorConfig::from_ctx(ctx);
        let mut st = VC_NARRATOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *st = Some(cfg);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let cfg = VcNarratorConfig::from_ctx(ctx);
        let mut st = VC_NARRATOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *st = Some(cfg);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = VC_NARRATOR_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *st = None;
        }
        NARRATOR_VOICE_STATES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        record_gateway_channel_names(event, data);
        if event == "GUILD_CREATE" {
            if let Some(states) = data.get("voice_states").and_then(Value::as_array) {
                let mut map = NARRATOR_VOICE_STATES
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for vs in states {
                    if let Some(uid) = json_id_str(vs.get("user_id")) {
                        map.insert(
                            uid,
                            TrackedVoiceState {
                                channel_id: json_id_str(vs.get("channel_id")),
                                self_mute: vs.get("self_mute").and_then(Value::as_bool).unwrap_or(false),
                                self_deaf: vs.get("self_deaf").and_then(Value::as_bool).unwrap_or(false),
                            },
                        );
                    }
                }
            }
            return;
        }
        if event != "VOICE_STATE_UPDATE" {
            return;
        }
        let Some(cfg) = active_vc_narrator_config() else {
            return;
        };
        let Some(uid) = json_id_str(data.get("user_id")) else {
            return;
        };
        let self_id = crate::plugins::api::current_user_id();
        let is_self = self_id.as_deref() == Some(uid.as_str());
        let new_ch = json_id_str(data.get("channel_id"));
        let new_mute = data.get("self_mute").and_then(Value::as_bool).unwrap_or(false);
        let new_deaf = data.get("self_deaf").and_then(Value::as_bool).unwrap_or(false);

        let (prev, my_channel) = {
            let mut map = NARRATOR_VOICE_STATES
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let prev = map.get(&uid).cloned().unwrap_or_default();
            let my_ch = self_id
                .as_deref()
                .and_then(|me| map.get(me))
                .and_then(|s| s.channel_id.clone());
            map.insert(
                uid.clone(),
                TrackedVoiceState {
                    channel_id: new_ch.clone(),
                    self_mute: new_mute,
                    self_deaf: new_deaf,
                },
            );
            (prev, my_ch)
        };

        let active_my_ch = if is_self {
            new_ch.as_deref().or(prev.channel_id.as_deref())
        } else {
            my_channel.as_deref()
        };
        let Some(my_ch) = active_my_ch else {
            return;
        };

        let narrator_event = if is_self && prev.channel_id == new_ch {
            if new_deaf != prev.self_deaf {
                Some(if new_deaf {
                    NarratorEvent::Deafen
                } else {
                    NarratorEvent::Undeafen
                })
            } else if new_mute != prev.self_mute {
                Some(if new_mute {
                    NarratorEvent::Mute
                } else {
                    NarratorEvent::Unmute
                })
            } else {
                None
            }
        } else if prev.channel_id != new_ch {
            match (prev.channel_id.as_deref(), new_ch.as_deref()) {
                (None, Some(c)) if c == my_ch => Some(NarratorEvent::Join),
                (Some(old), None) if old == my_ch => Some(NarratorEvent::Leave),
                (Some(old), Some(c)) if c == my_ch && old != my_ch => Some(NarratorEvent::Join),
                (Some(old), Some(c)) if old == my_ch && c != my_ch => {
                    Some(if is_self { NarratorEvent::Move } else { NarratorEvent::Leave })
                }
                _ => None,
            }
        } else {
            None
        };

        let Some(ev) = narrator_event else {
            return;
        };

        let member = data.get("member");
        let user = member.and_then(|m| m.get("user"));
        let username = user
            .and_then(|u| u.get("username"))
            .and_then(Value::as_str)
            .unwrap_or(if is_self { "You" } else { "Someone" });
        let display_name = user
            .and_then(|u| u.get("global_name"))
            .and_then(Value::as_str);
        let nickname = member.and_then(|m| m.get("nick")).and_then(Value::as_str);
        let target_ch = new_ch
            .as_deref()
            .or(prev.channel_id.as_deref())
            .unwrap_or(my_ch);
        let channel_name = lookup_channel_name(target_ch).unwrap_or_else(|| "voice".to_owned());

        let identity = NarratorIdentity {
            username,
            display_name,
            nickname,
            channel_name: &channel_name,
            is_self,
        };
        if let Some(utt) = format_narrator_announcement(&cfg, ev, identity) {
            crate::narrator::speak(utt);
        }
    }
}
