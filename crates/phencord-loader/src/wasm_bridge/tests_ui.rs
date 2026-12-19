//! Unit tests for `wasm_bridge` UI snapshots, worker coalescing, forbidden
//! shadow rejections, and circuit-breaker reset handling.

#![forbid(unsafe_code)]

use std::{
   fs,
   path::PathBuf,
   sync::{
      Arc,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
};

use phencord_common::{
   PhencordConfig,
   PhencordPaths,
};
use phencord_sdk::types::{
   ABI_VERSION,
   Grant,
   PluginManifest,
};
use phencord_wasm_host::{
   MANIFEST_SECTION_NAME,
   PluginHealth,
};

use super::{
   drain_worker_for_tests,
   enqueue_rescan,
   enqueue_sync_config,
   has_engine_for_tests,
   pre_scan_for_boot,
   reset_for_tests,
   reset_plugin_now,
   ui_snapshot,
   worker::{
      WasmCmd,
      coalesce_cmds,
   },
};

static UI_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempHome(PathBuf);

impl TempHome {
   fn new(label: &str) -> Self {
      let seq = UI_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
      let dir = std::env::temp_dir().join(format!(
         "phencord-wasm-ui-{label}-{}-{seq}",
         std::process::id()
      ));
      let _ = fs::remove_dir_all(&dir);
      fs::create_dir_all(dir.join("plugins")).expect("create temp plugins dir");
      Self(dir)
   }

   fn paths(&self) -> PhencordPaths {
      PhencordPaths::from_root(self.0.clone())
   }
}

impl Drop for TempHome {
   fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
   }
}

fn push_uleb128(out: &mut Vec<u8>, mut value: usize) {
   loop {
      let mut byte = (value & 0x7F) as u8;
      value >>= 7;
      if value != 0 {
         byte |= 0x80;
      }
      out.push(byte);
      if value == 0 {
         break;
      }
   }
}

fn encode_manifest_wasm(manifest: &PluginManifest) -> Vec<u8> {
   let json = serde_json::to_vec(manifest).expect("serialize manifest");
   let name = MANIFEST_SECTION_NAME.as_bytes();
   let mut payload = Vec::new();
   push_uleb128(&mut payload, name.len());
   payload.extend_from_slice(name);
   payload.extend_from_slice(&json);
   let mut wasm = vec![0x00, b'a', b's', b'm', 0x0D, 0x00, 0x01, 0x00, 0x00];
   push_uleb128(&mut wasm, payload.len());
   wasm.extend_from_slice(&payload);
   wasm
}

fn manifest(id: &str) -> PluginManifest {
   PluginManifest {
      abi_version:      ABI_VERSION,
      id:               id.to_owned(),
      name:             id.to_owned(),
      version:          "0.1.0".to_owned(),
      description:      "UI test plugin".to_owned(),
      authors:          vec!["tester".to_owned()],
      tags:             vec!["Voice".to_owned()],
      default_enabled:  false,
      requires_restart: false,
      dependencies:     Vec::new(),
      needs:            vec![Grant::VoiceCallIdle],
      settings:         Vec::new(),
   }
}

struct Guard {
   _lock: std::sync::MutexGuard<'static, ()>,
}

impl Guard {
   fn acquire() -> Self {
      let lock = crate::plugins::api::THEME_TEST_LOCK
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner);
      crate::plugins::reset_for_tests();
      reset_for_tests();
      Self { _lock: lock }
   }
}

impl Drop for Guard {
   fn drop(&mut self) {
      crate::plugins::reset_for_tests();
      reset_for_tests();
   }
}

