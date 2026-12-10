use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use brotli::Decompressor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::EntryType;

const MAX_MANIFEST_JSON_BYTES: u64 = 1024 * 1024;
const MAX_COMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 100_000;
const MAX_REDIRECT_HOPS: usize = 5;

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhoenixManifest {
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct ManifestResponse {
    full: FullPackage,
}

#[derive(Deserialize)]
struct FullPackage {
    host_version: Vec<u64>,
    package_sha256: String,
    package_size: u64,
    url: String,
}

pub fn current_discord_platform() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "osx"
    }
    #[cfg(target_os = "windows")]
    {
        "win"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "linux"
    }
}

pub fn current_discord_arch() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "arm64"
    }
    #[cfg(target_arch = "x86_64")]
    {
        "x64"
    }
}

pub fn validate_platform_arch(platform: &str, arch: &str) -> Result<()> {
    if !matches!(platform, "osx" | "win" | "linux") {
        bail!("unsupported Discord Phoenix platform: {platform:?}");
    }
    if !matches!(arch, "arm64" | "x64") {
        bail!("unsupported Discord Phoenix arch: {arch:?}");
    }
    Ok(())
}

/// Validates that `url` is an `https://` URL on an expected Discord CDN host.
pub fn validate_discord_cdn_url(url: &str) -> Result<()> {
    if url.is_empty() || url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        bail!("invalid Discord download URL: contains whitespace or control characters");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        bail!("Discord download URL must use https://: {url}");
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    let tail = &rest[host_end..];
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        bail!("invalid Discord download URL authority: {url}");
    }
    if !tail.starts_with('/') {
        bail!("Discord download URL must include a path: {url}");
    }
    let host = authority.to_ascii_lowercase();
    if host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    {
        bail!("malformed host in Discord download URL: {url}");
    }
    let valid_host = matches!(
        host.as_str(),
        "dl-development.discordapp.net" | "dl.discordapp.net" | "updates.discord.com"
    ) || host.ends_with(".discordapp.net")
        || host.ends_with(".discord.com");
    if !valid_host {
        bail!("unexpected Discord CDN host '{host}' in URL: {url}");
    }
    Ok(())
}

fn validate_sha256_hex(hex: &str) -> Result<String> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("malformed SHA-256 hex digest in manifest");
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn unique_tag() -> String {
    let seq = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{seq}", std::process::id())
}

fn fetch_with_verified_redirects(agent: &ureq::Agent, initial_url: &str) -> Result<ureq::Response> {
    let mut current_url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECT_HOPS {
        validate_discord_cdn_url(&current_url)?;
        let resp = agent
            .get(&current_url)
            .call()
            .with_context(|| format!("failed to request {current_url}"))?;
        let status = resp.status();
        if (200..300).contains(&status) {
            return Ok(resp);
        }
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp
                .header("Location")
                .context("redirect response missing Location header")?;
            validate_discord_cdn_url(location)?;
            current_url = location.to_owned();
            continue;
        }
        bail!("unexpected HTTP status {status} from {current_url}");
    }
    bail!("too many redirects while downloading from Discord CDN");
}

/// Queries Discord's official Phoenix development manifest endpoint and validates the URL.
pub fn fetch_phoenix_manifest(platform: &str, arch: &str) -> Result<PhoenixManifest> {
    validate_platform_arch(platform, arch)?;

    let url = format!(
        "https://updates.discord.com/distributions/phoenix/manifests/latest?platform={platform}&arch={arch}&channel=development"
    );
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(15))
        .redirects(0)
        .user_agent(concat!("Phencord/", env!("CARGO_PKG_VERSION")))
        .build();

    let resp = fetch_with_verified_redirects(&agent, &url)
        .context("failed to fetch Discord Phoenix manifest")?;

    let limited = resp.into_reader().take(MAX_MANIFEST_JSON_BYTES);
    let resp: ManifestResponse =
        serde_json::from_reader(limited).context("invalid JSON in Discord Phoenix manifest")?;

    let full = resp.full;
    if full.host_version.is_empty()
        || full.package_size == 0
        || full.package_size > MAX_COMPRESSED_BYTES
    {
        bail!("malformed full package metadata in Discord Phoenix manifest");
    }
    let sha256 = validate_sha256_hex(&full.package_sha256)?;
    validate_discord_cdn_url(&full.url)?;
    if !full.url.ends_with("/full.distro") {
        bail!("unexpected Discord download URL path: {}", full.url);
    }

    let version = full
        .host_version
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(".");

    Ok(PhoenixManifest {
        version,
        platform: platform.to_owned(),
        arch: arch.to_owned(),
        url: full.url,
        sha256,
        size: full.package_size,
    })
}

