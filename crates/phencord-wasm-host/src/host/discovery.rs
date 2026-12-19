//! Safe deterministic plugin discovery, non-blocking symlink-safe reads, and SHA-256 checks.

#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::Path;

use phencord_common::PhencordPaths;
use sha2::{Digest, Sha256};

use super::ScanReport;
use crate::manifest::{HostInitError, MAX_WASM_BYTES};

/// Computes the SHA-256 digest of `bytes`.
pub(super) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Lists `*.wasm` filenames in `dir` sorted lexicographically for deterministic discovery order.
///
/// Returns `Ok(None)` when `dir` does not exist.
pub(super) fn collect_sorted_wasm_names(
    dir: &Path,
    report: &mut ScanReport,
) -> Result<Option<Vec<String>>, HostInitError> {
    let entries = match fs::read_dir(dir) {
        Ok(iter) => iter,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(HostInitError::Io(e.to_string())),
    };

    let mut names = Vec::new();
    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(e) => {
                report
                    .rejected
                    .push((dir.to_path_buf(), HostInitError::Io(e.to_string())));
                continue;
            }
        };
        let raw_name = entry.file_name();
        let Some(name) = raw_name.to_str() else {
            continue;
        };
        if name.ends_with(".wasm") {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(Some(names))
}

/// Opens `path` without following symlinks or blocking on FIFOs and reads up to [`MAX_WASM_BYTES`].
pub(super) fn read_bounded_wasm(path: &Path) -> Result<Option<Vec<u8>>, HostInitError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }

    let file = opts.open(path).map_err(|e| HostInitError::Io(e.to_string()))?;
    let meta = file
        .metadata()
        .map_err(|e| HostInitError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_WASM_BYTES as u64 {
        return Err(HostInitError::WasmTooLarge);
    }

    let mut bytes = Vec::new();
    file.take((MAX_WASM_BYTES as u64) + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| HostInitError::Io(e.to_string()))?;
    if bytes.len() > MAX_WASM_BYTES {
        return Err(HostInitError::WasmTooLarge);
    }
    Ok(Some(bytes))
}

/// Lazily re-reads a disk-backed `.wasm` file while re-checking containment and SHA-256 digest.
pub(super) fn read_verified_wasm_from_disk(
    path: &Path,
    expected_sha256: &[u8; 32],
) -> Result<Vec<u8>, HostInitError> {
    let (Some(parent), Some(file_name)) = (path.parent(), path.file_name().and_then(|s| s.to_str()))
    else {
        return Err(HostInitError::Io("invalid plugin source path".to_owned()));
    };
    let paths = PhencordPaths::from_root(parent.to_path_buf());
    let Some(resolved) = paths.resolve_contained(file_name) else {
        return Err(HostInitError::Io(
            "path escapes plugin directory via symlink".to_owned(),
        ));
    };
    let Some(bytes) = read_bounded_wasm(&resolved)? else {
        return Err(HostInitError::Io("plugin path is not a regular file".to_owned()));
    };
    if &sha256_bytes(&bytes) != expected_sha256 {
        return Err(HostInitError::Io(
            "wasm file changed since discovery".to_owned(),
        ));
    }
    Ok(bytes)
}
