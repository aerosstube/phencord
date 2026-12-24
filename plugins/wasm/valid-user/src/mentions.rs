//! Finds out whom an `@unknown-user` in a message stands for.
//!
//! Discord writes the same words for everybody it does not know and keeps the
//! number to itself. The text of the message has it, and the place of a mention
//! on the screen says which one of that text it is.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use phencord_sdk::BoundedCache;

use crate::cache::is_valid_snowflake;

pub const MAX_MESSAGES: usize = 1_024;
const MAX_MENTIONS_PER_PART: usize = 64;
const CHAT_ROW_PREFIX: &str = "chat-row-";

/// What Discord 2.0.102043 writes behind the `@`, in all of its languages.
const UNKNOWN_USER: &[&str] = &[
   "unknown-user",
   "bilinmeyen-kullanıcı",
   "ismeretlen-felhasználó",
   "neznámý-uživatel",
   "nežinomas-naudotojas",
   "nepoznati-korisnik",
   "nieznany-użytkownik",
   "người-dùng-không-xác-định",
   "okänd-användare",
   "onbekende-gebruiker",
   "tuntematon-käyttäjä",
   "ukendt-bruger",
   "ukjent-bruker",
   "unbekannter-Benutzer",
   "usuario-desconocido",
   "usuário-desconhecido",
   "utente-sconosciuto",
   "utilisateur-inconnu",
   "utilizator-necunoscut",
   "άγνωστος-χρήστης",
   "неизвестен-потребител",
   "неизвестный-пользователь",
   "невідомий-користувач",
   "अनजान-यूज़र",
   "ไม่ทราบ-ผู้ใช้",
   "不明なユーザー",
   "未知用户",
   "未知使用者",
   "알수없는-사용자",
];

/// Whether `text` is a mention of somebody Discord does not know.
pub fn is_unknown_user(text: &str) -> bool {
   text
      .strip_prefix('@')
      .is_some_and(|name| UNKNOWN_USER.contains(&name))
}

/// Where a mention stands, from a name like
/// `chat-row-<message>.2.0.0.kembed-0.1.0.0.r1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
   pub message: String,
   /// The number of the embed, none for what the author wrote.
   pub embed:   Option<u32>,
   /// Discord counts it up when it lays the message out in another way.
   version:     String,
   /// Smaller for what comes earlier in the text.
   order:       Vec<u32>,
}

impl Place {
   pub fn from_path(id_path: &[String]) -> Option<Self> {
      let row = id_path
         .iter()
         .rev()
         .find_map(|name| name.strip_prefix(CHAT_ROW_PREFIX))?;
      let mut steps = row.split('.');
      let message = steps.next().filter(|id| is_valid_snowflake(id))?.to_owned();
      let version = steps.next()?.to_owned();
      let mut embed = None;
      let mut order = Vec::new();
      for step in steps {
         if let Some(number) = step.strip_prefix("kembed-") {
            embed = Some(number.parse().ok()?);
            order.clear();
         } else {
            order.push(step.strip_prefix('r').unwrap_or(step).parse().ok()?);
         }
      }
      Some(Self {
         message,
         embed,
         version,
         order,
      })
   }
}

/// The mentions in the text of a message in their order, none for a role or
/// everybody. What stands in code is no mention.
pub fn mentions_in(text: &str) -> Vec<Option<String>> {
   let mut found = Vec::new();
   let mut rest = text;
   while found.len() < MAX_MENTIONS_PER_PART {
      let Some(at) = rest.find(['\\', '`', '<', '@']) else {
         break;
      };
      rest = &rest[at..];
      let taken = if let Some(escaped) = rest.strip_prefix('\\') {
         1 + escaped.chars().next().map_or(0, char::len_utf8)
      } else if rest.starts_with('`') {
         let fence = rest.len() - rest.trim_start_matches('`').len();
         rest[fence..]
            .find(&rest[..fence])
            .map_or(fence, |end| end + 2 * fence)
      } else if let Some((len, user)) = mention_at(rest) {
         found.push(user);
         len
      } else {
         1
      };
      rest = &rest[taken..];
   }
   found
}