struct LimitedReader<R> {
    inner: R,
    read_so_far: u64,
    limit: u64,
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

struct TempPathGuard {
    path: PathBuf,
    is_dir: bool,
    active: bool,
}

impl TempPathGuard {
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: false,
            active: true,
        }
    }

    fn dir(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: true,
            active: true,
        }
    }

    fn disarm(&mut self) {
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

enum ClassifiedTarEntry {
    SkipMetadata,
    ExtractRel(PathBuf),
}

fn classify_tar_path(path: &Path, entry_type: EntryType) -> Result<ClassifiedTarEntry> {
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
fn validate_symlink_target_lexical(rel: &Path, target: &Path) -> Result<()> {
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
fn prepare_contained_out_path(canon_staging: &Path, rel: &Path) -> Result<PathBuf> {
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

fn verify_symlinks_canonical(canon_staging: &Path, symlinks: &[PathBuf]) -> Result<()> {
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

/// Streams a compressed archive from `reader` into `archive_tmp`, enforcing `max_compressed_bytes`
/// and exact `expected_size` (when > 0), and verifying `SHA-256 == expected_sha256` strictly
/// BEFORE any decompression occurs.
fn download_and_verify_archive_to_file<R: Read>(
    mut reader: R,
    archive_tmp: &Path,
    expected_sha256: &str,
    expected_size: u64,
    max_compressed_bytes: u64,
) -> Result<()> {
    let expected_sha = validate_sha256_hex(expected_sha256)?;
    if expected_size > max_compressed_bytes {
        bail!(
            "manifest package_size {} exceeds maximum allowed {} bytes",
            expected_size,
            max_compressed_bytes
        );
    }
    let hard_cap = if expected_size > 0 {
        expected_size
    } else {
        max_compressed_bytes
    };

    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(archive_tmp)
        .with_context(|| format!("failed to create temp archive {}", archive_tmp.display()))?;

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .context("failed while reading compressed Phoenix archive")?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > hard_cap {
            bail!("compressed Phoenix archive exceeds size limit ({hard_cap} bytes)");
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .with_context(|| format!("failed writing temp archive {}", archive_tmp.display()))?;
    }
    out.flush()?;
    drop(out);

    if expected_size > 0 && total != expected_size {
        bail!("compressed archive size mismatch: expected {expected_size} bytes, got {total}");
    }

    let digest = hasher.finalize();
    let mut actual_hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(actual_hex, "{b:02x}");
    }
    if actual_hex != expected_sha {
        bail!(
            "Discord Phoenix SHA-256 verification failed: expected {expected_sha}, got {actual_hex}"
        );
    }
    Ok(())
}

/// Decompresses a SHA-256-verified brotli tar archive into `staging`, enforcing strict entry-type
/// allowlist, canonical path containment, symlink safety, decompressed byte cap, and entry cap.
fn extract_verified_brotli_tar(
    archive_path: &Path,
    staging: &Path,
    max_decompressed_bytes: u64,
    max_entries: usize,
) -> Result<()> {
    let canon_staging = fs::canonicalize(staging)?;
    let file = File::open(archive_path)
        .with_context(|| format!("failed to open verified archive {}", archive_path.display()))?;
    let decompressed = Decompressor::new(file, 64 * 1024);
    let limited = LimitedReader {
        inner: decompressed,
        read_so_far: 0,
        limit: max_decompressed_bytes,
    };
    let mut archive = tar::Archive::new(limited);

    let mut entry_count: usize = 0;
    let mut extracted_bytes: u64 = 0;
    let mut created_symlinks: Vec<PathBuf> = Vec::new();

    for entry in archive.entries().context("failed to read Phoenix tar stream")? {
        entry_count += 1;
        if entry_count > max_entries {
            bail!("Phoenix archive exceeds maximum entry count ({max_entries})");
        }

        let mut entry = entry?;
        let entry_type = entry.header().entry_type();
        let raw_path = entry.path()?.into_owned();

        let rel = match classify_tar_path(&raw_path, entry_type)? {
            ClassifiedTarEntry::SkipMetadata => continue,
            ClassifiedTarEntry::ExtractRel(r) => r,
        };

        match entry_type {
            EntryType::Directory => {
                let out_path = prepare_contained_out_path(&canon_staging, &rel)?;
                match fs::symlink_metadata(&out_path) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            bail!("cannot extract directory over non-directory {}", out_path.display());
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        fs::create_dir(&out_path)?;
                    }
                    Err(e) => return Err(e.into()),
                }
                let canon_dir = fs::canonicalize(&out_path)?;
                if !canon_dir.starts_with(&canon_staging) {
                    bail!("extracted directory escaped staging: {}", out_path.display());
                }
            }
            EntryType::Regular => {
                let declared_size = entry.size();
                if extracted_bytes.saturating_add(declared_size) > max_decompressed_bytes {
                    bail!("extracted archive exceeds {} byte limit", max_decompressed_bytes);
                }
                let out_path = prepare_contained_out_path(&canon_staging, &rel)?;
                if let Ok(meta) = fs::symlink_metadata(&out_path) {
                    if meta.is_file() && !meta.file_type().is_symlink() {
                        fs::remove_file(&out_path)?;
                    } else {
                        bail!("cannot overwrite non-regular file at {}", out_path.display());
                    }
                }

                let mut out_file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&out_path)
                    .with_context(|| format!("failed to create {}", out_path.display()))?;
                let copied = io::copy(&mut entry, &mut out_file)?;
                extracted_bytes = extracted_bytes.saturating_add(copied);
                if extracted_bytes > max_decompressed_bytes {
                    bail!("extracted archive exceeds {} byte limit", max_decompressed_bytes);
                }
                drop(out_file);

                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let raw_mode = entry.header().mode().unwrap_or(0o644);
                    // Strip setuid/setgid/sticky and world-writable bits; keep owner rw and exec bits.
                    let safe_mode = (raw_mode & 0o755) | 0o600;
                    fs::set_permissions(&out_path, fs::Permissions::from_mode(safe_mode))?;
                }

                let canon_out = fs::canonicalize(&out_path)?;
                if !canon_out.starts_with(&canon_staging) {
                    bail!("extracted file escaped staging: {}", out_path.display());
                }
            }
            EntryType::Symlink => {
                let target = entry
                    .link_name()?
                    .context("symlink tar entry missing target")?
                    .into_owned();
                validate_symlink_target_lexical(&rel, &target)?;
                let out_path = prepare_contained_out_path(&canon_staging, &rel)?;

                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&target, &out_path).with_context(|| {
                        format!(
                            "failed to create symlink {} -> {}",
                            out_path.display(),
                            target.display()
                        )
                    })?;
                }
                #[cfg(windows)]
                {
                    let win_target = PathBuf::from(target.to_string_lossy().replace('/', "\\"));
                    let resolved_hint = out_path
                        .parent()
                        .map(|p| p.join(&win_target))
                        .unwrap_or_else(|| win_target.clone());
                    if resolved_hint.is_dir() {
                        std::os::windows::fs::symlink_dir(&win_target, &out_path)?;
                    } else {
                        std::os::windows::fs::symlink_file(&win_target, &out_path)?;
                    }
                }
                created_symlinks.push(out_path);
            }
            other => {
                bail!(
                    "disallowed tar entry type {:?} at {}",
                    other,
                    raw_path.display()
                );
            }
        }
    }

    verify_symlinks_canonical(&canon_staging, &created_symlinks)?;
    Ok(())
}

