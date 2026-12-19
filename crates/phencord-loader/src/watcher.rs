//! Hot-reload file watcher for Phencord config and themes (explicitly excluding
//! `plugin-data/`).

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      LazyLock,
      Mutex,
      PoisonError,
      mpsc::{
         Receiver,
         RecvTimeoutError,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use notify::{
   Event,
   RecommendedWatcher,
   RecursiveMode,
   Watcher,
};
use phencord_common::{
   PhencordConfig,
   PhencordPaths,
   paths::{
      file_sha256_bytes,
      sha256_bytes,
   },
};

/// Quiet interval after the last relevant filesystem event before triggering a
/// hot-reload.
pub(crate) const DEBOUNCE_QUIET: Duration = Duration::from_millis(150);
/// Upper bound on how long continuous bursts may defer a reload.
pub(crate) const DEBOUNCE_MAX_DELAY: Duration = Duration::from_millis(600);

/// Tracks the SHA-256 digest of the bytes Phencord last wrote to `config.json`
/// so the watcher suppresses duplicate reloads of our own saves without
/// swallowing subsequent external edits.
pub(crate) struct OwnWriteTracker {
   last_hash: Mutex<Option<[u8; 32]>>,
}

impl OwnWriteTracker {
   pub(crate) fn new() -> Self {
      Self {
         last_hash: Mutex::new(None),
      }
   }

   pub(crate) fn record_config(&self, cfg: &PhencordConfig) -> Option<[u8; 32]> {
      let digest = config_payload_hash(cfg);
      let mut guard = self
         .last_hash
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      let prev = *guard;
      if let Some(hash) = digest {
         *guard = Some(hash);
      }
      prev
   }

   pub(crate) fn restore(&self, prev: Option<[u8; 32]>) {
      *self
         .last_hash
         .lock()
         .unwrap_or_else(PoisonError::into_inner) = prev;
   }

   pub(crate) fn current(&self) -> Option<[u8; 32]> {
      *self
         .last_hash
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
   }

   fn matches_file(&self, config_file: &Path) -> bool {
      let Some(expected) = self.current() else {
         return false;
      };
      file_sha256_bytes(config_file).ok() == Some(expected)
   }

   pub(crate) fn clear_if_matches(&self, expected: [u8; 32]) {
      let mut guard = self
         .last_hash
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      if *guard == Some(expected) {
         *guard = None;
      }
   }
}

static OWN_CONFIG_WRITE: LazyLock<OwnWriteTracker> = LazyLock::new(OwnWriteTracker::new);

fn config_payload_hash(cfg: &PhencordConfig) -> Option<[u8; 32]> {
   let mut payload = serde_json::to_string_pretty(cfg).ok()?;
   payload.push('\n');
   Some(sha256_bytes(payload.as_bytes()))
}

/// Records the digest of `cfg` right before Phencord saves `config.json` so the
/// watcher skips reloading while `config.json` still contains those exact
/// bytes. Returns the previous digest so callers can restore it if `save`
/// fails.
pub(crate) fn mark_self_config_write(cfg: &PhencordConfig) -> Option<[u8; 32]> {
   OWN_CONFIG_WRITE.record_config(cfg)
}

/// Restores the previously recorded own-write digest after a failed
/// `PhencordConfig::save`.
pub(crate) fn restore_self_config_write(prev: Option<[u8; 32]>) {
   OWN_CONFIG_WRITE.restore(prev);
}

fn is_config_atomic_tmp(p: &Path, root: &Path) -> bool {
   if p.parent() != Some(root) {
      return false;
   }
   p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
      name.starts_with("config.") && (name.ends_with(".tmp") || name.ends_with(".bak"))
   })
}

struct RootPaths {
   paths:           PhencordPaths,
   plugin_data_dir: PathBuf,
   config_tmp:      PathBuf,
}

impl RootPaths {
   fn new(paths: PhencordPaths) -> Self {
      let plugin_data_dir = paths.root.join("plugin-data");
      let config_tmp = paths.config_file.with_extension("json.tmp");
      Self {
         paths,
         plugin_data_dir,
         config_tmp,
      }
   }

   fn ignores(&self, p: &Path) -> bool {
      is_ignored_under_root(p, &self.paths, &self.plugin_data_dir, &self.config_tmp)
   }

   fn is_config_or_root(&self, p: &Path) -> bool {
      p == self.paths.config_file || p == self.paths.root
   }
}

