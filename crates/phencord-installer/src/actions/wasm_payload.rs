//! Sibling and embedded resolution for the bundled built-in WASM plugin
//! archive (`phencord-plugins-wasm.tar.gz` + `plugins-manifest.json`).

use std::{
   borrow::Cow,
   env,
   fs,
   io::Read as _,
   path::{
      Path,
      PathBuf,
   },
};

use anyhow::{
   Context,
   Result,
   bail,
};
use phencord_common::PhencordPaths;
use phencord_updater::{
   MAX_WASM_BUNDLE_BYTES,
   MAX_WASM_MANIFEST_BYTES,
   SyncStatus,
   WASM_BUNDLE_ASSET_NAME,
   WASM_MANIFEST_ASSET_NAME,
   sync_builtin_plugins_from_bundle,
};

#[cfg(phencord_embedded_wasm_plugins)]
mod embedded_wasm {
   pub const WASM_BUNDLE_BYTES: &[u8] = include_bytes!(env!("PHENCORD_EMBED_WASM_BUNDLE_ABS"));
   pub const WASM_MANIFEST_BYTES: &[u8] = include_bytes!(env!("PHENCORD_EMBED_WASM_MANIFEST_ABS"));
   pub const WASM_BUNDLE_SHA256: &str = env!("PHENCORD_EMBED_WASM_BUNDLE_SHA256");
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct BundledWasmSource<'a> {
   pub(super) bundle:          Cow<'a, [u8]>,
   pub(super) manifest:        Option<Cow<'a, [u8]>>,
   pub(super) expected_sha256: Option<&'a str>,
}

fn read_regular_file_capped(path: &Path, cap: usize, label: &str) -> Result<Vec<u8>> {
   let meta = fs::symlink_metadata(path).with_context(|| format!("failed to inspect {label}"))?;
   if meta.file_type().is_symlink() || !meta.is_file() {
      bail!(
         "{label} must be a regular non-symlink file: {}",
         path.display()
      );
   }
   if meta.len() > cap as u64 {
      bail!(
         "{label} exceeds {cap} byte safety limit ({} bytes)",
         meta.len()
      );
   }
   let file = fs::File::open(path).with_context(|| format!("failed to open {label}"))?;
   let mut out = Vec::with_capacity((meta.len() as usize).min(1024 * 1024));
   file
      .take((cap as u64).saturating_add(1))
      .read_to_end(&mut out)
      .with_context(|| format!("failed to read {label}"))?;
   if out.len() > cap {
      bail!("{label} exceeded {cap} byte safety limit");
   }
   Ok(out)
}

fn sibling_search_dirs(exe_path: &Path) -> Vec<PathBuf> {
   let Some(dir) = exe_path.parent() else {
      return Vec::new();
   };
   vec![
      dir.to_path_buf(),
      dir.join("deps"),
      dir.join("../Resources"),
   ]
}

fn embedded_fallback() -> Option<(&'static [u8], &'static [u8], &'static str)> {
   #[cfg(phencord_embedded_wasm_plugins)]
   {
      Some((
         embedded_wasm::WASM_BUNDLE_BYTES,
         embedded_wasm::WASM_MANIFEST_BYTES,
         embedded_wasm::WASM_BUNDLE_SHA256,
      ))
   }
   #[cfg(not(phencord_embedded_wasm_plugins))]
   {
      None
   }
}

pub(super) fn resolve_wasm_bundle_in_dirs<'a>(
   dirs: &[PathBuf],
   embedded: Option<(&'a [u8], &'a [u8], &'a str)>,
) -> Result<Option<BundledWasmSource<'a>>> {
   for dir in dirs {
      let bundle_path = dir.join(WASM_BUNDLE_ASSET_NAME);
      if let Ok(meta) = fs::symlink_metadata(&bundle_path) {
         if meta.file_type().is_symlink() || !meta.is_file() {
            bail!(
               "sibling {WASM_BUNDLE_ASSET_NAME} must be a regular non-symlink file: {}",
               bundle_path.display()
            );
         }
         let bundle =
            read_regular_file_capped(&bundle_path, MAX_WASM_BUNDLE_BYTES, WASM_BUNDLE_ASSET_NAME)?;
         let manifest_path = dir.join(WASM_MANIFEST_ASSET_NAME);
         let manifest = if fs::symlink_metadata(&manifest_path).is_ok() {
            Some(Cow::Owned(read_regular_file_capped(
               &manifest_path,
               MAX_WASM_MANIFEST_BYTES,
               WASM_MANIFEST_ASSET_NAME,
            )?))
         } else {
            None
         };
         return Ok(Some(BundledWasmSource {
            bundle: Cow::Owned(bundle),
            manifest,
            expected_sha256: None,
         }));
      }
   }

   Ok(embedded.map(|(bundle, manifest, sha)| {
      BundledWasmSource {
         bundle:          Cow::Borrowed(bundle),
         manifest:        Some(Cow::Borrowed(manifest)),
         expected_sha256: Some(sha),
      }
   }))
}

/// Syncs bundled built-in WASM plugins into `<root>/plugins/builtin/` when a
/// sibling or embedded `phencord-plugins-wasm.tar.gz` bundle is available.
pub(super) fn sync_bundled_wasm_plugins(
   paths: &PhencordPaths,
   force_repair: bool,
) -> Result<Option<SyncStatus>> {
   let dirs = env::current_exe()
      .ok()
      .map(|exe| sibling_search_dirs(&exe))
      .unwrap_or_default();
   let Some(source) = resolve_wasm_bundle_in_dirs(&dirs, embedded_fallback())? else {
      return Ok(None);
   };
   let status = sync_builtin_plugins_from_bundle(
      paths,
      source.bundle.as_ref(),
      source.expected_sha256,
      source.manifest.as_deref(),
      force_repair,
   )?;
   Ok(Some(status))
}
