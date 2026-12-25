//! What a card says about people, servers and groups that are gone.

use crate::{
   RelationshipRemovalEvent,
   RelationshipRemovalKind,
};

/// The card has room for two lines of about this many letters together.
const CARD_CHARS: usize = 90;

/// The title and the text of one card for everything that is gone.
pub fn removal_card(events: &[&RelationshipRemovalEvent]) -> (String, String) {
   if let [event] = events {
      return (event.title.clone(), event.body.clone());
   }
   let kinds = [
      RelationshipRemovalKind::FriendRemoved,
      RelationshipRemovalKind::FriendRequestCancelled,
      RelationshipRemovalKind::ServerRemoved,
      RelationshipRemovalKind::GroupRemoved,
   ];
   let mut gone: Vec<(RelationshipRemovalKind, Vec<&str>)> = Vec::new();
   for kind in kinds {
      let of_kind = events.iter().filter(|event| event.kind == kind);
      let names: Vec<&str> = of_kind.map(|event| event.name.as_str()).collect();
      if !names.is_empty() {
         gone.push((kind, names));
      }
   }
   let count = events.len();
   if let [(kind, names)] = &gone[..] {
      let (title, before, after) = match kind {
         RelationshipRemovalKind::FriendRemoved => {
            (
               format!("{count} Friends Removed"),
               "",
               " removed you as a friend.",
            )
         },
         RelationshipRemovalKind::FriendRequestCancelled => {
            let title = format!("{count} Friend Requests Cancelled");
            (title, "Friend requests with ", " were cancelled.")
         },
         RelationshipRemovalKind::ServerRemoved => {
            let title = format!("Removed From {count} Servers");
            (title, "You were removed from the servers ", ".")
         },
         RelationshipRemovalKind::GroupRemoved => {
            let title = format!("Removed From {count} Groups");
            (title, "You were removed from the groups ", ".")
         },
      };
      let names = listed(names, CARD_CHARS - before.len() - after.len());
      return (title, format!("{before}{names}{after}"));
   }
   let room = CARD_CHARS / gone.len().max(1);
   let parts = gone.iter().map(|(kind, names)| {
      let kind = match kind {
         RelationshipRemovalKind::FriendRemoved => "Friends",
         RelationshipRemovalKind::FriendRequestCancelled => "Requests",
         RelationshipRemovalKind::ServerRemoved => "Servers",
         RelationshipRemovalKind::GroupRemoved => "Groups",
      };
      format!("{kind}: {}.", listed(names, room - kind.len() - 4))
   });
   (
      format!("{count} Removals"),
      parts.collect::<Vec<_>>().join(" "),
   )
}

/// As many of the names as fit into `room` letters, and how many more there
/// are.
fn listed(names: &[&str], room: usize) -> String {
   let some = |shown: usize| {
      let more = names.len() - shown;
      let more = (more > 0).then(|| format!("{more} more"));
      let mut words: Vec<&str> = names[..shown].to_vec();
      words.extend(more.as_deref());
      match &words[..] {
         [before @ .., last] if !before.is_empty() => format!("{} and {last}", before.join(", ")),
         _ => words.concat(),
      }
   };
   // Dropping " and N more" can make showing every name shorter than showing
   // all but one, so check the full list once when it could possibly fit.
   if names.len() <= room {
      let all = some(names.len());
      if all.chars().count() <= room {
         return all;
      }
   }
   let mut best = None;
   for shown in 1..names.len() {
      let text = some(shown);
      if text.chars().count() <= room {
         best = Some(text);
      } else {
         break;
      }
   }
   best.unwrap_or_else(|| {
      let first: String = names[0].chars().take(room.saturating_sub(1)).collect();
      first + "…"
   })
}