fn canonical_root_paths(paths: &PhencordPaths) -> Vec<RootPaths> {
   let Ok(canon_root) = fs::canonicalize(&paths.root) else {
      return Vec::new();
   };
   let mut out = Vec::new();
   if canon_root != paths.root {
      out.push(RootPaths::new(PhencordPaths::from_root(canon_root.clone())));
   }
   let stripped = phencord_common::windows_shell::strip_verbatim_prefix(&canon_root);
   if stripped != canon_root && stripped != paths.root {
      out.push(RootPaths::new(PhencordPaths::from_root(stripped)));
   }
   out
}

fn is_builtin_plugin_temp(p: &Path, plugins_dir: &Path) -> bool {
   let Ok(rel) = p.strip_prefix(plugins_dir) else {
      return false;
   };
   let Some(std::path::Component::Normal(first)) = rel.components().next() else {
      return false;
   };
   first.to_str().is_some_and(|name| {
      name.starts_with(".plugins-builtin-new.") || name.starts_with(".plugins-builtin-old.")
   })
}

fn is_ignored_under_root(
   p: &Path,
   paths: &PhencordPaths,
   plugin_data_dir: &Path,
   config_tmp: &Path,
) -> bool {
   p.starts_with(&paths.logs_dir)
      || p.starts_with(&paths.cache_dir)
      || p.starts_with(&paths.shadow_dir)
      || p.starts_with(plugin_data_dir)
      || is_builtin_plugin_temp(p, &paths.plugins_dir)
      || p == config_tmp
      || is_config_atomic_tmp(p, &paths.root)
}

#[cfg(test)]
pub(crate) fn is_ignored_watcher_path(
   p: &Path,
   paths: &PhencordPaths,
   plugin_data_dir: &Path,
   config_tmp: &Path,
) -> bool {
   if is_ignored_under_root(p, paths, plugin_data_dir, config_tmp) {
      return true;
   }
   canonical_root_paths(paths).iter().any(|r| r.ignores(p))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventAction {
   Ignore,
   ConfigOnly,
   NonConfig,
}

fn classify_event(
   event: &Event,
   paths: &PhencordPaths,
   plugin_data_dir: &Path,
   config_tmp: &Path,
   alt_roots: &[RootPaths],
   own_writes: &OwnWriteTracker,
) -> EventAction {
   if event.need_rescan() {
      return EventAction::NonConfig;
   }

   let mut any_relevant = false;
   let mut config_only = true;
   for p in &event.paths {
      if is_ignored_under_root(p, paths, plugin_data_dir, config_tmp)
         || alt_roots.iter().any(|r| r.ignores(p))
      {
         continue;
      }
      any_relevant = true;
      let is_cfg_or_root = p == &paths.config_file
         || p == &paths.root
         || alt_roots.iter().any(|r| r.is_config_or_root(p));
      if !is_cfg_or_root {
         config_only = false;
      }
   }

   if !any_relevant {
      return EventAction::Ignore;
   }

   if config_only {
      if own_writes.matches_file(&paths.config_file) {
         return EventAction::Ignore;
      }
      EventAction::ConfigOnly
   } else {
      EventAction::NonConfig
   }
}

#[derive(Clone, Copy)]
struct PendingReload {
   first_event: Instant,
   last_event:  Instant,
   config_only: bool,
}

impl PendingReload {
   fn deadline(self, quiet: Duration, max_delay: Duration) -> Instant {
      (self.last_event + quiet).min(self.first_event + max_delay)
   }
}

pub(crate) trait EventStream {
   fn now(&self) -> Instant;
   fn recv(&mut self) -> Result<notify::Result<Event>, RecvTimeoutError>;
   fn recv_timeout(&mut self, timeout: Duration)
   -> Result<notify::Result<Event>, RecvTimeoutError>;
}

struct ChannelEventStream<'a> {
   rx: &'a Receiver<notify::Result<Event>>,
}

impl EventStream for ChannelEventStream<'_> {
   fn now(&self) -> Instant {
      Instant::now()
   }

   fn recv(&mut self) -> Result<notify::Result<Event>, RecvTimeoutError> {
      self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
   }

   fn recv_timeout(
      &mut self,
      timeout: Duration,
   ) -> Result<notify::Result<Event>, RecvTimeoutError> {
      self.rx.recv_timeout(timeout)
   }
}