/// The length of the mention at the start of `text` and whom it means.
fn mention_at(text: &str) -> Option<(usize, Option<String>)> {
   for all in ["@everyone", "@here"] {
      if text.starts_with(all) {
         return Some((all.len(), None));
      }
   }
   let inner = text.strip_prefix("<@")?;
   let inner = &inner[..inner.find('>')?];
   let len = inner.len() + 3;
   if let Some(role) = inner.strip_prefix('&') {
      return is_valid_snowflake(role).then_some((len, None));
   }
   let user = inner.strip_prefix('!').unwrap_or(inner);
   is_valid_snowflake(user).then(|| (len, Some(user.to_owned())))
}

/// The text of the author or of one embed.
#[derive(Debug, Default)]
struct Part {
   users:   Vec<Option<String>>,
   version: String,
   /// The mentions seen on the screen, and whether Discord knows them.
   seen:    BTreeMap<Vec<u32>, bool>,
}

impl Part {
   fn whole(&self) -> bool {
      self.seen.len() == self.users.len()
   }

   fn user_at(&self, order: &[u32]) -> Option<&str> {
      if self.whole() {
         let index = self.seen.keys().position(|seen| seen == order)?;
         return self.users[index].as_deref();
      }
      // Something here only looks like a mention, or not all of them have been
      // drawn yet. One person needs no order.
      let mut users = self.users.iter().flatten();
      let first = users.next()?;
      users.all(|user| user == first).then_some(first)
   }
}

/// The mentions of the messages that have some.
#[derive(Debug)]
pub struct Mentions {
   messages: BoundedCache<BTreeMap<Option<u32>, Part>>,
   /// Messages with an unknown user that nobody has read.
   missed:   BoundedCache<()>,
}

impl Default for Mentions {
   fn default() -> Self {
      Self {
         messages: BoundedCache::new(MAX_MESSAGES),
         missed:   BoundedCache::new(MAX_MESSAGES),
      }
   }
}

impl Mentions {
   /// Reads the text of a message and those of its embeds. True if a mention in
   /// it is on the screen already and waits for this.
   pub fn read<'t>(
      &mut self,
      message: &str,
      parts: impl IntoIterator<Item = (Option<u32>, &'t str)>,
   ) -> bool {
      let mut found = BTreeMap::<Option<u32>, Part>::new();
      for (embed, text) in parts {
         let users = mentions_in(text);
         if !users.is_empty() {
            found.entry(embed).or_default().users.extend(users);
         }
      }
      if found.is_empty() {
         self.messages.remove(message);
         return false;
      }
      self.messages.insert(message.to_owned(), found);
      self.missed.remove(message).is_some()
   }

   /// Who is mentioned at `place`, if that is clear already, and whether the
   /// mentions drawn before it can be told apart only now.
   pub fn look_up(&mut self, place: &Place, unknown: bool) -> (Option<String>, bool) {
      let Some(parts) = self.messages.get_mut(&place.message) else {
         if unknown {
            self.missed.insert(place.message.clone(), ());
         }
         return (None, false);
      };
      let Some(part) = parts.get_mut(&place.embed) else {
         return (None, false);
      };
      if part.version != place.version {
         part.version.clone_from(&place.version);
         part.seen.clear();
      }
      let was_whole = part.whole();
      if part.seen.len() <= MAX_MENTIONS_PER_PART {
         part.seen.insert(place.order.clone(), unknown);
      }
      let others_wait = !was_whole
         && part.whole()
         && part
            .seen
            .iter()
            .any(|(order, unknown)| *unknown && *order != place.order);
      (part.user_at(&place.order).map(str::to_owned), others_wait)
   }

   pub fn clear(&mut self) {
      self.messages.clear();
      self.missed.clear();
   }
}
