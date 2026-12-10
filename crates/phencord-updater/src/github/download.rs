use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Component, Path};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use super::ReleaseInfo;

const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;
const MAX_RELEASE_ASSET_BYTES: usize = 128 * 1024 * 1024;
const MAX_GITHUB_REDIRECTS: usize = 3;

/// Validates that a GitHub release asset filename is a single plain filename
/// (no path separators, traversal segments, leading `-`, drive/ADS `:`, or control/whitespace).
pub fn validate_release_asset_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 255 {
        bail!("invalid release asset filename length: {name:?}");
    }
    if name.starts_with('-')
        || name.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || name.contains(['/', '\\', ':', '\0'])
    {
        bail!("unsafe release asset filename: {name:?}");
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => bail!("release asset filename must be a single normal path component: {name:?}"),
    }
}

/// Validates that `repo` matches `^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$` (and has no `.` / `..` segments).
pub fn validate_github_repo(repo: &str) -> Result<()> {
    let Some((owner, name)) = repo.split_once('/') else {
        bail!("invalid GitHub repository slug: {repo:?}");
    };
    if name.contains('/') {
        bail!("invalid GitHub repository slug: {repo:?}");
    }
    for seg in [owner, name] {
        if seg.is_empty()
            || seg.len() > 100
            || seg == "."
            || seg == ".."
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            bail!("invalid GitHub repository slug: {repo:?}");
        }
    }
    Ok(())
}

/// Verifies a release or download URL is `https://` on an expected GitHub host.
pub fn validate_github_url(url: &str) -> Result<()> {
    if url.is_empty() || url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        bail!("invalid GitHub URL: contains control or whitespace characters");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        bail!("GitHub URL must use https://: {url}");
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    let tail = &rest[host_end..];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || (!tail.is_empty() && !tail.starts_with('/'))
    {
        bail!("invalid GitHub URL authority: {url}");
    }
    let host = authority.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    ) {
        bail!("unexpected GitHub release host '{host}' in URL: {url}");
    }
    Ok(())
}

/// Parses standard `sha256sum` output (`<hex>  <filename>`) into a map.
pub fn parse_checksums(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(hex), Some(name)) = (parts.next(), parts.next()) {
            let hex = hex.to_ascii_lowercase();
            let clean_name = name.trim_start_matches('*').to_owned();
            if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                map.insert(clean_name, hex);
            }
        }
    }
    map
}

pub fn verify_bytes_sha256(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let mut h = Sha256::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut actual = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(actual, "{b:02x}");
    }
    if actual != expected_hex.trim().to_ascii_lowercase() {
        bail!("SHA-256 mismatch: expected {expected_hex}, got {actual}");
    }
    Ok(())
}

fn download_github_bytes(initial_url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .redirects(0)
        .user_agent(concat!("Phencord/", env!("CARGO_PKG_VERSION")))
        .build();

    let mut current_url = initial_url.to_owned();
    for _ in 0..=MAX_GITHUB_REDIRECTS {
        validate_github_url(&current_url)?;
        let resp = agent
            .get(&current_url)
            .call()
            .with_context(|| format!("GitHub download failed for {current_url}"))?;
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .header("Location")
                .context("GitHub redirect response missing Location header")?;
            validate_github_url(loc)?;
            current_url = loc.to_owned();
            continue;
        }
        if !(200..300).contains(&status) {
            bail!("GitHub download returned HTTP {status} for {current_url}");
        }
        let mut buf = Vec::new();
        resp.into_reader()
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)
            .with_context(|| format!("failed reading response body from {current_url}"))?;
        if buf.len() > max_bytes {
            bail!("downloaded file exceeded {max_bytes} byte safety limit");
        }
        return Ok(buf);
    }
    bail!("too many redirects while downloading from GitHub")
}

/// Downloads the platform release asset for `rel` and strictly verifies its SHA-256 against
/// the release's `checksums.sha256` before returning `(asset_name, verified_bytes)`.
pub fn download_verified_release_asset(rel: &ReleaseInfo) -> Result<(String, Vec<u8>)> {
    let asset_name = rel
        .platform_asset_name
        .as_deref()
        .context("Release does not contain a matching installer asset for this platform")?;
    validate_release_asset_name(asset_name)?;
    let asset_url = rel
        .platform_asset_url
        .as_deref()
        .context("Release is missing platform asset download URL")?;
    let checksums_url = rel
        .checksums_url
        .as_deref()
        .context("Release is missing checksums.sha256; refusing unverified download")?;

    let checksums_bytes = download_github_bytes(checksums_url, MAX_CHECKSUMS_BYTES)
        .context("Failed to download checksums.sha256")?;
    let checksums_text =
        std::str::from_utf8(&checksums_bytes).context("checksums.sha256 is not valid UTF-8")?;
    let checksums = parse_checksums(checksums_text);
    let expected_sha = checksums
        .get(asset_name)
        .with_context(|| format!("checksums.sha256 does not list {asset_name}"))?;

    let bytes = download_github_bytes(asset_url, MAX_RELEASE_ASSET_BYTES)
        .with_context(|| format!("Failed to download {asset_name}"))?;
    verify_bytes_sha256(&bytes, expected_sha)?;
    Ok((asset_name.to_owned(), bytes))
}