fn flush_pending<F: FnMut()>(
   paths: &PhencordPaths,
   own_writes: &OwnWriteTracker,
   config_only: bool,
   on_reload: &mut F,
) {
   if let Some(expected) = own_writes.current() {
      let disk = file_sha256_bytes(&paths.config_file).ok();
      if config_only && disk == Some(expected) {
         return;
      }
      if disk != Some(expected) {
         own_writes.clear_if_matches(expected);
      }
   }
   on_reload();
}

/// Trailing-debounce event loop with a bounded maximum wait (`max_delay`).
///
/// Waits until relevant events stop for `quiet` before invoking `on_reload`, so
/// rapid edits, multi-step writes, and temp-file renames always load the final
/// on-disk state. Under continuous bursts the reload still runs at least once
/// every `max_delay` and once more after events stop.
pub(crate) fn run_watcher_loop_with_stream<S, F>(
   stream: &mut S,
   paths: &PhencordPaths,
   own_writes: &OwnWriteTracker,
   quiet: Duration,
   max_delay: Duration,
   mut on_reload: F,
) where
   S: EventStream,
   F: FnMut(),
{
   let plugin_data_dir = paths.root.join("plugin-data");
   let config_tmp = paths.config_file.with_extension("json.tmp");
   let alt_roots = canonical_root_paths(paths);
   let mut pending: Option<PendingReload> = None;

   loop {
      let received = match pending {
         None => stream.recv(),
         Some(p) => {
            let wait = p
               .deadline(quiet, max_delay)
               .saturating_duration_since(stream.now());
            if wait.is_zero() {
               Err(RecvTimeoutError::Timeout)
            } else {
               stream.recv_timeout(wait)
            }
         },
      };

      match received {
         Ok(Ok(event)) => {
            let action = classify_event(
               &event,
               paths,
               &plugin_data_dir,
               &config_tmp,
               &alt_roots,
               own_writes,
            );
            if action == EventAction::Ignore {
               continue;
            }
            let now = stream.now();
            let next = match pending {
               Some(mut prev) => {
                  prev.last_event = now;
                  prev.config_only &= action == EventAction::ConfigOnly;
                  prev
               },
               None => {
                  PendingReload {
                     first_event: now,
                     last_event:  now,
                     config_only: action == EventAction::ConfigOnly,
                  }
               },
            };
            if now >= next.first_event + max_delay {
               pending = None;
               flush_pending(paths, own_writes, next.config_only, &mut on_reload);
            } else {
               pending = Some(next);
            }
         },
         Ok(Err(err)) => {
            log::warn!("watcher: filesystem watch error: {err}");
         },
         Err(RecvTimeoutError::Timeout) => {
            if let Some(p) = pending.take() {
               flush_pending(paths, own_writes, p.config_only, &mut on_reload);
            }
         },
         Err(RecvTimeoutError::Disconnected) => break,
      }
   }
}

pub(crate) fn run_watcher_loop<F>(
   rx: &Receiver<notify::Result<Event>>,
   paths: &PhencordPaths,
   own_writes: &OwnWriteTracker,
   quiet: Duration,
   max_delay: Duration,
   on_reload: F,
) where
   F: FnMut(),
{
   let mut stream = ChannelEventStream { rx };
   run_watcher_loop_with_stream(&mut stream, paths, own_writes, quiet, max_delay, on_reload);
}

pub(crate) fn spawn_file_watcher(paths: PhencordPaths) {
   let _ = std::thread::Builder::new()
      .name("phencord-watcher".to_owned())
      .spawn(move || {
         let (tx, rx) = std::sync::mpsc::channel();
         let Ok(mut watcher) = RecommendedWatcher::new(
            move |res| {
               let _ = tx.send(res);
            },
            notify::Config::default(),
         ) else {
            log::warn!("watcher: failed to create file watcher");
            return;
         };

         let _ = watcher.watch(&paths.root, RecursiveMode::Recursive);
         log::info!("watcher: watching {} for hot-reload", paths.root.display());

         run_watcher_loop(
            &rx,
            &paths,
            &OWN_CONFIG_WRITE,
            DEBOUNCE_QUIET,
            DEBOUNCE_MAX_DELAY,
            || {
               log::info!("watcher: config/asset change detected, hot-reloading");
               crate::apply_all_user_config(&paths);
               crate::ui_tap::request_theme_repaint();
               crate::native_input::schedule_ui_refresh();
            },
         );
      });
}

