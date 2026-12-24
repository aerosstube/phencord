//! The status `AutoDndWhilePlaying` gives the account while a game runs, and
//! the way back.
//!
//! Discord keeps the new status in the account, also when it is closed or the
//! plugin goes off before the game ends. The status from before the game waits
//! for that among the ones that come back with the plugin, and on the disk.

#![forbid(unsafe_code)]

use std::{
   collections::BTreeMap,
   sync::{
      PoisonError,
      atomic::Ordering,
   },
};

use phencord_common::PhencordPaths;
use phencord_sdk::types_v2_system::{
   AutoDndPolicy,
   UserStatus,
};

use super::{
   super::store,
   AUTO_DND_ACTIVE,
   STORE,
   V2PolicyStore,
   upsert_opt,
};

const BEFORE_GAME: &str = "statusBeforeGame";

#[derive(Debug, Default)]
pub(super) struct AutoDnd {
   pub(super) policies: BTreeMap<String, AutoDndPolicy>,
   playing:             bool,
   /// What the account had before a game during which Discord was closed.
   left_behind:         Option<UserStatus>,
   paths:               Option<PhencordPaths>,
}

impl AutoDnd {
   fn stop_without_policy(&mut self) {
      if !self.policies.values().any(|policy| policy.enabled) {
         self.playing = false;
         self.left_behind = None;
      }
   }

   /// `restored` is the status that comes back now that the plugin is off.
   pub(super) fn revoke(&mut self, plugin_id: &str, restored: Option<UserStatus>) {
      self.policies.remove(plugin_id);
      self.stop_without_policy();
      if restored.is_some() {
         self.keep(plugin_id, None);
      }
   }

   /// Keeps the status from before a game on the disk, none when there is
   /// nothing left to bring back.
   fn keep(&self, plugin_id: &str, status: Option<UserStatus>) {
      let Some(paths) = &self.paths else {
         return;
      };
      let entry = status.map(|status| (BEFORE_GAME.to_owned(), status_to_code(status).to_string()));
      let name = file_of(plugin_id);
      if let Err(err) = store::enqueue_async_store_write(paths, &name, entry.into_iter().collect())
      {
         log::warn!("wasm_plugins: status from before the game is not on the disk: {err}");
      }
   }
}

/// No plugin has an id with a colon, so this is not the store of one.
fn file_of(plugin_id: &str) -> String {
   format!("{plugin_id}:{BEFORE_GAME}")
}

pub(in crate::wasm_bridge) fn kept(paths: &PhencordPaths, plugin_id: &str) -> Option<UserStatus> {
   let entries = store::load_store_file_from(paths, &file_of(plugin_id)).ok()?;
   status_of_code(entries.get(BEFORE_GAME)?.parse().ok()?)
}

const fn status_to_code(status: UserStatus) -> u8 {
   match status {
      UserStatus::Online => 0,
      UserStatus::Idle => 1,
      UserStatus::Dnd => 2,
      UserStatus::Invisible => 3,
   }
}

const fn status_of_code(code: u8) -> Option<UserStatus> {
   match code {
      0 => Some(UserStatus::Online),
      1 => Some(UserStatus::Idle),
      2 => Some(UserStatus::Dnd),
      3 => Some(UserStatus::Invisible),
      _ => None,
   }
}

pub(in crate::wasm_bridge) fn set_auto_dnd_paths(paths: &PhencordPaths) {
   let mut st = STORE.write().unwrap_or_else(PoisonError::into_inner);
   st.auto_dnd.paths = Some(paths.clone());
}

pub(in crate::wasm_bridge) fn set_auto_dnd_policy(
   plugin_id: &str,
   policy: Option<&AutoDndPolicy>,
) -> bool {
   let paths = {
      let st = STORE.read().unwrap_or_else(PoisonError::into_inner);
      let is_new = policy.is_some() && !st.auto_dnd.policies.contains_key(plugin_id);
      st.auto_dnd.paths.clone().filter(|_| is_new)
   };
   let left_behind = paths.and_then(|paths| kept(&paths, plugin_id));
   let mut st = STORE.write().unwrap_or_else(PoisonError::into_inner);
   upsert_opt(&mut st.auto_dnd.policies, plugin_id, policy);
   st.auto_dnd.left_behind = left_behind.or(st.auto_dnd.left_behind);
   st.auto_dnd.stop_without_policy();
   st.sync_atomics()
}

pub(crate) fn auto_dnd_status_override(has_playing_game: bool, current_status: u8) -> Option<u8> {
   if !AUTO_DND_ACTIVE.load(Ordering::Acquire) || !has_playing_game {
      return None;
   }
   let st = STORE.read().unwrap_or_else(PoisonError::into_inner);
   let policy = st.auto_dnd.policies.values().find(|p| p.enabled)?;
   if policy.exclude_invisible && (current_status == 3 || current_status == 4) {
      return None;
   }
   Some(status_to_code(policy.target_status))
}

/// The status the account gets now, if a game began or ended.
pub(crate) fn auto_dnd_on_presence_game(
   has_playing_game: bool,
   raw_status_code: u8,
) -> Option<UserStatus> {
   if !AUTO_DND_ACTIVE.load(Ordering::Acquire) {
      return None;
   }
   let mut guard = STORE.write().unwrap_or_else(PoisonError::into_inner);
   let V2PolicyStore {
      auto_dnd,
      restore_statuses,
      ..
   } = &mut *guard;
   let mut policies = auto_dnd.policies.iter();
   let (plugin_id, policy) = policies.find(|(_, policy)| policy.enabled)?;
   let (plugin_id, target) = (plugin_id.clone(), policy.target_status);
   let is_hidden = policy.exclude_invisible && raw_status_code == 3;
   if auto_dnd.playing {
      if has_playing_game {
         return None;
      }
      auto_dnd.playing = false;
      let before = restore_statuses.remove(&plugin_id)?;
      auto_dnd.keep(&plugin_id, None);
      return Some(before);
   }
   let status = status_of_code(raw_status_code)?;
   auto_dnd.playing = has_playing_game;
   let left_behind = auto_dnd.left_behind.take();
   if has_playing_game && status == target {
      // The game may run since before Discord was started again.
      restore_statuses.extend(left_behind.map(|before| (plugin_id, before)));
      return None;
   }
   if left_behind.is_some() {
      auto_dnd.keep(&plugin_id, None);
   }
   if !has_playing_game {
      // By now somebody may have chosen another status elsewhere.
      return left_behind.filter(|_| status == target);
   }
   if is_hidden {
      return None;
   }
   auto_dnd.keep(&plugin_id, Some(status));
   restore_statuses.insert(plugin_id, status);
   Some(target)
}
