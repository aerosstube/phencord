//! The few fields of Discord's events that tell who streams where.

use phencord_sdk::deserialize_opt_id;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct VoiceStatePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub guild_id:    Option<String>,
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub user_id:     Option<String>,
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub channel_id:  Option<String>,
   #[serde(default)]
   pub self_stream: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct VoiceStatesPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub guild_id:     Option<String>,
   #[serde(default)]
   pub voice_states: Option<Vec<VoiceStatePayload>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GuildPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub id:           Option<String>,
   #[serde(default)]
   pub voice_states: Option<Vec<VoiceStatePayload>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ReadyPayload {
   #[serde(default)]
   pub guilds: Option<Vec<GuildPayload>>,
}
