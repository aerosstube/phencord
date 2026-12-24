//! Bounded streaming message parsing, UTF-8 truncation, and ancestor helpers.

#![forbid(unsafe_code)]

use std::fmt;

use phencord_sdk::UiAncestorInfo;
use serde::de::{
   Deserializer,
   IgnoredAny,
   MapAccess,
   SeqAccess,
   Visitor,
};

pub const MAX_MSG_CACHE: usize = 512;
pub const MAX_TRANSLATION_CACHE: usize = 256;
/// More than 2000 letters of any alphabet.
pub const MAX_MSG_TEXT_BYTES: usize = 6_000;
pub const MAX_URL_BYTES: usize = 2_048;

/// Returns `true` for a valid Discord snowflake (`17..=22` ASCII digits,
/// non-zero `u64`).
pub fn is_snowflake(s: &str) -> bool {
   (17..=22).contains(&s.len())
      && s.bytes().all(|b| b.is_ascii_digit())
      && s.parse::<u64>().is_ok_and(|n| n > 0)
}

/// Strips ASCII/C1 control chars (optionally keeping `\n`) and Unicode BiDi
/// overrides.
pub fn sanitize_text(raw: &str, keep_newlines: bool) -> String {
   let mut out = String::with_capacity(raw.len());
   for ch in raw.chars() {
      let code = ch as u32;
      if keep_newlines && ch == '\n' {
         out.push('\n');
         continue;
      }
      let is_ctrl = code <= 0x1F || (0x7F..=0x9F).contains(&code);
      let is_bidi = matches!(
          code,
          0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069
      );
      if !is_ctrl && !is_bidi {
         out.push(ch);
      }
   }
   out
}

/// Truncates `s` to at most `max_bytes` strictly on a UTF-8 char boundary.
pub fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
   if s.len() <= max_bytes {
      return s.to_owned();
   }
   let mut end = max_bytes;
   while end > 0 && !s.is_char_boundary(end) {
      end -= 1;
   }
   s[..end].to_owned()
}

/// How many bytes `ch` takes inside an address.
pub const fn url_bytes(ch: char) -> usize {
   if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
      1
   } else {
      3 * ch.len_utf8()
   }
}

/// Cuts `text` into parts of at most `max`, measured with `size`. A part ends
/// with a line, else with a sentence, else with a word. No letter is lost.
pub fn split_text(text: &str, max: usize, size: fn(char) -> usize) -> Vec<&str> {
   let mut parts = Vec::new();
   let mut rest = text;
   while !rest.is_empty() {
      let mut used = 0;
      let fits = rest
         .char_indices()
         .find(|&(_, ch)| {
            used += size(ch);
            used > max
         })
         .map_or(rest.len(), |(at, _)| at);
      let end = if fits == rest.len() {
         fits
      } else {
         let head = &rest[..fits];
         let after = |mark: &str| head.rfind(mark).map(|at| at + mark.len());
         after("\n")
            .or_else(|| [". ", "! ", "? "].into_iter().filter_map(after).max())
            .or_else(|| after(" "))
            // One letter always goes, even when it does not fit.
            .unwrap_or_else(|| fits.max(rest.chars().next().map_or(1, char::len_utf8)))
      };
      let (part, tail) = rest.split_at(end);
      parts.push(part);
      rest = tail;
   }
   parts
}

/// Percent-encodes a query parameter value according to RFC 3986 unreserved
/// bytes.
pub fn encode_query_component(raw: &str) -> String {
   const HEX: &[u8; 16] = b"0123456789ABCDEF";
   let mut out = String::with_capacity(raw.len().saturating_mul(3).min(MAX_URL_BYTES));
   for &b in raw.as_bytes() {
      if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
         out.push(b as char);
      } else {
         out.push('%');
         out.push(HEX[(b >> 4) as usize] as char);
         out.push(HEX[(b & 0x0F) as usize] as char);
      }
   }
   out
}

/// The text of the message `id` in the page of messages that Discord sends.
pub fn text_in_page(page_json: &str, id: &str) -> Option<String> {
   let page: Vec<serde_json::Value> = serde_json::from_str(page_json).ok()?;
   let message = page.iter().find(|m| m["id"].as_str() == Some(id))?;
   message["content"].as_str().map(str::to_owned)
}

/// Extracts the nearest Discord message snowflake from `node.ancestors`.
pub fn ancestor_message_id(ancestors: &[UiAncestorInfo]) -> Option<String> {
   let row = ancestors
      .iter()
      .find(|a| a.id_name.as_deref() == Some("msg"))?;
   row.id_number.filter(|&n| n != 0).map(|n| n.to_string())
}

/// Minimal message fields extracted via streaming serde without a DOM tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedMessage {
   pub id:      Option<String>,
   pub content: String,
}

pub(crate) struct LenientOptId(pub Option<String>);
impl<'de> serde::Deserialize<'de> for LenientOptId {
   fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
      struct V;
      impl<'de> Visitor<'de> for V {
         type Value = Option<String>;
         fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a snowflake string, unsigned integer, or any ignored value")
         }
         fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
            let t = v.trim();
            Ok((!t.is_empty()).then(|| t.to_owned()))
         }
         fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
            let t = v.trim();
            if t.is_empty() {
               Ok(None)
            } else if t.len() == v.len() {
               Ok(Some(v))
            } else {
               Ok(Some(t.to_owned()))
            }
         }
         fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v.to_string()))
         }
         fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
            Ok(u64::try_from(v).ok().map(|n| n.to_string()))
         }
         fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(self)
         }
         fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
         }
         fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(None)
         }
      }
      d.deserialize_any(V).map(Self)
   }
}

pub(crate) struct LenientOptStr(pub Option<String>);
impl<'de> serde::Deserialize<'de> for LenientOptStr {
   fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
      struct V;
      impl<'de> Visitor<'de> for V {
         type Value = Option<String>;
         fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string or any ignored value")
         }
         fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
            Ok(Some(v.to_owned()))
         }
         fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
            Ok(Some(v))
         }
         fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(self)
         }
         fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
         }
         fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
         }
         fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(None)
         }
      }
      d.deserialize_any(V).map(Self)
   }
}

/// Parses `{ "id": ..., "content": ... }` strictly draining unknown fields with
/// `IgnoredAny`.
pub fn parse_message_payload(payload_json: &str) -> Option<ParsedMessage> {
   struct MsgVisitor;

   impl<'de> Visitor<'de> for MsgVisitor {
      type Value = ParsedMessage;

      fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
         f.write_str("a Discord message JSON object")
      }

      fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
      where
         A: MapAccess<'de>,
      {
         let mut out = ParsedMessage::default();
         while let Some(key) = map.next_key::<&str>()? {
            match key {
               "id" => out.id = map.next_value::<LenientOptId>()?.0,
               "content" => {
                  if let Some(text) = map.next_value::<LenientOptStr>()?.0 {
                     out.content =
                        truncate_utf8_bytes(&sanitize_text(&text, true), MAX_MSG_TEXT_BYTES);
                  }
               },
               _ => {
                  let _ = map.next_value::<IgnoredAny>()?;
               },
            }
         }
         Ok(out)
      }
   }

   let mut de = serde_json::Deserializer::from_str(payload_json);
   de.deserialize_map(MsgVisitor).ok()
}
