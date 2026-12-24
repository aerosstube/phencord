//! Finds out whose profile is open.
//!
//! The one that pops up has the number of the person around it. The one beside
//! a direct message says only in the element of the username whose it is.

#![forbid(unsafe_code)]

use crate::types_v2_ui::{
   UiAncestorInfo,
   UiLeafTarget,
   UiNodeSnapshot,
   UiTarget,
};

const BODY_ID: &str = "profile-body";
const POPOUT_ID: &str = "profile-popout";
const USERNAME_PREFIX: &str = "profile-open-username-";
/// Names of elements that go on with the number of a person.
const PERSON_PREFIXES: [&str; 4] = [
   "profile-connections-",
   "profile-body-",
   "popout-frame-",
   "member-row-",
];

/// A profile on the screen, seen at its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
   pub user_id:   String,
   /// It stands beside a direct message. That one leaves its margin to what
   /// stands in it.
   pub beside_dm: bool,
}

#[derive(Debug, Default)]
pub struct OpenProfile {
   beside_dm: Option<String>,
}

impl OpenProfile {
   /// The elements whose snapshots [`OpenProfile::name`] and
   /// [`OpenProfile::body`] read. They come first among the targets of a
   /// plugin.
   pub fn targets() -> Vec<UiTarget> {
      vec![
         UiTarget::Leaf(UiLeafTarget::IdOrAutomation(BODY_ID.to_owned())),
         UiTarget::Leaf(UiLeafTarget::IdOrAutomationPrefix(
            USERNAME_PREFIX.to_owned(),
         )),
      ]
   }

   /// `None` if `node` is not a username in a profile, else whether the profile
   /// beside the direct message belongs to somebody else from now on. It has
   /// been drawn by then and has to be drawn again.
   pub fn name(&mut self, node: &UiNodeSnapshot) -> Option<bool> {
      let mut names = names(node.id_name.as_deref(), node.automation_id.as_deref());
      let user = names.find_map(|name| name.strip_prefix(USERNAME_PREFIX))?;
      if !is_snowflake(user) || has_ancestor(node, POPOUT_ID) {
         return Some(false);
      }
      let changed = self.beside_dm.as_deref() != Some(user);
      self.beside_dm = Some(user.to_owned());
      Some(changed)
   }

   /// The profile `node` is the body of.
   pub fn body(&self, node: &UiNodeSnapshot) -> Option<Profile> {
      if node.matched_target_idx != 0 || has_ancestor(node, BODY_ID) {
         return None;
      }
      let named = person_named(node.id_name.as_deref(), node.automation_id.as_deref())
         .or_else(|| node.ancestors.iter().find_map(person_around));
      if let Some(user_id) = named {
         return Some(Profile {
            user_id,
            beside_dm: false,
         });
      }
      let user_id = self
         .beside_dm
         .clone()
         .filter(|_| !has_ancestor(node, POPOUT_ID))?;
      Some(Profile {
         user_id,
         beside_dm: true,
      })
   }
}

fn names<'a>(id: Option<&'a str>, automation: Option<&'a str>) -> impl Iterator<Item = &'a str> {
   id.into_iter().chain(automation)
}

fn has_ancestor(node: &UiNodeSnapshot, name: &str) -> bool {
   let mut all = node
      .ancestors
      .iter()
      .flat_map(|a| names(a.id_name.as_deref(), a.automation_id.as_deref()));
   all.any(|ancestor| ancestor == name)
}

fn is_snowflake(id: &str) -> bool {
   (17..=20).contains(&id.len())
      && id.bytes().all(|b| b.is_ascii_digit())
      && id.parse::<u64>().is_ok()
}

fn person_named(id: Option<&str>, automation: Option<&str>) -> Option<String> {
   let person = |name: &str| {
      // `rail-dm-<channel>-<person>`
      let user = match name.strip_prefix("rail-dm-") {
         Some(rest) => rest.split('-').nth(1),
         None => {
            let mut prefixes = PERSON_PREFIXES.iter();
            let rest = prefixes.find_map(|prefix| name.strip_prefix(prefix));
            rest.and_then(|rest| rest.split(['-', '.']).next())
         },
      };
      user.filter(|user| is_snowflake(user)).map(str::to_owned)
   };
   names(id, automation).find_map(person)
}

fn person_around(ancestor: &UiAncestorInfo) -> Option<String> {
   let named = person_named(
      ancestor.id_name.as_deref(),
      ancestor.automation_id.as_deref(),
   );
   named.or_else(|| {
      // Elements without a name of their own have a number that means nobody.
      let number = ancestor
         .id_number
         .filter(|_| ancestor.id_name.as_deref() != Some("el"));
      number.map(|n| n.to_string()).filter(|id| is_snowflake(id))
   })
}
