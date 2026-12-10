//! OnePingPerDM plugin.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex, PoisonError};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::helpers::{unix_ms_now, MAX_CACHE_ENTRIES};

// ---------------------------------------------------------------------------
// 12. OnePingPerDM
// ---------------------------------------------------------------------------

static ONE_PING_CHANNEL_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Both",
        value: "both_dms",
    },
    SelectChoice {
        label: "User DMs",
        value: "user_dm",
    },
    SelectChoice {
        label: "Group DMs",
        value: "group_dm",
    },
];

static ONE_PING_PER_DM_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "channelToAffect",
        label: "Channel To Affect",
        description: "Select the type of DM for the plugin to affect",
        kind: SettingKind::Select {
            default: "both_dms",
            options: ONE_PING_CHANNEL_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "allowMentions",
        label: "Allow Mentions",
        description: "Receive audio pings for @mentions",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "allowEveryone",
        label: "Allow Everyone",
        description: "Receive audio pings for @everyone and @here in group DMs",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

pub static ONE_PING_PER_DM_SPEC: PluginSpec = PluginSpec {
    id: "onePingPerDM",
    name: "OnePingPerDM",
    description: "If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit",
    authors: &["aerosstube"],
    tags: &["Notifications", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0
            | HookCaps::NOTIFICATIONS.0
            | HookCaps::SOUND.0
            | HookCaps::GATEWAY.0,
    ),
    settings: ONE_PING_PER_DM_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmChannelKind {
    UserDm,
    GroupDm,
    GuildChannel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmPingChannelState {
    pub pinged_once: bool,
    pub suppressed_pings: u32,
    pub last_message_id: Option<String>,
}

/// Per-DM-channel notification deduplication tracker honoring `channelToAffect`, `allowMentions`,
/// and `allowEveryone`.
#[derive(Clone, Debug, Default)]
pub struct OnePingTracker {
    pub(super) channels: HashMap<String, DmPingChannelState>,
    pub(super) order: VecDeque<String>,
}

impl OnePingTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates whether an incoming message should trigger an audio ping and updates unread state.
    pub fn should_play_ping(
        &mut self,
        channel_id: &str,
        kind: DmChannelKind,
        is_direct_mention: bool,
        mentions_everyone: bool,
        message_id: Option<&str>,
        ctx: &PluginContext<'_>,
    ) -> bool {
        let affected = match (ctx.str("channelToAffect"), kind) {
            ("user_dm", DmChannelKind::UserDm) => true,
            ("group_dm", DmChannelKind::GroupDm) => true,
            ("both_dms", DmChannelKind::UserDm | DmChannelKind::GroupDm) => true,
            (_, DmChannelKind::GuildChannel) => false,
            _ => false,
        };
        if !affected {
            return true;
        }

        if !self.channels.contains_key(channel_id) {
            while self.channels.len() >= MAX_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.channels.remove(&oldest);
                } else if let Some(any_key) = self.channels.keys().next().cloned() {
                    self.channels.remove(&any_key);
                } else {
                    break;
                }
            }
            self.order.push_back(channel_id.to_owned());
        }

        let entry = self.channels.entry(channel_id.to_owned()).or_default();
        if let Some(mid) = message_id {
            entry.last_message_id = Some(mid.to_owned());
        }

        if is_direct_mention && ctx.bool("allowMentions") {
            entry.pinged_once = true;
            return true;
        }
        if mentions_everyone && kind == DmChannelKind::GroupDm && ctx.bool("allowEveryone") {
            entry.pinged_once = true;
            return true;
        }

        if !entry.pinged_once {
            entry.pinged_once = true;
            true
        } else {
            entry.suppressed_pings = entry.suppressed_pings.saturating_add(1);
            false
        }
    }

    /// Resets the unread ping limit for `channel_id` once the user reads messages in that DM.
    pub fn mark_channel_read(&mut self, channel_id: &str) {
        if self.channels.remove(channel_id).is_some() {
            if let Some(pos) = self.order.iter().position(|id| id == channel_id) {
                self.order.remove(pos);
            }
        }
    }

    /// Returns the tracked state for a DM channel if unread pings have been seen.
    pub fn channel_state(&self, channel_id: &str) -> Option<&DmPingChannelState> {
        self.channels.get(channel_id)
    }

    pub fn clear(&mut self) {
        self.channels.clear();
        self.order.clear();
    }
}

