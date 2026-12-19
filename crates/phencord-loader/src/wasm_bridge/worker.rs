//! Serialized background worker (`phencord-wasm-worker`) for coalescing WASM
//! rescans, config syncs, and circuit-breaker resets off Discord's UI thread.

#![forbid(unsafe_code)]

use std::sync::{
   Arc,
   Mutex,
   OnceLock,
   PoisonError,
   mpsc::{
      self,
      Receiver,
      Sender,
   },
};

use phencord_common::{
   PhencordConfig,
   PhencordPaths,
   health::{
      self,
      HookState,
   },
};

use super::{
   bridge_get,
   dir_has_wasm_file,
   rescan_disk_no_apply,
   reset_plugin_now,
   snapshot::{
      clear_ui_snapshot,
      ui_snapshot,
   },
   sync_config_inner,
};
use crate::plugins::api::HookCaps;

pub(super) enum WasmCmd {
   RescanDisk {
      paths: PhencordPaths,
      cfg:   Arc<PhencordConfig>,
   },
   SyncConfig {
      cfg: Arc<PhencordConfig>,
   },
   ResetPlugin {
      id:  String,
      cfg: Arc<PhencordConfig>,
   },
   #[cfg(test)]
   Barrier(Sender<()>),
}

#[derive(Default)]
pub(super) struct CoalescedBatch {
   pub(super) rescan:   Option<(PhencordPaths, Arc<PhencordConfig>)>,
   pub(super) sync:     Option<Arc<PhencordConfig>>,
   pub(super) resets:   Vec<(String, Arc<PhencordConfig>)>,
   #[cfg(test)]
   pub(super) barriers: Vec<Sender<()>>,
}

impl CoalescedBatch {
   pub(super) fn push(&mut self, cmd: WasmCmd) {
      match cmd {
         WasmCmd::RescanDisk { paths, cfg } => {
            // Rescan always runs sync_config afterward, so drop any queued
            // standalone SyncConfig.
            self.rescan = Some((paths, cfg));
            self.sync = None;
         },
         WasmCmd::SyncConfig { cfg } => {
            if let Some((_, ref mut rescan_cfg)) = self.rescan {
               *rescan_cfg = cfg;
            } else {
               self.sync = Some(cfg);
            }
         },
         WasmCmd::ResetPlugin { id, cfg } => {
            if let Some((_, existing_cfg)) = self.resets.iter_mut().find(|(eid, _)| eid == &id) {
               *existing_cfg = cfg;
            } else {
               self.resets.push((id, cfg));
            }
         },
         #[cfg(test)]
         WasmCmd::Barrier(tx) => {
            self.barriers.push(tx);
         },
      }
   }
}

/// Coalesces a dequeued command with any immediately ready follow-ups so rapid
/// switch toggles or filesystem bursts execute once against final state.
pub(super) fn coalesce_cmds(
   first: WasmCmd,
   extra: impl IntoIterator<Item = WasmCmd>,
) -> CoalescedBatch {
   let mut batch = CoalescedBatch::default();
   batch.push(first);
   for cmd in extra {
      batch.push(cmd);
   }
   batch
}

static WORKER_TX: OnceLock<Mutex<Option<Sender<WasmCmd>>>> = OnceLock::new();

fn ensure_bus_caps_for_config(cfg: &PhencordConfig) {
   let mut bus_caps = crate::plugins::active_caps();
   if cfg.fake_nitro.enabled && crate::fakenitro::was_hooked_at_boot() {
      bus_caps = bus_caps.union(
         HookCaps::OUTGOING_MESSAGE
            .union(HookCaps::EDIT_MESSAGE)
            .union(HookCaps::INCOMING_MESSAGE),
      );
   }
   crate::plugin_bus::ensure_caps(bus_caps);
}

