//! The few fields of Discord's events that tell who streams where.

use phencord_sdk::deserialize_opt_id;
use serde::Deserialize;
use serde_json::Value;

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

/// `VOICE_STATE_UPDATE_BATCH`, and `PASSIVE_UPDATE_V2` for servers that are not
/// open.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct VoiceStatesPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub guild_id:             Option<String>,
   #[serde(default, alias = "updated_voice_states")]
   pub voice_states:         Option<Vec<VoiceStatePayload>>,
   #[serde(default)]
   pub removed_voice_states: Option<Vec<Value>>,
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