#[cfg(all(test, unix))]
mod tests {
   use std::os::unix::fs::symlink;

   use notify::{
      EventKind,
      event::ModifyKind,
   };

   use super::*;
   use crate::watcher_tests::{
      FakeEventStream,
      cfg_with_plugin,
      path_event,
   };

   struct SymlinkTempHome {
      base:  PathBuf,
      canon: PhencordPaths,
      paths: PhencordPaths,
   }

   impl SymlinkTempHome {
      fn new() -> Self {
         let base =
            std::env::temp_dir().join(format!("phencord-watcher-symlink-{}", std::process::id()));
         let _ = fs::remove_dir_all(&base);
         let real_root = base.join("real");
         let link_root = base.join("link");
         let real_paths = PhencordPaths::from_root(real_root.clone());
         real_paths.ensure_dirs().expect("create real dirs");
         fs::create_dir_all(real_root.join("plugin-data")).expect("create plugin-data");
         symlink(&real_root, &link_root).expect("create symlink root");
         let canon_root = fs::canonicalize(&link_root).expect("canonicalize link root");
         assert_ne!(canon_root, link_root);
         Self {
            base,
            canon: PhencordPaths::from_root(canon_root),
            paths: PhencordPaths::from_root(link_root),
         }
      }
   }

   impl Drop for SymlinkTempHome {
      fn drop(&mut self) {
         let _ = fs::remove_dir_all(&self.base);
      }
   }

   #[test]
   fn symlinked_home_ignores_canonical_excluded_paths_and_suppresses_own_save() {
      let tmp = SymlinkTempHome::new();
      let plugin_data = tmp.paths.root.join("plugin-data");
      let config_tmp = tmp.paths.config_file.with_extension("json.tmp");

      for ignored in [
         tmp.canon.root.join("plugin-data").join("state.json"),
         tmp.canon.logs_dir.join("phencord.log"),
         tmp.canon.cache_dir.join("sigscan.json"),
         tmp.canon.shadow_dir.join("copy.bin"),
         tmp.canon.config_file.with_extension("json.tmp"),
         tmp.canon.root.join("config.42.1.tmp"),
         tmp.canon.root.join("config.42.1.bak"),
         tmp.canon.plugins_dir.join(".plugins-builtin-new.1.2.abcd"),
         tmp.canon
            .plugins_dir
            .join(".plugins-builtin-new.1.2.abcd")
            .join("vcNarrator.wasm"),
         tmp.canon
            .plugins_dir
            .join(".plugins-builtin-old.1.3.ef01")
            .join("plugins-manifest.json"),
      ] {
         assert!(
            is_ignored_watcher_path(&ignored, &tmp.paths, &plugin_data, &config_tmp),
            "expected canonical {} to be ignored under symlinked root {}",
            ignored.display(),
            tmp.paths.root.display()
         );
      }

      for watched in [
         tmp.canon.config_file.clone(),
         tmp.canon.themes_dir.join("custom.theme.css"),
         tmp.canon.plugins_dir.join("builtin").join("demo.wasm"),
         tmp.canon.plugins_dir.join("user.wasm"),
      ] {
         assert!(
            !is_ignored_watcher_path(&watched, &tmp.paths, &plugin_data, &config_tmp),
            "expected canonical {} to remain watched",
            watched.display()
         );
      }

      let own = OwnWriteTracker::new();
      let own_cfg = cfg_with_plugin("clearURLs", true);
      own.record_config(&own_cfg);
      own_cfg.save(&tmp.paths.config_file).unwrap();

      let mut stream = FakeEventStream::new(1500);
      stream.push(
         10,
         path_event(
            EventKind::Modify(ModifyKind::Any),
            tmp.canon.root.join("plugin-data").join("state.json"),
         ),
      );
      stream.push(
         20,
         path_event(
            EventKind::Modify(ModifyKind::Any),
            tmp.canon.config_file.clone(),
         ),
      );
      stream.push(
         500,
         path_event(
            EventKind::Modify(ModifyKind::Any),
            tmp.canon.themes_dir.join("custom.theme.css"),
         ),
      );

      let mut reloads = 0usize;
      run_watcher_loop_with_stream(
         &mut stream,
         &tmp.paths,
         &own,
         DEBOUNCE_QUIET,
         DEBOUNCE_MAX_DELAY,
         || reloads += 1,
      );
      assert_eq!(reloads, 1);
   }
}
