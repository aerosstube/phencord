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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TrackedVoiceState {
    pub(super) channel_id: Option<String>,
    pub(super) self_mute: bool,
    pub(super) self_deaf: bool,
}

static NARRATOR_VOICE_STATES: LazyLock<Mutex<BoundedVoiceCache<TrackedVoiceState>>> =
    LazyLock::new(|| Mutex::new(BoundedVoiceCache::new(MAX_VOICE_STATE_ENTRIES)));

fn ingest_voice_states(states: &[Value]) {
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

pub(super) fn classify_voice_state_transition(
    is_self: bool,
    prev: &TrackedVoiceState,
    next: &TrackedVoiceState,
    my_channel: Option<&str>,
) -> Option<NarratorEvent> {
    if is_self {
        return match (prev.channel_id.as_deref(), next.channel_id.as_deref()) {
            (None, Some(_)) => Some(NarratorEvent::Join),
            (Some(_), None) => Some(NarratorEvent::Leave),
            (Some(old), Some(new)) if old != new => Some(NarratorEvent::Move),
            (Some(_), Some(_)) => {
                if next.self_deaf != prev.self_deaf {
                    Some(if next.self_deaf {
                        NarratorEvent::Deafen
                    } else {
                        NarratorEvent::Undeafen
                    })
                } else if next.self_mute != prev.self_mute {
                    Some(if next.self_mute {
                        NarratorEvent::Mute
                    } else {
                        NarratorEvent::Unmute
                    })
                } else {
                    None
                }
            }
            (None, None) => None,
        };
    }

    let my_ch = my_channel?;
    if prev.channel_id == next.channel_id {
        return None;
    }
    match (prev.channel_id.as_deref(), next.channel_id.as_deref()) {
        (None, Some(c)) if c == my_ch => Some(NarratorEvent::Join),
        (Some(old), None) if old == my_ch => Some(NarratorEvent::Leave),
        (Some(old), Some(c)) if c == my_ch && old != my_ch => Some(NarratorEvent::Join),
        (Some(old), Some(c)) if old == my_ch && c != my_ch => Some(NarratorEvent::Leave),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn tracked_voice_state_for_test(uid: &str) -> Option<TrackedVoiceState> {
    NARRATOR_VOICE_STATES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(uid)
        .cloned()
}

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
        match event {
            "READY" => {
                if let Some(guilds) = data.get("guilds").and_then(Value::as_array) {
                    for g in guilds {
                        if let Some(states) = g.get("voice_states").and_then(Value::as_array) {
                            ingest_voice_states(states);
                        }
                    }
                }
                return;
            }
            "GUILD_CREATE" => {
                if let Some(states) = data.get("voice_states").and_then(Value::as_array) {
                    ingest_voice_states(states);
                }
                return;
            }
            "VOICE_STATE_UPDATE" => {}
            _ => return,
        }
        let Some(cfg) = active_vc_narrator_config() else {
            return;
        };
        let Some(uid) = json_id_str(data.get("user_id")) else {
            return;
        };
        let self_id = crate::plugins::api::current_user_id();
        let is_self = self_id.as_deref() == Some(uid.as_str());
        let next = TrackedVoiceState {
            channel_id: json_id_str(data.get("channel_id")),
            self_mute: data.get("self_mute").and_then(Value::as_bool).unwrap_or(false),
            self_deaf: data.get("self_deaf").and_then(Value::as_bool).unwrap_or(false),
        };

        let (prev, my_channel) = {
            let mut map = NARRATOR_VOICE_STATES
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let prev = map.get(&uid).cloned().unwrap_or_default();
            let my_ch = self_id
                .as_deref()
                .and_then(|me| map.get(me))
                .and_then(|s| s.channel_id.clone());
            map.insert(uid.clone(), next.clone());
            (prev, my_ch)
        };

        let Some(ev) = classify_voice_state_transition(is_self, &prev, &next, my_channel.as_deref())
        else {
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
        let target_ch = match ev {
            NarratorEvent::Leave => prev.channel_id.as_deref().or(next.channel_id.as_deref()),
            _ => next.channel_id.as_deref().or(prev.channel_id.as_deref()),
        };
        let channel_name = target_ch
            .and_then(lookup_channel_name)
            .unwrap_or_else(|| "voice".to_owned());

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