static ONE_PING_TRACKER: LazyLock<Mutex<OnePingTracker>> =
    LazyLock::new(|| Mutex::new(OnePingTracker::new()));
static LAST_SUPPRESSED_DM_PING_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Records that `OnePingPerDM` suppressed an incoming DM notification ping right now.
pub fn mark_dm_ping_suppressed() {
    LAST_SUPPRESSED_DM_PING_MS.store(unix_ms_now(), Ordering::Release);
}

/// Returns `true` if `OnePingPerDM` suppressed a duplicate DM ping within the last 2.5 seconds.
pub fn should_suppress_recent_dm_ping_sound() -> bool {
    let last = LAST_SUPPRESSED_DM_PING_MS.load(Ordering::Acquire);
    last != 0 && unix_ms_now().saturating_sub(last) <= 2_500
}

/// Evaluates whether an incoming DM message should play an audio ping using the global tracker.
pub fn one_ping_should_play(
    channel_id: &str,
    kind: DmChannelKind,
    is_direct_mention: bool,
    mentions_everyone: bool,
    message_id: Option<&str>,
    ctx: &PluginContext<'_>,
) -> bool {
    ONE_PING_TRACKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .should_play_ping(
            channel_id,
            kind,
            is_direct_mention,
            mentions_everyone,
            message_id,
            ctx,
        )
}

/// Resets the global `OnePingPerDM` state for a channel when it is read.
pub fn one_ping_mark_read(channel_id: &str) {
    ONE_PING_TRACKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .mark_channel_read(channel_id);
}

pub(super) fn infer_dm_kind_from_message(msg: &Value) -> DmChannelKind {
    if msg
        .get("guild_id")
        .and_then(Value::as_str)
        .is_some_and(|g| !g.is_empty())
    {
        return DmChannelKind::GuildChannel;
    }
    match msg.get("channel_type").and_then(Value::as_u64) {
        Some(3) => DmChannelKind::GroupDm,
        Some(1) => DmChannelKind::UserDm,
        _ => {
            let is_group = msg
                .get("recipients")
                .and_then(Value::as_array)
                .is_some_and(|r| r.len() > 1);
            if is_group {
                DmChannelKind::GroupDm
            } else {
                DmChannelKind::UserDm
            }
        }
    }
}

pub(super) struct OnePingPerDmPlugin;

impl NativePlugin for OnePingPerDmPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ONE_PING_PER_DM_SPEC
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        ONE_PING_TRACKER
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        LAST_SUPPRESSED_DM_PING_MS.store(0, Ordering::Release);
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let Some(channel_id) = msg.get("channel_id").and_then(Value::as_str) else {
            return false;
        };
        let kind = infer_dm_kind_from_message(msg);
        if kind == DmChannelKind::GuildChannel {
            return false;
        }
        let is_direct_mention = msg
            .get("mentions")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let mentions_everyone = msg
            .get("mention_everyone")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let message_id = msg.get("id").and_then(Value::as_str);

        let play = one_ping_should_play(
            channel_id,
            kind,
            is_direct_mention,
            mentions_everyone,
            message_id,
            ctx,
        );
        if !play {
            mark_dm_ping_suppressed();
        }
        false
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        if event == "MESSAGE_ACK" {
            if let Some(ch) = data
                .get("channel_id")
                .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
            {
                one_ping_mark_read(&ch);
            }
        }
    }
}
