use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::Read as _;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_RELEASE_JSON_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

impl UpdateChannel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nightly" | "canary" | "dev" => Self::Nightly,
            "beta" | "alpha" | "prerelease" | "pre" | "rc" => Self::Beta,
            _ => Self::Stable,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Nightly => "nightly",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
            Self::Nightly => "Nightly",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub body: String,
    pub prerelease: bool,
    pub channel: UpdateChannel,
    pub commit: Option<String>,
    pub published_at: Option<String>,
    pub platform_asset_name: Option<String>,
    pub platform_asset_url: Option<String>,
    pub checksums_url: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
            // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
            (PreIdent::Numeric(_), PreIdent::AlphaNum(_)) => Ordering::Less,
            (PreIdent::AlphaNum(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNum(a), PreIdent::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<Vec<PreIdent>>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                // SemVer 2.0.0 §11.3: a pre-release version has lower precedence than a normal version.
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(v: &str) -> Option<SemVer> {
    let trimmed = v.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    // SemVer 2.0.0 §10: ignore `+build` metadata when comparing precedence.
    let without_build = match without_v.split_once('+') {
        Some((before, build)) => {
            if build.is_empty() {
                return None;
            }
            before
        }
        None => without_v,
    };

    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let prerelease = match pre_str {
        Some(pre) => {
            if pre.is_empty() {
                return None;
            }
            let mut idents = Vec::new();
            for raw in pre.split('.') {
                if raw.is_empty()
                    || !raw
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                if raw.bytes().all(|b| b.is_ascii_digit()) {
                    let num = raw.parse::<u64>().ok()?;
                    idents.push(PreIdent::Numeric(num));
                } else {
                    idents.push(PreIdent::AlphaNum(raw.to_owned()));
                }
            }
            Some(idents)
        }
        None => None,
    };

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_newer_semver(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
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

pub fn expected_release_asset_pattern() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos-universal"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x86_64"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "windows-aarch64"
    }
    #[cfg(all(unix, not(target_os = "macos"), target_arch = "x86_64"))]
    {
        "linux-x86_64"
    }
    #[cfg(all(unix, not(target_os = "macos"), target_arch = "aarch64"))]
    {
        "linux-aarch64"
    }
}

fn build_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .redirects(0)
        .user_agent(concat!("Phencord/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Extracts a 7..40 hex commit SHA from nightly release metadata (`Commit: <sha>` in body
/// or `(<sha>)` / `nightly-<sha>` in release name or tag).
pub fn extract_nightly_commit(tag_name: &str, name: &str, body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("Commit:")
            .or_else(|| trimmed.strip_prefix("commit:"))
            .or_else(|| trimmed.strip_prefix("- Commit:"))
            .map(str::trim);
        if let Some(val) = rest {
            let tok = val
                .trim_matches('`')
                .split(|c: char| !c.is_ascii_hexdigit())
                .next()
                .unwrap_or("");
            if tok.len() >= 7 && tok.len() <= 40 {
                return Some(tok[..7].to_ascii_lowercase());
            }
        }
    }
    for source in [name, tag_name] {
        for raw_tok in source.split(|c: char| !c.is_ascii_hexdigit()) {
            if raw_tok.len() >= 7 && raw_tok.len() <= 40 && raw_tok.bytes().any(|b| b.is_ascii_alphabetic())
            {
                return Some(raw_tok[..7].to_ascii_lowercase());
            }
        }
    }
    None
}

fn is_nightly_tag(tag: &str) -> bool {
    let trimmed = tag.trim();
    if trimmed.eq_ignore_ascii_case("nightly") {
        return true;
    }
    parse_semver(trimmed)
        .and_then(|sv| sv.prerelease)
        .and_then(|idents| idents.into_iter().next())
        .is_some_and(|first| {
            matches!(first, PreIdent::AlphaNum(ref s) if s.eq_ignore_ascii_case("nightly"))
        })
}

fn gh_release_to_info(gh: GhRelease, channel: UpdateChannel) -> Result<ReleaseInfo> {
    validate_github_url(&gh.html_url)?;

    let commit = if channel == UpdateChannel::Nightly {
        extract_nightly_commit(&gh.tag_name, &gh.name, &gh.body)
    } else {
        None
    };

    let version = if channel == UpdateChannel::Nightly {
        if parse_semver(&gh.tag_name).is_some() {
            gh.tag_name.trim_start_matches(['v', 'V']).to_owned()
        } else if let Some(ref sha) = commit {
            format!("nightly-{sha}")
        } else if let Some(ref pub_at) = gh.published_at {
            let date = pub_at.split('T').next().unwrap_or("latest");
            format!("nightly-{date}")
        } else {
            gh.tag_name.clone()
        }
    } else {
        gh.tag_name.trim_start_matches(['v', 'V']).to_owned()
    };

    let pat = expected_release_asset_pattern();
    let mut platform_asset_name = None;
    let mut platform_asset_url = None;
    let mut checksums_url = None;

    for a in gh.assets {
        if a.name == "checksums.sha256" {
            validate_github_url(&a.browser_download_url)?;
            checksums_url = Some(a.browser_download_url);
        } else if a.name.contains(pat) && !a.name.ends_with(".sha256") {
            validate_github_url(&a.browser_download_url)?;
            // Prefer standalone installer binaries on macOS/Windows/Linux when available alongside archives.
            let is_preferred = platform_asset_name.is_none()
                || a.name.ends_with(".dmg")
                || a.name.ends_with(".exe")
                || (a.name.starts_with("PhencordInstaller-") && !a.name.ends_with(".tar.gz"));
            if is_preferred {
                platform_asset_name = Some(a.name);
                platform_asset_url = Some(a.browser_download_url);
            }
        }
    }

    Ok(ReleaseInfo {
        version,
        tag_name: gh.tag_name,
        html_url: gh.html_url,
        body: gh.body,
        prerelease: gh.prerelease,
        channel,
        commit,
        published_at: gh.published_at,
        platform_asset_name,
        platform_asset_url,
        checksums_url,
    })
}

fn select_beta_release(releases: Vec<GhRelease>) -> Option<GhRelease> {
    releases
        .into_iter()
        .filter(|r| !r.draft && !is_nightly_tag(&r.tag_name))
        .filter_map(|r| {
            let sv = parse_semver(&r.tag_name)?;
            Some((sv, r))
        })
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r)
}

fn select_nightly_release(releases: Vec<GhRelease>) -> Option<GhRelease> {
    let mut best_semver: Option<(SemVer, GhRelease)> = None;
    let mut legacy_fallback: Option<GhRelease> = None;

    for r in releases.into_iter().filter(|r| !r.draft && is_nightly_tag(&r.tag_name)) {
        if let Some(sv) = parse_semver(&r.tag_name) {
            let replace = best_semver.as_ref().is_none_or(|(cur, _)| sv > *cur);
            if replace {
                best_semver = Some((sv, r));
            }
        } else if legacy_fallback.is_none() {
            legacy_fallback = Some(r);
        }
    }

    best_semver.map(|(_, r)| r).or(legacy_fallback)
}

/// Returns `true` when `rel` represents a newer build for `channel` than the running binary.
pub fn is_update_available(
    current_version: &str,
    current_commit: &str,
    current_build_channel: &str,
    channel: UpdateChannel,
    rel: &ReleaseInfo,
) -> bool {
    match channel {
        UpdateChannel::Nightly => {
            if !current_build_channel.eq_ignore_ascii_case("nightly") {
                return true;
            }
            match (rel.commit.as_deref(), current_commit.trim()) {
                (Some(remote), local) if !local.is_empty() => {
                    let r = &remote[..remote.len().min(7)];
                    let l = &local[..local.len().min(7)];
                    !r.eq_ignore_ascii_case(l)
                }
                _ => true,
            }
        }
        UpdateChannel::Stable => {
            if current_build_channel.eq_ignore_ascii_case("nightly")
                || current_build_channel.eq_ignore_ascii_case("beta")
            {
                return true;
            }
            is_newer_semver(current_version, &rel.version)
        }
        UpdateChannel::Beta => {
            if current_build_channel.eq_ignore_ascii_case("nightly") {
                return true;
            }
            is_newer_semver(current_version, &rel.version)
        }
    }
}

/// Fetches the latest GitHub release metadata for `owner/repo` on the requested `channel`.
pub fn check_release(repo: &str, channel: UpdateChannel) -> Result<ReleaseInfo> {
    validate_github_repo(repo)?;
    let agent = build_http_agent();

    match channel {
        UpdateChannel::Stable => {
            let url = format!("https://api.github.com/repos/{repo}/releases/latest");
            let resp = agent
                .get(&url)
                .set("Accept", "application/vnd.github+json")
                .call()
                .with_context(|| format!("GitHub stable release check failed for {repo}"))?;
            if !(200..300).contains(&resp.status()) {
                bail!("GitHub release check returned HTTP {}", resp.status());
            }
            let limited = resp.into_reader().take(MAX_RELEASE_JSON_BYTES);
            let gh: GhRelease = serde_json::from_reader(limited)
                .context("failed to parse GitHub release JSON (or response exceeded 1 MiB)")?;
            gh_release_to_info(gh, UpdateChannel::Stable)
        }
        UpdateChannel::Beta => {
            let url = format!("https://api.github.com/repos/{repo}/releases?per_page=30");
            let resp = agent
                .get(&url)
                .set("Accept", "application/vnd.github+json")
                .call()
                .with_context(|| format!("GitHub beta release check failed for {repo}"))?;
            if !(200..300).contains(&resp.status()) {
                bail!("GitHub beta release check returned HTTP {}", resp.status());
            }
            let limited = resp.into_reader().take(MAX_RELEASE_JSON_BYTES);
            let releases: Vec<GhRelease> = serde_json::from_reader(limited)
                .context("failed to parse GitHub releases list (or response exceeded 1 MiB)")?;
            let best = select_beta_release(releases)
                .context("no published beta or stable SemVer release found on GitHub")?;
            gh_release_to_info(best, UpdateChannel::Beta)
        }
        UpdateChannel::Nightly => {
            let url = format!("https://api.github.com/repos/{repo}/releases?per_page=30");
            let resp = agent
                .get(&url)
                .set("Accept", "application/vnd.github+json")
                .call()
                .with_context(|| format!("GitHub nightly release check failed for {repo}"))?;
            if !(200..300).contains(&resp.status()) {
                bail!("GitHub nightly release check returned HTTP {}", resp.status());
            }
            let limited = resp.into_reader().take(MAX_RELEASE_JSON_BYTES);
            let releases: Vec<GhRelease> = serde_json::from_reader(limited)
                .context("failed to parse GitHub releases list (or response exceeded 1 MiB)")?;
            let best = select_nightly_release(releases)
                .context("no published nightly release found on GitHub")?;
            gh_release_to_info(best, UpdateChannel::Nightly)
        }
    }
}

/// Fetches the latest stable GitHub release metadata for `owner/repo`.
pub fn check_latest_release(repo: &str) -> Result<ReleaseInfo> {
    check_release(repo, UpdateChannel::Stable)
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

const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;
const MAX_RELEASE_ASSET_BYTES: usize = 128 * 1024 * 1024;
const MAX_GITHUB_REDIRECTS: usize = 3;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_parses_checksums() {
        assert!(is_newer_semver("0.1.0", "0.2.0"));
        assert!(is_newer_semver("0.1.0", "v0.1.1"));
        assert!(!is_newer_semver("0.2.0", "0.1.9"));
        assert!(!is_newer_semver("0.1.0", "0.1.0"));

        let sha = "a".repeat(64);
        let parsed = parse_checksums(&format!("{sha}  Phencord-macos-universal.tar.gz\n"));
        assert_eq!(parsed.get("Phencord-macos-universal.tar.gz"), Some(&sha));
    }

    #[test]
    fn semver_handles_prerelease_and_build_metadata() {
        // Prerelease < stable
        assert!(is_newer_semver("0.1.0-rc.1", "0.1.0"));
        assert!(!is_newer_semver("0.1.0", "0.1.0-rc.1"));

        // Prerelease ordering: numeric vs lexical & alpha < beta < rc
        assert!(is_newer_semver("0.1.0-alpha.1", "0.1.0-beta.1"));
        assert!(is_newer_semver("0.1.0-rc.2", "0.1.0-rc.10"));
        assert!(is_newer_semver("0.1.0-alpha", "0.1.0-alpha.1"));
        assert!(is_newer_semver("0.1.0-1", "0.1.0-alpha"));

        // Build metadata ignored
        assert!(!is_newer_semver("0.1.0+build.1", "0.1.0+build.2"));
        assert!(!is_newer_semver("0.1.0+build.2", "0.1.0+build.1"));
        assert!(is_newer_semver("0.1.0-rc.1+sha.aaa", "0.1.0+sha.bbb"));
        assert!(!is_newer_semver("0.1.0+sha.bbb", "0.1.0-rc.1+sha.aaa"));

        // Malformed inputs
        assert!(!is_newer_semver("0.1.0-", "0.1.0"));
        assert!(!is_newer_semver("0.1.0+", "0.1.0"));
        assert!(!is_newer_semver("0.1.0.1", "0.2.0"));
    }

    #[test]
    fn validates_github_repo_slugs() {
        assert!(validate_github_repo("phencord/phencord").is_ok());
        assert!(validate_github_repo("my-org_1/repo.rs").is_ok());

        for bad in [
            "",
            "phencord",
            "a/b/c",
            "../evil",
            "evil/..",
            "./repo",
            "owner/.",
            "owner/repo?foo=bar",
            "owner/repo#frag",
            "owner/repo with space",
            "owner/repo\nX-Injected: 1",
            "/repo",
            "owner/",
        ] {
            assert!(
                validate_github_repo(bad).is_err(),
                "expected repo slug {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn validates_github_release_urls() {
        assert!(validate_github_url("https://github.com/phencord/phencord/releases/tag/v0.1.0").is_ok());
        assert!(validate_github_url("https://objects.githubusercontent.com/github-production-release-asset/123").is_ok());
        assert!(validate_github_url("https://release-assets.githubusercontent.com/file.tar.gz").is_ok());

        for bad in [
            "http://github.com/phencord/phencord",
            "https://evil.com/phencord/phencord",
            "https://github.com.evil.com/release",
            "https://github.com@evil.com/release",
            "https://github.com:444/release",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://github.com/a b",
        ] {
            assert!(
                validate_github_url(bad).is_err(),
                "expected URL {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn channel_parsing_and_beta_selection_skip_drafts_and_nightly() {
        assert_eq!(UpdateChannel::parse("stable"), UpdateChannel::Stable);
        assert_eq!(UpdateChannel::parse("beta"), UpdateChannel::Beta);
        assert_eq!(UpdateChannel::parse("alpha"), UpdateChannel::Beta);
        assert_eq!(UpdateChannel::parse("prerelease"), UpdateChannel::Beta);
        assert_eq!(UpdateChannel::parse("nightly"), UpdateChannel::Nightly);
        assert_eq!(UpdateChannel::parse("unknown"), UpdateChannel::Stable);

        let mk = |tag: &str, draft: bool, pre: bool| GhRelease {
            tag_name: tag.to_owned(),
            name: tag.to_owned(),
            html_url: format!("https://github.com/phencord/phencord/releases/tag/{tag}"),
            body: String::new(),
            draft,
            prerelease: pre,
            published_at: None,
            assets: Vec::new(),
        };

        let chosen = select_beta_release(vec![
            mk("nightly", false, true),
            mk("v0.1.1-nightly.20261210.15", false, true),
            mk("v0.2.0-beta.1", true, true),
            mk("v0.1.0-alpha.2", false, true),
            mk("v0.1.0-beta.1", false, true),
            mk("v0.1.0-beta.3", false, true),
        ])
        .expect("should select highest non-draft SemVer release");
        assert_eq!(chosen.tag_name, "v0.1.0-beta.3");

        let chosen_nightly = select_nightly_release(vec![
            mk("nightly", false, true),
            mk("v0.1.0", false, false),
            mk("v0.1.0-beta.3", false, true),
            mk("v0.1.1-nightly.20261210.2", false, true),
            mk("v0.1.1-nightly.20261210.10", false, true),
            mk("v0.1.1-nightly.20261211.1", true, true),
        ])
        .expect("should select highest non-draft versioned nightly release");
        assert_eq!(chosen_nightly.tag_name, "v0.1.1-nightly.20261210.10");

        let legacy_nightly = select_nightly_release(vec![
            mk("v0.1.0", false, false),
            mk("nightly", false, true),
        ])
        .expect("should fall back to legacy nightly tag");
        assert_eq!(legacy_nightly.tag_name, "nightly");
    }

    #[test]
    fn nightly_commit_extraction_and_update_detection() {
        assert_eq!(
            extract_nightly_commit("nightly", "Phencord Nightly", "Commit: `a1b2c3d4e5f6`"),
            Some("a1b2c3d".to_owned())
        );
        assert_eq!(
            extract_nightly_commit(
                "v0.1.1-nightly.20261210.15",
                "Phencord Nightly 0.1.1-nightly.20261210.15 (deadbeef1234)",
                ""
            ),
            Some("deadbee".to_owned())
        );

        let nightly_rel = ReleaseInfo {
            version: "nightly-deadbee".to_owned(),
            tag_name: "nightly".to_owned(),
            html_url: "https://github.com/phencord/phencord/releases/tag/nightly".to_owned(),
            body: String::new(),
            prerelease: true,
            channel: UpdateChannel::Nightly,
            commit: Some("deadbee".to_owned()),
            published_at: Some("2026-12-10T03:00:00Z".to_owned()),
            platform_asset_name: None,
            platform_asset_url: None,
            checksums_url: None,
        };
        assert!(!is_update_available(
            "0.1.0",
            "deadbee",
            "nightly",
            UpdateChannel::Nightly,
            &nightly_rel
        ));
        assert!(is_update_available(
            "0.1.0",
            "1234567",
            "nightly",
            UpdateChannel::Nightly,
            &nightly_rel
        ));
        assert!(is_update_available(
            "0.1.0",
            "deadbee",
            "stable",
            UpdateChannel::Nightly,
            &nightly_rel
        ));
        let stable_rel = ReleaseInfo {
            version: "1.0.0".to_owned(),
            tag_name: "v1.0.0".to_owned(),
            html_url: "https://github.com/phencord/phencord/releases/tag/v1.0.0".to_owned(),
            body: String::new(),
            prerelease: false,
            channel: UpdateChannel::Stable,
            commit: None,
            published_at: None,
            platform_asset_name: None,
            platform_asset_url: None,
            checksums_url: None,
        };
        assert!(is_update_available(
            "1.0.0",
            "deadbee",
            "nightly",
            UpdateChannel::Stable,
            &stable_rel
        ));
        assert!(!is_update_available(
            "1.0.0",
            "deadbee",
            "stable",
            UpdateChannel::Stable,
            &stable_rel
        ));
    }
}
