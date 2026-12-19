//! Additive ABI v2 presence, client UI policy, navigation, media, RPC, and notifier types.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UserStatus {
    Online,
    Idle,
    Dnd,
    Invisible,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAlertPolicy {
    pub enabled: bool,
    pub channel_to_affect: String,
    pub allow_mentions: bool,
    pub allow_everyone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PresenceFilterPolicy {
    pub hide_all_games: bool,
    pub ignore_playing: bool,
    pub ignore_streaming: bool,
    pub ignore_listening: bool,
    pub ignore_watching: bool,
    pub ignore_competing: bool,
    pub ignored_app_ids: Vec<String>,
    pub ignored_names: Vec<String>,
    pub whitelist_mode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoDndPolicy {
    pub enabled: bool,
    pub exclude_invisible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowAllButtonsConfig {
    pub no_delete_safety: bool,
    pub hide_reactions: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQueryPolicy {
    pub strip_default_filters: bool,
    pub preserve_user_filters: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuperReactionConfig {
    pub disable_super_reaction_by_default: bool,
    pub unlimited_super_reaction_playing: bool,
    pub super_reaction_playing_limit: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientUiPolicyPatch {
    NoMosaic(bool),
    ShowAllMessageButtons(Option<ShowAllButtonsConfig>),
    LoadingQuote(Option<String>),
    MotionFadeDisabled(bool),
    SearchQueryPolicy(Option<SearchQueryPolicy>),
    NoUnblockToJump(bool),
    NoMaskedUrlPaste(bool),
    QuickReactionCount(Option<u32>),
    SuperReactionPolicy(Option<SuperReactionConfig>),
    TypingAnimationDisabled(bool),
    AlwaysExpandRoles(bool),
}

impl ClientUiPolicyPatch {
    /// Stable per-key identifier used to track and revoke plugin-owned policy flags.
    pub const fn key_name(&self) -> &'static str {
        match self {
            Self::NoMosaic(_) => "no-mosaic",
            Self::ShowAllMessageButtons(_) => "show-all-message-buttons",
            Self::LoadingQuote(_) => "loading-quote",
            Self::MotionFadeDisabled(_) => "motion-fade-disabled",
            Self::SearchQueryPolicy(_) => "search-query-policy",
            Self::NoUnblockToJump(_) => "no-unblock-to-jump",
            Self::NoMaskedUrlPaste(_) => "no-masked-url-paste",
            Self::QuickReactionCount(_) => "quick-reaction-count",
            Self::SuperReactionPolicy(_) => "super-reaction-policy",
            Self::TypingAnimationDisabled(_) => "typing-animation-disabled",
            Self::AlwaysExpandRoles(_) => "always-expand-roles",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavRoute {
    GuildChannel(String, String),
    DmChannel(String),
    GuildMessage(String, String, String),
    DmMessage(String, String),
    SettingsSection(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavigateStatus {
    Navigated,
    AlreadyThere,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTrackSnapshot {
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    pub track_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcButton {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomRpcSnapshot {
    pub app_id: String,
    pub app_name: String,
    pub activity_type: u8,
    pub details: Option<String>,
    pub state: Option<String>,
    pub large_image_key: Option<String>,
    pub large_image_text: Option<String>,
    pub small_image_key: Option<String>,
    pub small_image_text: Option<String>,
    pub start_timestamp_ms: Option<u64>,
    pub end_timestamp_ms: Option<u64>,
    pub buttons: Vec<RpcButton>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicRpcSnapshot {
    pub provider: String,
    pub username: String,
    pub api_base: Option<String>,
    pub app_name: String,
    pub activity_type: u8,
    pub hide_when_paused: bool,
    pub show_timestamps: bool,
    pub use_listening_status: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalOverlayTransport {
    UdpLoopback,
    WsLoopback,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalOverlayRequest {
    pub transport: LocalOverlayTransport,
    pub port: u16,
    pub payload_json: String,
}