fn swap_staged_into_dest(staging: &Path, dest_dir: &Path, backup: &Path) -> Result<()> {
    let had_existing = dest_dir.exists();
    if had_existing {
        fs::rename(dest_dir, backup).with_context(|| {
            format!(
                "failed to move existing {} to backup {}",
                dest_dir.display(),
                backup.display()
            )
        })?;
    }

    if let Err(err) = fs::rename(staging, dest_dir) {
        if had_existing {
            let _ = fs::rename(backup, dest_dir);
        }
        return Err(err).with_context(|| {
            format!(
                "failed to replace {} with staged build {}",
                dest_dir.display(),
                staging.display()
            )
        });
    }

    if had_existing {
        let _ = fs::remove_dir_all(backup);
    }
    Ok(())
}

fn verify_extract_and_swap_from_reader<R: Read>(
    reader: R,
    expected_sha256: &str,
    expected_size: u64,
    dest_dir: &Path,
    max_compressed_bytes: u64,
    max_decompressed_bytes: u64,
    max_entries: usize,
) -> Result<PathBuf> {
    let parent = dest_dir
        .parent()
        .context("dest_dir must have a parent directory")?;
    fs::create_dir_all(parent)?;

    let tag = unique_tag();
    let archive_tmp = parent.join(format!(".phencord-phoenix-download-{tag}.tmp"));
    let staging = parent.join(format!(".phencord-phoenix-staging-{tag}"));
    let backup = parent.join(format!(".phencord-phoenix-old-{tag}"));

    let _archive_guard = TempPathGuard::file(archive_tmp.clone());

    // Step 1: Download compressed bytes to temp file, enforce size cap, verify SHA-256 BEFORE decompressing.
    download_and_verify_archive_to_file(
        reader,
        &archive_tmp,
        expected_sha256,
        expected_size,
        max_compressed_bytes,
    )?;

    // Step 2: Create unique fresh staging directory and extract verified archive safely.
    fs::create_dir(&staging)
        .with_context(|| format!("failed to create staging dir {}", staging.display()))?;
    let mut staging_guard = TempPathGuard::dir(staging.clone());

    extract_verified_brotli_tar(&archive_tmp, &staging, max_decompressed_bytes, max_entries)?;

    // Step 3: Safe backup swap with rollback on failure.
    swap_staged_into_dest(&staging, dest_dir, &backup)?;
    staging_guard.disarm();

    Ok(dest_dir.to_path_buf())
}