fn execute_batch(batch: CoalescedBatch) {
   if let Some((paths, cfg)) = batch.rescan {
      let (shadowed_changed, dt_changed, ok) = rescan_disk_no_apply(&paths, &cfg);
      if ok {
         if shadowed_changed {
            crate::plugins::apply_native_config(&cfg);
         }
         let (_snap_changed, sync_dt_changed) = sync_config_inner(&cfg, false);
         ensure_bus_caps_for_config(&cfg);
         if dt_changed || sync_dt_changed {
            crate::ui_tap::request_theme_repaint();
         }
      }
      crate::native_input::schedule_ui_refresh();
   }

   for (id, cfg) in batch.resets {
      let (health_state, health_detail, dt_changed) = reset_plugin_now(&id, &cfg);
      health::set_subsystem("wasm_plugins", health_state, health_detail);
      ensure_bus_caps_for_config(&cfg);
      if dt_changed {
         crate::ui_tap::request_theme_repaint();
      }
      crate::native_input::schedule_ui_refresh();
   }

   if let Some(cfg) = batch.sync {
      let (snap_changed, dt_changed) = sync_config_inner(&cfg, false);
      ensure_bus_caps_for_config(&cfg);
      if dt_changed {
         crate::ui_tap::request_theme_repaint();
      }
      if snap_changed {
         crate::native_input::schedule_ui_refresh();
      }
   }

   #[cfg(test)]
   for tx in batch.barriers {
      let _ = tx.send(());
   }
}

fn worker_loop(rx: Receiver<WasmCmd>) {
   while let Ok(first) = rx.recv() {
      let mut extra = Vec::new();
      while let Ok(next) = rx.try_recv() {
         extra.push(next);
      }
      let batch = coalesce_cmds(first, extra);
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute_batch(batch)));
   }
}

fn enqueue(mut cmd: WasmCmd) {
   let slot = WORKER_TX.get_or_init(|| Mutex::new(None));
   let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(tx) = guard.as_ref() {
      match tx.send(cmd) {
         Ok(()) => return,
         Err(err) => cmd = err.0,
      }
   }
   let (tx, rx) = mpsc::channel();
   let _ = tx.send(cmd);
   match std::thread::Builder::new()
      .name("phencord-wasm-worker".to_owned())
      .spawn(move || worker_loop(rx))
   {
      Ok(_) => *guard = Some(tx),
      Err(err) => {
         log::warn!("wasm_plugins: failed to spawn phencord-wasm-worker: {err}");
         *guard = None;
      },
   }
}

/// Schedules an asynchronous `.wasm` directory rescan and config sync off
/// Discord's UI thread. Keeps zero worker threads when `plugins_dir` is empty
/// and the bridge was never initialized.
pub(crate) fn enqueue_rescan(paths: PhencordPaths, cfg: Arc<PhencordConfig>) {
   if WORKER_TX.get().is_none() && bridge_get().is_none() && !dir_has_wasm_file(&paths.plugins_dir)
   {
      clear_ui_snapshot();
      health::set_subsystem(
         "wasm_plugins",
         HookState::Skipped,
         "no .wasm plugins found (0 engine bytes)",
      );
      return;
   }
   enqueue(WasmCmd::RescanDisk { paths, cfg });
}

/// Schedules an asynchronous WASM config/settings synchronization off Discord's
/// UI thread. Avoids spawning the worker when no `.wasm` plugins are known.
pub(crate) fn enqueue_sync_config(cfg: Arc<PhencordConfig>) {
   if WORKER_TX.get().is_none() && bridge_get().is_none() && ui_snapshot().plugins.is_empty() {
      return;
   }
   enqueue(WasmCmd::SyncConfig { cfg });
}

/// Schedules a circuit-breaker reset (and re-enable if enabled in `cfg`) for
/// `id` on `phencord-wasm-worker`.
pub(crate) fn request_reset(id: String, cfg: Arc<PhencordConfig>) {
   if bridge_get().is_none() {
      return;
   }
   enqueue(WasmCmd::ResetPlugin { id, cfg });
}

#[cfg(test)]
pub(crate) fn drain_worker_for_tests() {
   let Some(slot) = WORKER_TX.get() else {
      return;
   };
   let tx = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
   let Some(tx) = tx else {
      return;
   };
   let (done_tx, done_rx) = mpsc::channel();
   if tx.send(WasmCmd::Barrier(done_tx)).is_ok() {
      let _ = done_rx.recv_timeout(std::time::Duration::from_secs(5));
   }
}