#[test]
fn worker_coalesces_sync_rescan_and_reset_commands() {
   let paths = PhencordPaths::from_root(PathBuf::from("/tmp/phencord-coalesce"));
   let mut cfg1 = PhencordConfig::default();
   cfg1.plugins.insert("a".to_owned(), false);
   let mut cfg2 = PhencordConfig::default();
   cfg2.plugins.insert("a".to_owned(), true);
   let mut cfg3 = PhencordConfig::default();
   cfg3.plugins.insert("b".to_owned(), true);

   let batch = coalesce_cmds(
      WasmCmd::SyncConfig {
         cfg: Arc::new(cfg1),
      },
      vec![
         WasmCmd::SyncConfig {
            cfg: Arc::new(cfg2.clone()),
         },
         WasmCmd::ResetPlugin {
            id:  "broken".to_owned(),
            cfg: Arc::new(cfg2),
         },
         WasmCmd::ResetPlugin {
            id:  "broken".to_owned(),
            cfg: Arc::new(cfg3.clone()),
         },
         WasmCmd::RescanDisk {
            paths: paths.clone(),
            cfg:   Arc::new(cfg3.clone()),
         },
      ],
   );

   assert!(batch.sync.is_none(), "rescan supersedes standalone sync");
   let (_, rescan_cfg) = batch.rescan.expect("rescan preserved");
   assert_eq!(rescan_cfg.plugins.get("b"), Some(&true));
   assert_eq!(batch.resets.len(), 1);
   assert_eq!(batch.resets[0].0, "broken");
   assert_eq!(batch.resets[0].1.plugins.get("b"), Some(&true));
}

#[test]
fn snapshot_reports_forbidden_shadows_and_corrupt_files_without_engine() {
   let _g = Guard::acquire();
   let home = TempHome::new("reject");
   let paths = home.paths();

   fs::write(paths.plugins_dir.join("broken.wasm"), b"not wasm bytes").unwrap();
   fs::write(
      paths.plugins_dir.join("fakeNitro.wasm"),
      encode_manifest_wasm(&manifest("fakeNitro")),
   )
   .unwrap();
   fs::write(
      paths.plugins_dir.join("disableCallIdle.wasm"),
      encode_manifest_wasm(&manifest("disableCallIdle")),
   )
   .unwrap();

   pre_scan_for_boot(&paths);
   let snap = ui_snapshot();
   assert!(!has_engine_for_tests());
   assert!(!snap.engine_active);
   assert_eq!(snap.plugins.len(), 1);
   assert_eq!(snap.plugins[0].manifest.id, "disableCallIdle");
   assert_eq!(snap.shadowed.len(), 1);
   assert!(snap.shadowed.contains("disableCallIdle"));
   assert_eq!(snap.rejected.len(), 2);
   assert!(snap.rejected.iter().any(|r| r.file_name == "broken.wasm"));
   assert!(
      snap
         .rejected
         .iter()
         .any(|r| r.file_name == "fakeNitro.wasm" && r.reason.contains("Cannot override"))
   );
}

#[test]
fn reset_clears_tripped_breaker_and_worker_updates_snapshot() {
   let _g = Guard::acquire();
   let home = TempHome::new("reset");
   let paths = home.paths();

   // Manifest-only bytes fail Wasmtime compilation immediately on enable and
   // trip the breaker.
   fs::write(
      paths.plugins_dir.join("disableCallIdle.wasm"),
      encode_manifest_wasm(&manifest("disableCallIdle")),
   )
   .unwrap();
   let mut cfg = PhencordConfig::default();
   enqueue_rescan(paths.clone(), Arc::new(cfg.clone()));
   drain_worker_for_tests();
   assert_eq!(ui_snapshot().plugins.len(), 1);
   assert!(!has_engine_for_tests());

   // Enable triggers compilation failure -> breaker transitions to Tripped in
   // UI_SNAPSHOT.
   cfg.plugins.insert("disableCallIdle".to_owned(), true);
   enqueue_sync_config(Arc::new(cfg.clone()));
   drain_worker_for_tests();
   let tripped_snap = ui_snapshot();
   assert!(
      matches!(tripped_snap.plugins[0].health, PluginHealth::Tripped { .. }),
      "expected Tripped health after compile failure, got {:?}",
      tripped_snap.plugins[0].health
   );

   // Disabling in config and calling reset_plugin_now clears Tripped back to
   // Disabled.
   cfg.plugins.insert("disableCallIdle".to_owned(), false);
   let _ = reset_plugin_now("disableCallIdle", &cfg);
   let reset_snap = ui_snapshot();
   assert_eq!(reset_snap.plugins[0].health, PluginHealth::Disabled);
}
