//! People whose roles nobody has told, and the way to ask Discord for them.
//!
//! Discord names the roles of a member in the member list, with a message, and
//! when it asks its server itself. A plugin that was switched on later, or with
//! the member list hidden, has not heard all of it.

#![forbid(unsafe_code)]

use std::collections::{
   BTreeMap,
   BTreeSet,
   VecDeque,
};

use phencord_sdk::{
   HostError,
   StoreQuery,
   StoreSnapshotEntry,
};

use crate::gateway::{
   MemberPayload,
   UserPayload,
};

/// Every person takes two of the sixteen places in a question.
const PEOPLE_AT_ONCE: usize = 8;
const MAX_OPEN: usize = 4;
const MAX_ASKED: usize = 4_096;

/// A server and somebody in it.
type Person = (u64, u64);

#[derive(Debug, Default)]
pub(crate) struct Unknown {
   /// Everybody is asked for once.
   asked:   BTreeSet<Person>,
   waiting: VecDeque<Person>,
   /// The questions without an answer yet.
   open:    BTreeMap<u64, Vec<Person>>,
}

impl Unknown {
   pub(crate) fn want(&mut self, person: Person) {
      if self.asked.len() < MAX_ASKED && self.asked.insert(person) {
         self.waiting.push_back(person);
      }
   }

   pub(crate) fn ask(&mut self, mut read: impl FnMut(&[StoreQuery]) -> Result<u64, HostError>) {
      while !self.waiting.is_empty() && self.open.len() < MAX_OPEN {
         let count = self.waiting.len().min(PEOPLE_AT_ONCE);
         let people: Vec<Person> = self.waiting.drain(..count).collect();
         let queries = people.iter().flat_map(|(guild, user)| {
            [
               StoreQuery::Member(guild.to_string(), user.to_string()),
               StoreQuery::User(user.to_string()),
            ]
         });
         match read(&queries.collect::<Vec<_>>()) {
            Ok(question) => {
               self.open.insert(question, people);
            },
            // Too many questions at once, the next event asks again.
            Err(_) => {
               for person in people.into_iter().rev() {
                  self.waiting.push_front(person);
               }
               return;
            },
         }
      }
   }

   /// The server and the member of everybody Discord knows.
   pub(crate) fn answer(
      &mut self,
      question: u64,
      entries: &[StoreSnapshotEntry],
   ) -> Vec<(u64, MemberPayload)> {
      let people = self.open.remove(&question).unwrap_or_default();
      let said = |place: usize| {
         let entry = entries
            .iter()
            .find(|entry| usize::from(entry.query_index) == place);
         entry.and_then(|entry| entry.snapshot_json.as_deref())
      };
      let members = people
         .into_iter()
         .enumerate()
         .filter_map(|(at, (guild, _))| {
            let member: MemberPayload = serde_json::from_str(said(2 * at)?).ok()?;
            let user: Option<UserPayload> =
               said(2 * at + 1).and_then(|user| serde_json::from_str(user).ok());
            Some((guild, MemberPayload { user, ..member }))
         });
      members.collect()
   }
}
