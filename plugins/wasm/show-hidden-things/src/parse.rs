//! What `showHiddenThings` reads from the events of Discord.

#![forbid(unsafe_code)]

use phencord_sdk::deserialize_opt_id;
use serde::{
   Deserialize,
   Deserializer,
};

// Discord caps guild names at 100 Unicode scalars, up to 400 UTF-8 bytes.
pub(crate) const MAX_STR_BYTES: usize = 400;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
   let y = if m <= 2 { y - 1 } else { y };
   let era = y.div_euclid(400);
   let yoe = y - era * 400;
   let mp = m + if m > 2 { -3 } else { 9 };
   let doy = (153 * mp + 2) / 5 + d - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// Pure-safe ISO-8601 UTC timestamp parser (`YYYY-MM-DDTHH:MM:SS[.frac](Z|+00:00)`).
pub fn parse_iso8601_unix_ms(raw: &str) -> Option<u64> {
   let s = raw.trim();
   if s.len() < 20 {
      return None;
   }
   let b = s.as_bytes();
   if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
      return None;
   }
   let year: i64 = s.get(0..4)?.parse().ok()?;
   let month: i64 = s.get(5..7)?.parse().ok()?;
   let day: i64 = s.get(8..10)?.parse().ok()?;
   let hour: i64 = s.get(11..13)?.parse().ok()?;
   let min: i64 = s.get(14..16)?.parse().ok()?;
   let sec: i64 = s.get(17..19)?.parse().ok()?;
   if !(1..=12).contains(&month)
      || !(1..=31).contains(&day)
      || !(0..=23).contains(&hour)
      || !(0..=59).contains(&min)
      || !(0..=59).contains(&sec)
   {
      return None;
   }
   let rest = s.get(19..)?;
   let (frac_ms, tz) = if let Some(after_dot) = rest.strip_prefix('.') {
      let digits_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
      let digits = after_dot.get(..digits_len)?;
      let ms = match digits.len() {
         0 => 0u64,
         1 => digits.parse::<u64>().ok()?.saturating_mul(100),
         2 => digits.parse::<u64>().ok()?.saturating_mul(10),
         _ => digits.get(..3)?.parse::<u64>().ok()?,
      };
      (ms, after_dot.get(digits_len..)?)
   } else {
      (0, rest)
   };
   if tz != "Z" && tz != "+00:00" && tz != "-00:00" {
      return None;
   }
   let days = days_from_civil(year, month, day);
   if days < 0 {
      return None;
   }
   let total_secs = days
      .checked_mul(86_400)?
      .checked_add(hour * 3_600 + min * 60 + sec)?;
   u64::try_from(total_secs)
      .ok()?
      .checked_mul(1_000)?
      .checked_add(frac_ms)
}

/// Tells a field that was left out, `None`, from one that is `null`.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
   D: Deserializer<'de>,
   T: Deserialize<'de>,
{
   Option::deserialize(d).map(Some)
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct UserPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MemberPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) guild_id:                     Option<String>,
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) user_id:                      Option<String>,
   #[serde(default)]
   pub(crate) user:                         Option<UserPayload>,
   #[serde(default, deserialize_with = "present")]
   pub(crate) communication_disabled_until: Option<Option<String>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct IncidentsPayload {
   #[serde(default)]
   pub(crate) invites_disabled_until: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GuildPropsPayload {
   #[serde(default)]
   pub(crate) name:           Option<String>,
   #[serde(default)]
   pub(crate) features:       Option<Vec<String>>,
   #[serde(default, deserialize_with = "present")]
   pub(crate) incidents_data: Option<Option<IncidentsPayload>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GuildPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) id:             Option<String>,
   #[serde(default)]
   pub(crate) unavailable:    Option<bool>,
   #[serde(default)]
   pub(crate) name:           Option<String>,
   #[serde(default)]
   pub(crate) features:       Option<Vec<String>>,
   #[serde(default, deserialize_with = "present")]
   pub(crate) incidents_data: Option<Option<IncidentsPayload>>,
   /// Where `READY` has these three.
   #[serde(default)]
   pub(crate) properties:     Option<GuildPropsPayload>,
   #[serde(default)]
   pub(crate) members:        Option<Vec<MemberPayload>>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ReadyPayload {
   #[serde(default)]
   pub(crate) guilds: Vec<GuildPayload>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MemberListPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) guild_id: Option<String>,
   #[serde(default)]
   pub(crate) ops:      Vec<MemberListOp>,
   /// `GUILD_MEMBERS_CHUNK` has these instead.
   #[serde(default)]
   pub(crate) members:  Vec<MemberPayload>,
}

/// `SYNC` brings `items`, `INSERT` and `UPDATE` one `item`.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct MemberListOp {
   #[serde(default)]
   pub(crate) items: Vec<MemberListItem>,
   #[serde(default)]
   pub(crate) item:  Option<MemberListItem>,
}

/// A person, or the heading of a group.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct MemberListItem {
   #[serde(default)]
   pub(crate) member: Option<MemberPayload>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MessagePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub(crate) id:     Option<String>,
   #[serde(default)]
   pub(crate) author: Option<UserPayload>,
}