/// Downloads Discord's official brotli-compressed `full.distro`, verifies exact `SHA-256`
/// strictly before decompressing, and extracts into `dest_dir` safely via backup swap.
pub fn download_and_extract_phoenix(
    manifest: &PhoenixManifest,
    dest_dir: &Path,
) -> Result<PathBuf> {
    validate_platform_arch(&manifest.platform, &manifest.arch)?;
    validate_discord_cdn_url(&manifest.url)?;
    let expected_sha = validate_sha256_hex(&manifest.sha256)?;
    if manifest.size > MAX_COMPRESSED_BYTES {
        bail!(
            "manifest package_size {} exceeds maximum allowed {} bytes",
            manifest.size,
            MAX_COMPRESSED_BYTES
        );
    }

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .redirects(0)
        .user_agent(concat!("Phencord/", env!("CARGO_PKG_VERSION")))
        .build();

    let resp = fetch_with_verified_redirects(&agent, &manifest.url)
        .with_context(|| format!("failed to download {}", manifest.url))?;

    verify_extract_and_swap_from_reader(
        resp.into_reader(),
        &expected_sha,
        manifest.size,
        dest_dir,
        MAX_COMPRESSED_BYTES,
        MAX_DECOMPRESSED_BYTES,
        MAX_ARCHIVE_ENTRIES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotli::CompressorWriter;

    fn sha256_hex(data: &[u8]) -> String {
        let digest = Sha256::digest(data);
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    fn compress_brotli(tar_bytes: &[u8]) -> Vec<u8> {
        let mut comp = CompressorWriter::new(Vec::new(), 4096, 1, 20);
        comp.write_all(tar_bytes).unwrap();
        comp.into_inner()
    }

    /// Builds a raw POSIX ustar tar entry directly (allowing malicious paths like `../escape`
    /// that `tar::Builder` itself would block).
    fn raw_tar_entry(name: &str, typeflag: u8, linkname: &str, data: &[u8], mode: u32) -> Vec<u8> {
        let mut hdr = [0u8; 512];
        let nb = name.as_bytes();
        hdr[..nb.len()].copy_from_slice(nb);
        let mode_s = format!("{mode:07o}\0");
        hdr[100..108].copy_from_slice(mode_s.as_bytes());
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_s = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_s.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].fill(b' ');
        hdr[156] = typeflag;
        let lb = linkname.as_bytes();
        hdr[157..157 + lb.len()].copy_from_slice(lb);
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");

        let chksum: u32 = hdr.iter().map(|&b| b as u32).sum();
        let chk_s = format!("{chksum:06o}\0 ");
        hdr[148..156].copy_from_slice(chk_s.as_bytes());

        let mut out = Vec::with_capacity(512 + data.len() + 512);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            out.extend(std::iter::repeat_n(0u8, 512 - rem));
        }
        out
    }

    fn finish_tar(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for e in entries {
            out.extend_from_slice(e);
        }
        out.extend(std::iter::repeat_n(0u8, 1024));
        out
    }

    fn test_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "phencord-phoenix-test-{label}-{}",
            unique_tag()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validates_discord_cdn_urls_and_platform_arch() {
        assert!(validate_platform_arch("osx", "arm64").is_ok());
        assert!(validate_platform_arch("win", "x64").is_ok());
        assert!(validate_platform_arch("linux", "x64").is_ok());
        assert!(validate_platform_arch("osx&foo=1", "arm64").is_err());
        assert!(validate_platform_arch("osx", "../x64").is_err());

        for ok in [
            "https://development.dl2.discordapp.net/distro/phoenix/development/osx/arm64/1.0/full.distro",
            "https://dl-development.discordapp.net/distro/full.distro",
            "https://dl.discordapp.net/apps/osx/full.distro",
            "https://updates.discord.com/distributions/phoenix/manifests/latest",
        ] {
            assert!(validate_discord_cdn_url(ok).is_ok(), "should allow {ok}");
        }

        for bad in [
            "http://dl.discordapp.net/full.distro",
            "https://evil.com/full.distro",
            "https://discordapp.net.evil.com/full.distro",
            "https://updates.discord.com@evil.com/full.distro",
            "https://dl.discordapp.net:8443/full.distro",
            "https://.discordapp.net/full.distro",
            "https://dl.discordapp.net",
            "https://dl.discordapp.net/a b",
        ] {
            assert!(validate_discord_cdn_url(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn rejects_sha256_mismatch_strictly_before_decompression() {
        let root = test_root("sha-mismatch");
        let dest = root.join("phoenix");
        // Not even valid brotli bytes! If decompression ran before hash verification,
        // it would fail with a brotli/tar error instead of SHA-256 verification failure.
        let garbage = b"not-valid-brotli-or-tar-at-all";
        let wrong_sha = "0".repeat(64);

        let err = verify_extract_and_swap_from_reader(
            &garbage[..],
            &wrong_sha,
            garbage.len() as u64,
            &dest,
            MAX_COMPRESSED_BYTES,
            MAX_DECOMPRESSED_BYTES,
            MAX_ARCHIVE_ENTRIES,
        )
        .unwrap_err();

        assert!(
            err.to_string().contains("SHA-256 verification failed"),
            "unexpected error: {err}"
        );
        assert!(!dest.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_tar_slip_paths_and_disallowed_entry_types() {
        let cases: &[(&str, Vec<Vec<u8>>)] = &[
            (
                "parent-escape",
                vec![raw_tar_entry("files/../../pwned.txt", b'0', "", b"pwn", 0o644)],
            ),
            (
                "root-escape",
                vec![raw_tar_entry("../pwned.txt", b'0', "", b"pwn", 0o644)],
            ),
            (
                "absolute-path",
                vec![raw_tar_entry("/tmp/pwned.txt", b'0', "", b"pwn", 0o644)],
            ),
            (
                "hardlink",
                vec![
                    raw_tar_entry("files/a.txt", b'0', "", b"ok", 0o644),
                    raw_tar_entry("files/hl.txt", b'1', "files/a.txt", b"", 0o644),
                ],
            ),
            (
                "absolute-symlink",
                vec![raw_tar_entry("files/sym", b'2', "/etc/passwd", b"", 0o777)],
            ),
            (
                "escaping-symlink",
                vec![raw_tar_entry(
                    "files/sub/sym",
                    b'2',
                    "../../outside.txt",
                    b"",
                    0o777,
                )],
            ),
            (
                "symlink-dir-traversal",
                vec![
                    raw_tar_entry("files/real/", b'5', "", b"", 0o755),
                    raw_tar_entry("files/dirlink", b'2', "real", b"", 0o777),
                    raw_tar_entry("files/dirlink/file.txt", b'0', "", b"hi", 0o644),
                ],
            ),
            (
                "fifo-entry",
                vec![raw_tar_entry("files/pipe", b'6', "", b"", 0o644)],
            ),
        ];

        for (label, entries) in cases {
            let root = test_root(label);
            let dest = root.join("phoenix");
            let compressed = compress_brotli(&finish_tar(entries));
            let sha = sha256_hex(&compressed);

            let res = verify_extract_and_swap_from_reader(
                &compressed[..],
                &sha,
                compressed.len() as u64,
                &dest,
                MAX_COMPRESSED_BYTES,
                MAX_DECOMPRESSED_BYTES,
                MAX_ARCHIVE_ENTRIES,
            );
            assert!(res.is_err(), "case '{label}' should have been rejected");
            assert!(!dest.exists(), "case '{label}' should not create dest");

            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn extracts_valid_archive_with_intra_staging_symlink_and_swaps_dest() {
        let root = test_root("valid-swap");
        let dest = root.join("phoenix");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("old.txt"), "old-version").unwrap();

        let mut entries = vec![
            raw_tar_entry("delta_manifest.json", b'0', "", b"{}", 0o644),
            raw_tar_entry("files/", b'5', "", b"", 0o755),
            raw_tar_entry("files/bin/", b'5', "", b"", 0o755),
            raw_tar_entry("files/bin/app", b'0', "", b"hello-phoenix", 0o755),
            raw_tar_entry("files/sub/", b'5', "", b"", 0o755),
        ];
        // Creating file symlinks on Windows requires elevated/Developer Mode privileges.
        #[cfg(unix)]
        entries.push(raw_tar_entry(
            "files/sub/link",
            b'2',
            "../bin/app",
            b"",
            0o777,
        ));
        let tar_bytes = finish_tar(&entries);
        let compressed = compress_brotli(&tar_bytes);
        let sha = sha256_hex(&compressed);

        let out = verify_extract_and_swap_from_reader(
            &compressed[..],
            &sha,
            compressed.len() as u64,
            &dest,
            MAX_COMPRESSED_BYTES,
            MAX_DECOMPRESSED_BYTES,
            MAX_ARCHIVE_ENTRIES,
        )
        .unwrap();

        assert_eq!(out, dest);
        assert!(!dest.join("old.txt").exists());
        assert_eq!(fs::read(dest.join("bin/app")).unwrap(), b"hello-phoenix");
        #[cfg(unix)]
        assert_eq!(fs::read(dest.join("sub/link")).unwrap(), b"hello-phoenix");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_swap_rolls_back_on_rename_failure() {
        let root = test_root("rollback");
        let dest = root.join("phoenix");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "precious").unwrap();

        // Non-existent staging causes second rename to fail; backup must restore dest.
        let missing_staging = root.join("does-not-exist");
        let backup = root.join(".backup-old");
        let res = swap_staged_into_dest(&missing_staging, &dest, &backup);
        assert!(res.is_err());
        assert_eq!(fs::read_to_string(dest.join("keep.txt")).unwrap(), "precious");
        assert!(!backup.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn enforces_compressed_decompressed_and_entry_limits() {
        // Compressed size cap
        let root = test_root("limits");
        let dest = root.join("phoenix");
        let payload = vec![b'A'; 1024];
        let sha = sha256_hex(&payload);
        let err = verify_extract_and_swap_from_reader(
            &payload[..],
            &sha,
            0,
            &dest,
            512,
            MAX_DECOMPRESSED_BYTES,
            MAX_ARCHIVE_ENTRIES,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("exceeds size limit"),
            "unexpected error: {err}"
        );

        // Decompressed size cap
        let tar_bytes = finish_tar(&[raw_tar_entry("files/big.bin", b'0', "", &[0u8; 4096], 0o644)]);
        let compressed = compress_brotli(&tar_bytes);
        let sha = sha256_hex(&compressed);
        let err = verify_extract_and_swap_from_reader(
            &compressed[..],
            &sha,
            compressed.len() as u64,
            &dest,
            MAX_COMPRESSED_BYTES,
            2048,
            MAX_ARCHIVE_ENTRIES,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("byte limit") || err.to_string().contains("failed to read"),
            "unexpected error: {err}"
        );

        // Entry count cap
        let tar_many = finish_tar(&[
            raw_tar_entry("files/a.txt", b'0', "", b"1", 0o644),
            raw_tar_entry("files/b.txt", b'0', "", b"2", 0o644),
            raw_tar_entry("files/c.txt", b'0', "", b"3", 0o644),
        ]);
        let compressed_many = compress_brotli(&tar_many);
        let sha_many = sha256_hex(&compressed_many);
        let err = verify_extract_and_swap_from_reader(
            &compressed_many[..],
            &sha_many,
            compressed_many.len() as u64,
            &dest,
            MAX_COMPRESSED_BYTES,
            MAX_DECOMPRESSED_BYTES,
            2,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("maximum entry count"),
            "unexpected error: {err}"
        );

        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
