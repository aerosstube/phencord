use std::collections::{BTreeMap, VecDeque};
use std::sync::{LazyLock, PoisonError, RwLock};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
};

use super::shared::{
    MAX_VOICE_STATE_ENTRIES, json_id_str, lookup_channel_name, record_gateway_channel_names,
};

// ===========================================================================
// 8. UserVoiceShow (`userVoiceShow`)
// ===========================================================================

const USER_VOICE_SHOW_DEPENDENCIES: &[&str] =
    &["_api/memberListDecorators", "_api/messageDecorations"];

const USER_VOICE_SHOW_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "showInUserProfileModal",
        label: "Show In User Profile Modal",
        description: "Show a user's Voice Channel indicator in their profile next to the name",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showInMemberList",
        label: "Show In Member List",
        description: "Show a user's Voice Channel indicator in the member and DMs list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showInMessages",
        label: "Show In Messages",
        description: "Show a user's Voice Channel indicator in messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

const USER_VOICE_SHOW_SPEC: PluginSpec = PluginSpec {
    id: "userVoiceShow",
    name: "UserVoiceShow",
    description: "Shows an indicator when a user is in a Voice Channel",
    authors: &["aerosstube"],
    tags: &["Voice", "Appearance", "Friends"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: USER_VOICE_SHOW_DEPENDENCIES,
    capabilities: HookCaps(
        HookCaps::DYNAMIC_THEME.0 | HookCaps::GATEWAY.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: USER_VOICE_SHOW_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum VoiceIndicatorSurface {
    UserProfileModal,
    MemberList,
    Messages,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceChannelPresence {
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub channel_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserVoiceShowConfig {
    pub show_in_user_profile_modal: bool,
    pub show_in_member_list: bool,
    pub show_in_messages: bool,
}

impl Default for UserVoiceShowConfig {
    fn default() -> Self {
        Self {
            show_in_user_profile_modal: true,
            show_in_member_list: true,
            show_in_messages: true,
        }
    }
}

impl UserVoiceShowConfig {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            show_in_user_profile_modal: ctx.bool("showInUserProfileModal"),
            show_in_member_list: ctx.bool("showInMemberList"),
            show_in_messages: ctx.bool("showInMessages"),
        }
    }

    #[allow(dead_code)]
    pub const fn shows_on(self, surface: VoiceIndicatorSurface) -> bool {
        match surface {
            VoiceIndicatorSurface::UserProfileModal => self.show_in_user_profile_modal,
            VoiceIndicatorSurface::MemberList => self.show_in_member_list,
            VoiceIndicatorSurface::Messages => self.show_in_messages,
        }
    }
}

#[derive(Debug, Default)]
struct UserVoiceShowState {
    enabled: bool,
    config: UserVoiceShowConfig,
    presence: BTreeMap<String, VoiceChannelPresence>,
    presence_order: VecDeque<String>,
}

static USER_VOICE_SHOW_STATE: LazyLock<RwLock<UserVoiceShowState>> =
    LazyLock::new(|| RwLock::new(UserVoiceShowState::default()));

/// Updates or removes a user's active voice channel presence.
#[allow(dead_code)]
pub fn update_user_voice_presence(user_id: &str, presence: Option<VoiceChannelPresence>) {
    let mut st = USER_VOICE_SHOW_STATE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if !st.enabled {
        return;
    }
    match presence {
        Some(p) => {
            if !st.presence.contains_key(user_id) {
                while st.presence.len() >= MAX_VOICE_STATE_ENTRIES {
                    let Some(oldest) = st.presence_order.pop_front() else {
                        break;
                    };
                    st.presence.remove(&oldest);
                }
                st.presence_order.push_back(user_id.to_owned());
            }
            st.presence.insert(user_id.to_owned(), p);
        }
        None => {
            if st.presence.remove(user_id).is_some() {
                if let Some(pos) = st.presence_order.iter().position(|id| id == user_id) {
                    st.presence_order.remove(pos);
                }
            }
        }
    }
}

/// Returns the user's voice channel presence if `UserVoiceShow` is enabled for `surface`.
#[allow(dead_code)]
pub fn voice_indicator_for_user(
    user_id: &str,
    surface: VoiceIndicatorSurface,
) -> Option<VoiceChannelPresence> {
    let st = USER_VOICE_SHOW_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    if !st.enabled || !st.config.shows_on(surface) {
        return None;
    }
    st.presence.get(user_id).cloned()
}

fn ingest_guild_voice_states(guild: &Value) {
    let guild_id = json_id_str(guild.get("id"));
    if let Some(states) = guild.get("voice_states").and_then(Value::as_array) {
        for vs in states {
            let Some(uid) = json_id_str(vs.get("user_id")) else {
                continue;
            };
            if let Some(cid) = json_id_str(vs.get("channel_id")) {
                let cname = lookup_channel_name(&cid).unwrap_or_else(|| "Voice".to_owned());
                update_user_voice_presence(
                    &uid,
                    Some(VoiceChannelPresence {
                        guild_id: guild_id.clone(),
                        channel_id: cid,
                        channel_name: cname,
                    }),
                );
            }
        }
    }
}

pub(super) struct UserVoiceShowPlugin;

impl NativePlugin for UserVoiceShowPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &USER_VOICE_SHOW_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.enabled = true;
            st.config = cfg;
        }
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.config = cfg;
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = USER_VOICE_SHOW_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            st.enabled = false;
            st.presence.clear();
            st.presence_order.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let cfg = UserVoiceShowConfig::from_ctx(ctx);
        let vis = |on: bool| if on { "inline-flex" } else { "none !important" };
        Some(format!(
            ":root {{\n\
               --phencord-uvs-profile: {p};\n\
               --phencord-uvs-member-list: {m};\n\
               --phencord-uvs-messages: {msg};\n\
             }}\n\
             .vc-uvs-profile-indicator {{ display: {p_disp}; }}\n\
             .vc-uvs-member-list-indicator {{ display: {m_disp}; }}\n\
             .vc-uvs-message-indicator {{ display: {msg_disp}; }}\n",
            p = u8::from(cfg.show_in_user_profile_modal),
            m = u8::from(cfg.show_in_member_list),
            msg = u8::from(cfg.show_in_messages),
            p_disp = vis(cfg.show_in_user_profile_modal),
            m_disp = vis(cfg.show_in_member_list),
            msg_disp = vis(cfg.show_in_messages),
        ))
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        record_gateway_channel_names(event, data);
        match event {
            "READY" => {
                if let Some(guilds) = data.get("guilds").and_then(Value::as_array) {
                    for g in guilds {
                        ingest_guild_voice_states(g);
                    }
                }
            }
            "GUILD_CREATE" => ingest_guild_voice_states(data),
            "VOICE_STATE_UPDATE" => {
                let Some(uid) = json_id_str(data.get("user_id")) else {
                    return;
                };
                match json_id_str(data.get("channel_id")) {
                    Some(cid) => {
                        let cname = lookup_channel_name(&cid).unwrap_or_else(|| "Voice".to_owned());
                        update_user_voice_presence(
                            &uid,
                            Some(VoiceChannelPresence {
                                guild_id: json_id_str(data.get("guild_id")),
                                channel_id: cid,
                                channel_name: cname,
                            }),
                        );
                    }
                    None => update_user_voice_presence(&uid, None),
                }
            }
            _ => {}
        }
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(uid) = msg
            .get("author")
            .and_then(|a| json_id_str(a.get("id")))
        else {
            return false;
        };
        let Some(presence) = voice_indicator_for_user(&uid, VoiceIndicatorSurface::Messages) else {
            return false;
        };
        let badge = format!(" [🔊 {}]", presence.channel_name);
        let Some(author) = msg.get_mut("author").and_then(Value::as_object_mut) else {
            return false;
        };
        if let Some(gn) = author.get("global_name").and_then(Value::as_str) {
            if !gn.is_empty() && !gn.contains("[🔊 ") {
                author.insert("global_name".to_owned(), Value::String(format!("{gn}{badge}")));
                return true;
            }
        }
        if let Some(un) = author.get("username").and_then(Value::as_str) {
            if !un.is_empty() && !un.contains("[🔊 ") {
                author.insert("username".to_owned(), Value::String(format!("{un}{badge}")));
                return true;
            }
        }
        false
    }
}
