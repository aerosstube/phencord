use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use tar::EntryType;

pub(super) struct LimitedReader<R> {
    pub(super) inner: R,
    pub(super) read_so_far: u64,
    pub(super) limit: u64,
}

impl<R: Read> Read for LimitedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.read_so_far = self.read_so_far.saturating_add(n as u64);
            if self.read_so_far > self.limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("decompressed archive exceeds {} byte limit", self.limit),
                ));
            }
        }
        Ok(n)
    }
}

pub(super) struct TempPathGuard {
    path: PathBuf,
    is_dir: bool,
    active: bool,
}

impl TempPathGuard {
    pub(super) fn file(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: false,
            active: true,
        }
    }

    pub(super) fn dir(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: true,
            active: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if self.is_dir {
            let _ = fs::remove_dir_all(&self.path);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) enum ClassifiedTarEntry {
    SkipMetadata,
    ExtractRel(PathBuf),
}

pub(super) fn classify_tar_path(
    path: &Path,
    entry_type: EntryType,
) -> Result<ClassifiedTarEntry> {
    let mut normals: Vec<&std::ffi::OsStr> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(p) => normals.push(p),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("unsafe tar entry path rejected: {}", path.display());
            }
        }
    }

    if normals.is_empty() {
        if entry_type == EntryType::Directory {
            return Ok(ClassifiedTarEntry::SkipMetadata);
        }
        bail!("unsafe empty tar entry path for non-directory");
    }

    if normals.len() == 1 && normals[0] == "delta_manifest.json" {
        if entry_type == EntryType::Regular {
            return Ok(ClassifiedTarEntry::SkipMetadata);
        }
        bail!("delta_manifest.json must be a regular file");
    }

    if normals[0] != "files" {
        bail!("unexpected tar entry outside files/: {}", path.display());
    }

    if normals.len() == 1 {
        if entry_type == EntryType::Directory {
            return Ok(ClassifiedTarEntry::SkipMetadata);
        }
        bail!("files root tar entry must be a directory");
    }

    let mut rel = PathBuf::new();
    for part in &normals[1..] {
        rel.push(part);
    }
    Ok(ClassifiedTarEntry::ExtractRel(rel))
}

/// Validates that a symlink at `rel` (inside staging) pointing to `target` stays strictly
/// inside staging lexically (rejects absolute targets, prefixes, and `..` escapes).
pub(super) fn validate_symlink_target_lexical(rel: &Path, target: &Path) -> Result<()> {
    if target.as_os_str().is_empty() || target.is_absolute() {
        bail!(
            "rejected absolute or empty symlink target '{}' for '{}'",
            target.display(),
            rel.display()
        );
    }
    let mut stack: Vec<OsString> = Vec::new();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            if let Component::Normal(p) = comp {
                stack.push(p.to_os_string());
            }
        }
    }
    for comp in target.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(p) => stack.push(p.to_os_string()),
            Component::ParentDir => {
                if stack.pop().is_none() {
                    bail!(
                        "symlink target '{}' for '{}' escapes staging directory",
                        target.display(),
                        rel.display()
                    );
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "rejected non-relative symlink target '{}' for '{}'",
                    target.display(),
                    rel.display()
                );
            }
        }
    }
    if stack.is_empty() {
        bail!(
            "symlink target '{}' for '{}' points to staging root",
            target.display(),
            rel.display()
        );
    }
    Ok(())
}

/// Prepares parent directories under `canon_staging`, rejecting any symlink directory traversal
/// and verifying canonical containment at each step.
pub(super) fn prepare_contained_out_path(canon_staging: &Path, rel: &Path) -> Result<PathBuf> {
    let mut cur = canon_staging.to_path_buf();
    let components: Vec<&std::ffi::OsStr> = rel
        .components()
        .map(|c| match c {
            Component::Normal(p) => Ok(p),
            _ => bail!("non-normal component in sanitized path {}", rel.display()),
        })
        .collect::<Result<_>>()?;
    if components.is_empty() {
        bail!("empty target path");
    }

    for &dir_part in &components[..components.len() - 1] {
        cur.push(dir_part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    bail!(
                        "refusing to traverse symlink directory component {}",
                        cur.display()
                    );
                }
                if !meta.is_dir() {
                    bail!(
                        "expected directory component at {}, found non-directory",
                        cur.display()
                    );
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)?;
            }
            Err(e) => return Err(e.into()),
        }
        let canon = fs::canonicalize(&cur)?;
        if !canon.starts_with(canon_staging) {
            bail!("directory component escaped staging: {}", cur.display());
        }
        cur = canon;
    }

    cur.push(components[components.len() - 1]);
    if let Ok(meta) = fs::symlink_metadata(&cur) {
        if meta.file_type().is_symlink() {
            bail!(
                "refusing to overwrite or follow existing symlink at {}",
                cur.display()
            );
        }
    }
    Ok(cur)
}

pub(super) fn verify_symlinks_canonical(canon_staging: &Path, symlinks: &[PathBuf]) -> Result<()> {
    for sym in symlinks {
        match fs::canonicalize(sym) {
            Ok(resolved) => {
                if !resolved.starts_with(canon_staging) || resolved == canon_staging {
                    bail!(
                        "extracted symlink {} resolves outside staging ({})",
                        sym.display(),
                        resolved.display()
                    );
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Dangling relative symlink: verify its parent stays inside staging (lexical target
                // was already verified against staging).
                if let Some(parent) = sym.parent() {
                    let canon_parent = fs::canonicalize(parent)?;
                    if !canon_parent.starts_with(canon_staging) {
                        bail!("symlink parent escaped staging: {}", sym.display());
                    }
                }
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("failed to verify extracted symlink {}", sym.display())
                });
            }
        }
    }
    Ok(())
}
