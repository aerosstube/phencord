use std::env;
#[cfg(any(phencord_embedded_payload, test))]
use std::fs::OpenOptions;
use std::fs;
#[cfg(any(phencord_embedded_payload, test))]
use std::io::Write as _;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
#[cfg(any(phencord_embedded_payload, test))]
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context, Result};
use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_sigscan::patcher;
use phencord_sigscan::{locate_all, BinaryImage};
use phencord_updater::{
    check_release, current_discord_arch, current_discord_platform, download_and_extract_phoenix,
    download_verified_release_asset, fetch_phoenix_manifest, is_update_available, UpdateChannel,
    BUILD_CHANNEL, BUILD_COMMIT, CURRENT_VERSION,
};
use serde::Serialize;
#[cfg(any(phencord_embedded_payload, test))]
use sha2::{Digest, Sha256};

#[cfg(any(phencord_embedded_payload, test))]
static PAYLOAD_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize)]
pub struct DetectedInstall {
    pub label: String,
    pub path: String,
    pub is_patched: bool,
    pub is_managed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnvSnapshot {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub phencord_home: String,
    pub installs: Vec<DetectedInstall>,
    pub has_loader: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SigSummary {
    pub format: String,
    pub arch: String,
    pub function_count: usize,
    pub access_gate_ok: bool,
    pub access_gate_detail: String,
    pub mana_theme_ok: bool,
    pub mana_theme_detail: String,
    pub gateway_ok: bool,
    pub gateway_detail: String,
    pub settings_ok: bool,
    pub settings_detail: String,
}

fn loader_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "libphencord.dylib"
    }
    #[cfg(target_os = "windows")]
    {
        "phencord.dll"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "libphencord.so"
    }
}

fn launcher_name() -> &'static str {
    if cfg!(windows) {
        "phencord.exe"
    } else {
        "phencord"
    }
}

#[cfg(phencord_embedded_payload)]
mod embedded_payload {
    pub const LOADER_BYTES: &[u8] = include_bytes!(env!("PHENCORD_EMBED_LOADER_ABS"));
    pub const LAUNCHER_BYTES: &[u8] = include_bytes!(env!("PHENCORD_EMBED_LAUNCHER_ABS"));
}

#[cfg(any(phencord_embedded_payload, test))]
fn bytes_sha256(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().into()
}

#[cfg(any(phencord_embedded_payload, test))]
fn file_matches_sha256(path: &Path, expected: &[u8; 32]) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => h.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    let actual: [u8; 32] = h.finalize().into();
    &actual == expected
}

/// Atomically writes an embedded binary payload into `bin_dir/filename` if missing or changed.
#[cfg(any(phencord_embedded_payload, test))]
fn materialize_payload_file(bin_dir: &Path, filename: &str, bytes: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(bin_dir)
        .with_context(|| format!("Failed to create directory {}", bin_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(bin_dir, fs::Permissions::from_mode(0o700));
    }

    let dest = bin_dir.join(filename);
    let expected = bytes_sha256(bytes);
    if dest.is_file() && file_matches_sha256(&dest, &expected) {
        return Ok(dest);
    }

    let pid = std::process::id();
    let seq = PAYLOAD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = bin_dir.join(format!(".{filename}.{pid}.{seq}.tmp"));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o755);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("Failed to create temporary file {}", tmp.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("Failed to write {}", tmp.display()))?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    #[cfg(windows)]
    {
        if dest.exists() {
            let bak = bin_dir.join(format!(".{filename}.{pid}.{seq}.bak"));
            if fs::rename(&dest, &bak).is_ok() {
                if let Err(err) = fs::rename(&tmp, &dest) {
                    let _ = fs::rename(&bak, &dest);
                    let _ = fs::remove_file(&tmp);
                    return Err(err.into());
                }
                let _ = fs::remove_file(&bak);
                return Ok(dest);
            }
        }
    }

    if let Err(err) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err)
            .with_context(|| format!("Failed to save binary {}", dest.display()));
    }
    Ok(dest)
}

#[cfg(phencord_embedded_payload)]
fn extract_embedded_binary(filename: &str) -> Option<PathBuf> {
    let bytes = if filename == loader_name() {
        embedded_payload::LOADER_BYTES
    } else if filename == launcher_name() {
        embedded_payload::LAUNCHER_BYTES
    } else {
        return None;
    };
    let paths = PhencordPaths::resolve().ok()?;
    let bin_dir = paths.root.join("bin");
    materialize_payload_file(&bin_dir, filename, bytes).ok()
}

#[cfg(not(phencord_embedded_payload))]
fn extract_embedded_binary(_filename: &str) -> Option<PathBuf> {
    None
}

pub fn has_bundled_loader() -> bool {
    cfg!(phencord_embedded_payload) || find_sibling_binary(loader_name()).is_some()
}

/// Resolves a companion binary (`libphencord`/`phencord.dll` or `phencord`/`phencord.exe`),
/// preferring sibling files next to the installer and falling back to embedded standalone payload.
pub fn resolve_bundled_binary(filename: &str) -> Option<PathBuf> {
    find_sibling_binary(filename).or_else(|| extract_embedded_binary(filename))
}

pub fn find_sibling_binary(filename: &str) -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    [
        dir.join(filename),
        dir.join("deps").join(filename),
        dir.join("../Resources").join(filename),
    ]
    .into_iter()
    .find(|cand| cand.is_file())
}

#[derive(Clone, Debug)]
pub struct ValidatedPhoenixTarget {
    #[cfg(not(target_os = "macos"))]
    pub canon_app: PathBuf,
    pub canon_exe: PathBuf,
    #[cfg(target_os = "macos")]
    pub macos_bundle: PathBuf,
}

fn read_magic(path: &Path) -> Result<[u8; 4]> {
    let mut f = fs::File::open(path)
        .with_context(|| format!("Failed to open file {}", path.display()))?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic)?;
    if n < 4 {
        bail!("File {} is too small to be a valid executable", path.display());
    }
    Ok(magic)
}

#[cfg(target_os = "macos")]
fn is_macho_magic(magic: [u8; 4]) -> bool {
    let le = u32::from_le_bytes(magic);
    matches!(le, 0xfeed_facf | 0xcffa_edfe | 0xcafe_babe | 0xbeba_feca)
}

/// Strictly validates that `app_path` refers to a genuine Discord Phoenix / Discord Development
/// bundle or executable, blocking arbitrary binaries, scripts, and symlink tricks.
pub fn validate_phoenix_target(app_path: &Path) -> Result<ValidatedPhoenixTarget> {
    if app_path.as_os_str().is_empty() {
        bail!("Discord Phoenix path is empty");
    }
    if app_path.to_string_lossy().contains('\0') {
        bail!("Invalid Discord Phoenix path");
    }
    for comp in app_path.components() {
        if matches!(comp, Component::ParentDir) {
            bail!(
                "Discord Phoenix path cannot contain '..': {}",
                app_path.display()
            );
        }
    }

    let canon_app = fs::canonicalize(app_path)
        .with_context(|| format!("Discord Phoenix path not found: {}", app_path.display()))?;
    let exe = patcher::resolve_executable(&canon_app)?;
    let canon_exe = fs::canonicalize(&exe)
        .with_context(|| format!("Executable not found: {}", exe.display()))?;

    if !canon_exe.is_file() {
        bail!("Target path is not a regular file: {}", canon_exe.display());
    }
    if canon_app.is_dir() && !canon_exe.starts_with(&canon_app) {
        bail!(
            "Executable {} escapes target directory {}",
            canon_exe.display(),
            canon_app.display()
        );
    }

    let exe_name = canon_exe
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid executable filename")?;

    #[cfg(target_os = "macos")]
    {
        if !matches!(exe_name, "Discord Development" | "Discord") {
            bail!(
                "Only Discord Phoenix / Discord Development apps are allowed (got '{}')",
                exe_name
            );
        }
        let macos_dir = canon_exe
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS"))
            .context("Executable must reside inside Contents/MacOS of a .app bundle")?;
        let contents_dir = macos_dir
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents"))
            .context("Invalid .app bundle structure (missing Contents)")?;
        let bundle_dir = contents_dir
            .parent()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
            .context("Executable must reside inside a .app bundle")?;
        let bundle_name = bundle_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !bundle_name.starts_with("discord") {
            bail!(
                "Only Discord*.app bundles are allowed (got '{}')",
                bundle_dir.display()
            );
        }
        if !contents_dir.join("Info.plist").is_file() {
            bail!("Missing Contents/Info.plist in {}", bundle_dir.display());
        }
        let magic = read_magic(&canon_exe)?;
        if !is_macho_magic(magic) {
            bail!(
                "File {} is not a valid Mach-O executable",
                canon_exe.display()
            );
        }
        let macos_bundle = bundle_dir.to_path_buf();
        Ok(ValidatedPhoenixTarget {
            canon_exe,
            macos_bundle,
        })
    }

    #[cfg(target_os = "windows")]
    {
        if !exe_name.eq_ignore_ascii_case("DiscordDevelopment.exe")
            && !exe_name.eq_ignore_ascii_case("DiscordPhoenix.exe")
        {
            bail!(
                "Only DiscordDevelopment.exe / DiscordPhoenix.exe is allowed (got '{}')",
                exe_name
            );
        }
        let magic = read_magic(&canon_exe)?;
        if &magic[..2] != b"MZ" {
            bail!(
                "File {} is not a valid PE executable",
                canon_exe.display()
            );
        }
        Ok(ValidatedPhoenixTarget {
            canon_app,
            canon_exe,
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if !matches!(exe_name, "DiscordDevelopment" | "DiscordPhoenix") {
            bail!(
                "Only DiscordDevelopment / DiscordPhoenix is allowed (got '{}')",
                exe_name
            );
        }
        let magic = read_magic(&canon_exe)?;
        let is_elf = &magic == b"\x7fELF";
        let is_phencord_wrapper = if !is_elf {
            let orig = canon_exe.with_extension("phencord-orig");
            orig.is_file()
                && read_magic(&orig).is_ok_and(|m| &m == b"\x7fELF")
                && fs::read_to_string(&canon_exe)
                    .is_ok_and(|s| s.starts_with("#!/bin/sh\n") && s.contains("libphencord.so"))
        } else {
            false
        };
        if !is_elf && !is_phencord_wrapper {
            bail!(
                "File {} is not a valid Discord Phoenix ELF binary",
                canon_exe.display()
            );
        }
        Ok(ValidatedPhoenixTarget {
            canon_app,
            canon_exe,
        })
    }
}

pub fn find_all_phoenix_installs() -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push_if_valid = |label: &str, path: PathBuf, is_managed: bool| {
        if !path.exists() || validate_phoenix_target(&path).is_err() {
            return;
        }
        let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(canon) {
            let patched = patcher::is_patched(&path);
            found.push(DetectedInstall {
                label: label.to_owned(),
                path: path.display().to_string(),
                is_patched: patched,
                is_managed,
            });
        }
    };

    if let Ok(paths) = PhencordPaths::resolve() {
        let managed = paths.root.join("phoenix");
        #[cfg(target_os = "macos")]
        {
            let inner = managed.join("Discord Development.app");
            if inner.exists() {
                push_if_valid("Discord Phoenix (Downloaded)", inner, true);
            } else {
                push_if_valid("Discord Phoenix (Downloaded)", managed, true);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            push_if_valid("Discord Phoenix (Downloaded)", managed, true);
        }
    }

    #[cfg(target_os = "macos")]
    {
        push_if_valid(
            "Discord Development (Phoenix)",
            PathBuf::from("/Applications/Discord Development.app"),
            false,
        );
        push_if_valid(
            "Discord Phoenix",
            PathBuf::from("/Applications/Discord Phoenix.app"),
            false,
        );
        if let Some(home) = env::var_os("HOME").filter(|h| !h.is_empty()) {
            let home = PathBuf::from(home);
            push_if_valid(
                "Discord Development (User)",
                home.join("Applications/Discord Development.app"),
                false,
            );
            push_if_valid(
                "Discord Phoenix (User)",
                home.join("Applications/Discord Phoenix.app"),
                false,
            );
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA").filter(|l| !l.is_empty()) {
            let local = PathBuf::from(local);
            let dev_dir = local.join("DiscordDevelopment");
            push_if_valid(
                "Discord Development (Phoenix)",
                dev_dir.join("DiscordDevelopment.exe"),
                false,
            );
            if let Ok(rd) = fs::read_dir(&dev_dir) {
                let mut app_dirs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.starts_with("app-"))
                    })
                    .collect();
                app_dirs.sort();
                app_dirs.reverse();
                for dir in app_dirs {
                    push_if_valid(
                        "Discord Development (Phoenix)",
                        dir.join("DiscordDevelopment.exe"),
                        false,
                    );
                }
            }
            push_if_valid(
                "Discord Phoenix",
                local.join("DiscordPhoenix/DiscordDevelopment.exe"),
                false,
            );
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = env::var_os("HOME").filter(|h| !h.is_empty()) {
            push_if_valid(
                "Discord Phoenix",
                PathBuf::from(home).join(".local/opt/discord-phoenix/bin/DiscordDevelopment"),
                false,
            );
        }
        push_if_valid(
            "Discord Development",
            PathBuf::from("/opt/discord-development/DiscordDevelopment"),
            false,
        );
    }

    found
}

pub fn collect_snapshot() -> Result<EnvSnapshot> {
    let paths = PhencordPaths::resolve()?;
    Ok(EnvSnapshot {
        version: CURRENT_VERSION.to_owned(),
        os: env::consts::OS.to_owned(),
        arch: env::consts::ARCH.to_owned(),
        phencord_home: paths.root.display().to_string(),
        installs: find_all_phoenix_installs(),
        has_loader: has_bundled_loader(),
    })
}

pub fn scan_phoenix_binary(app_path: &Path) -> Result<SigSummary> {
    let target = validate_phoenix_target(app_path)?;
    let bytes = fs::read(&target.canon_exe)
        .with_context(|| format!("Failed to read {}", target.canon_exe.display()))?;
    let img = BinaryImage::from_bytes(&bytes)?;
    let r = locate_all(&img);

    let (ag_ok, ag_det) = match r.access_gate {
        Ok(g) => (true, format!("{} evaluator(s)", g.evaluator_rvas.len())),
        Err(e) => (false, e),
    };
    let (mt_ok, mt_det) = match r.mana_theme {
        Ok(m) => (
            m.semantic_get_mut_rva.is_some(),
            format!(
                "get_mut={:?}, {} refs",
                m.semantic_get_mut_rva.map(|v| format!("{v:#x}")),
                m.mana_theme_ref_rvas.len()
            ),
        ),
        Err(e) => (false, e),
    };
    let (gw_ok, gw_det) = match r.gateway {
        Ok(g) => (
            true,
            format!(
                "{} adopt, {} dispatch",
                g.socket_adopt_rvas.len(),
                g.dispatch_observer_rvas.len()
            ),
        ),
        Err(e) => (false, e),
    };
    let (st_ok, st_det) = match r.settings {
        Ok(s) => (true, format!("{} refs", s.desktop_phoenix_rvas.len())),
        Err(e) => (false, e),
    };

    Ok(SigSummary {
        format: format!("{:?}", r.format),
        arch: format!("{:?}", r.arch),
        function_count: r.function_count,
        access_gate_ok: ag_ok,
        access_gate_detail: ag_det,
        mana_theme_ok: mt_ok,
        mana_theme_detail: mt_det,
        gateway_ok: gw_ok,
        gateway_detail: gw_det,
        settings_ok: st_ok,
        settings_detail: st_det,
    })
}

fn ensure_starter_home() -> Result<PhencordPaths> {
    let paths = PhencordPaths::resolve()?;
    paths.ensure_dirs()?;
    if !paths.config_file.exists() {
        PhencordConfig::default().save(&paths.config_file)?;
    }
    if let Some(launcher) = resolve_bundled_binary(launcher_name()) {
        let _ = Command::new(launcher).arg("init").output();
    }
    Ok(paths)
}

pub fn install_phencord(phoenix_app: &Path, repair: bool) -> Result<String> {
    let target = validate_phoenix_target(phoenix_app)?;
    let paths = ensure_starter_home()?;
    if repair && paths.cache_dir.exists() {
        let _ = fs::remove_dir_all(&paths.cache_dir);
        let _ = fs::create_dir_all(&paths.cache_dir);
    }
    let loader = resolve_bundled_binary(loader_name())
        .context("Phencord loader library was not found next to the installer")?;
    #[cfg(target_os = "macos")]
    {
        patcher::patch_install(&target.macos_bundle, &loader)
    }
    #[cfg(target_os = "windows")]
    {
        let mut msg = patcher::patch_install(&target.canon_app, &loader)?;
        let launcher = resolve_bundled_binary(launcher_name());
        if let Err(e) = phencord_common::windows_shell::register_windows_installation(
            &target.canon_exe,
            &paths,
            CURRENT_VERSION,
            launcher.as_deref(),
        ) {
            msg.push_str(&format!(" (Windows shell registration skipped: {e})"));
        } else {
            msg.push_str(" (added to Control Panel & Start Menu)");
        }
        Ok(msg)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        patcher::patch_install(&target.canon_app, &loader)
    }
}

pub fn uninstall_phencord(phoenix_app: &Path) -> Result<String> {
    let target = validate_phoenix_target(phoenix_app)?;
    if let Ok(paths) = PhencordPaths::resolve() {
        let _ = fs::remove_dir_all(&paths.shadow_dir);
        let _ = fs::remove_dir_all(&paths.cache_dir);
    }
    #[cfg(target_os = "macos")]
    {
        patcher::unpatch_install(&target.macos_bundle)
    }
    #[cfg(target_os = "windows")]
    {
        let msg = patcher::unpatch_install(&target.canon_app)?;
        phencord_common::windows_shell::unregister_windows_installation();
        Ok(msg)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        patcher::unpatch_install(&target.canon_app)
    }
}

pub fn launch_phencord(phoenix_app: &Path, safe_mode: bool) -> Result<String> {
    let target = validate_phoenix_target(phoenix_app)?;

    #[cfg(target_os = "macos")]
    {
        if !safe_mode {
            let status = Command::new("/usr/bin/open")
                .arg("--")
                .arg(&target.macos_bundle)
                .status()
                .context("Failed to open application")?;
            if !status.success() {
                bail!("open exited with an error ({status})");
            }
            return Ok(format!("Opened {}", target.macos_bundle.display()));
        }
        let child = Command::new(&target.canon_exe)
            .env("PHENCORD_SAFE_MODE", "1")
            .spawn()
            .context("Failed to launch Discord Phoenix")?;
        Ok(format!(
            "Launched {} (pid={})",
            target.canon_exe.display(),
            child.id()
        ))
    }

    #[cfg(target_os = "windows")]
    {
        let launch_exe = phencord_common::windows_shell::strip_verbatim_prefix(&target.canon_exe);
        if !patcher::is_patched(&launch_exe) {
            if let Some(launcher) = resolve_bundled_binary("phencord.exe") {
                let mut cmd = Command::new(&launcher);
                cmd.arg("run").arg("--app").arg(&launch_exe);
                if safe_mode {
                    cmd.arg("--safe");
                }
                let child = cmd
                    .spawn()
                    .context("Failed to launch phencord.exe")?;
                return Ok(format!(
                    "Launched {} for {} (pid={})",
                    launcher.display(),
                    launch_exe.display(),
                    child.id()
                ));
            }
        }
        let child = Command::new(&launch_exe)
            .env("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" })
            .spawn()
            .context("Failed to launch Discord Phoenix")?;
        Ok(format!(
            "Launched {} (pid={})",
            launch_exe.display(),
            child.id()
        ))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let child = Command::new(&target.canon_exe)
            .env("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" })
            .spawn()
            .context("Failed to launch Discord Phoenix")?;
        Ok(format!(
            "Launched {} (pid={})",
            target.canon_exe.display(),
            child.id()
        ))
    }
}

pub fn download_official_phoenix() -> Result<(String, String)> {
    let paths = PhencordPaths::resolve()?;
    paths.ensure_dirs()?;
    let plat = current_discord_platform();
    let arch = current_discord_arch();
    let manifest = fetch_phoenix_manifest(plat, arch)?;
    let dest = paths.root.join("phoenix");
    download_and_extract_phoenix(&manifest, &dest)?;
    let target = {
        #[cfg(target_os = "macos")]
        {
            let inner = dest.join("Discord Development.app");
            if inner.exists() {
                inner
            } else {
                dest
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            dest
        }
    };
    Ok((manifest.version, target.display().to_string()))
}

/// Validates an external URL strictly before passing it to the OS URL opener.
/// Requires `https://`, rejects leading `-`, control characters, whitespace, quotes,
/// and shell / `cmd.exe` metacharacters (`&`, `|`, `^`, `%`, etc.).
pub fn validate_external_url(url: &str) -> Result<()> {
    if url.is_empty() || url.len() > 2048 {
        bail!("Invalid URL length");
    }
    if url.starts_with('-') {
        bail!("URL cannot start with '-'");
    }
    if !url.starts_with("https://") {
        bail!("Only https:// URLs are allowed");
    }
    for c in url.chars() {
        if !c.is_ascii()
            || c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '`'
                    | '&'
                    | '|'
                    | '^'
                    | '%'
                    | '<'
                    | '>'
                    | ';'
                    | '$'
                    | '\\'
                    | '('
                    | ')'
                    | '{'
                    | '}'
            )
        {
            bail!("URL contains a disallowed character");
        }
    }

    let rest = &url["https://".len()..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    if authority.is_empty() || authority.contains('@') {
        bail!("Invalid URL host");
    }
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.starts_with('-')
        || host.ends_with('-')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        bail!("Invalid URL domain");
    }
    if let Some(port) = port_opt {
        if port.is_empty() || port.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
            bail!("Invalid URL port");
        }
    }
    Ok(())
}

fn spawn_url_opener(url: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg("--")
            .arg(url)
            .spawn()
            .context("Failed to execute /usr/bin/open")?;
    }
    #[cfg(target_os = "windows")]
    {
        let rundll = env::var_os("SystemRoot")
            .map(|sr| PathBuf::from(sr).join("System32").join("rundll32.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("rundll32.exe"));
        Command::new(rundll)
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .spawn()
            .context("Failed to open URL via rundll32")?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg("--")
            .arg(url)
            .spawn()
            .context("Failed to execute xdg-open")?;
    }
    Ok(())
}

pub fn open_external_url(url: &str) -> Result<()> {
    validate_external_url(url)?;
    spawn_url_opener(url)
}

/// Removes any leftover `.old` executable left behind by a previous Windows self-update.
pub fn cleanup_old_installer_backup() {
    #[cfg(target_os = "windows")]
    if let Ok(exe) = env::current_exe() {
        let clean = phencord_common::windows_shell::strip_verbatim_prefix(&exe);
        let mut old_name = clean.as_os_str().to_os_string();
        old_name.push(".old");
        let old_path = PathBuf::from(old_name);
        if old_path.is_file() {
            let _ = fs::remove_file(old_path);
        }
    }
}

pub struct SelfUpdateOutcome {
    pub relaunched: bool,
    pub message: String,
    pub detail: String,
}

/// Downloads and SHA-256-verifies the latest Phencord Installer for this platform.
/// On Windows and Linux, atomically swaps and launches the updated installer binary;
/// on macOS, saves and opens the verified `.dmg`.
pub fn self_update_installer() -> Result<SelfUpdateOutcome> {
    let paths = PhencordPaths::resolve()?;
    paths.ensure_dirs()?;
    let cfg = PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default();
    let channel = UpdateChannel::parse(&cfg.updates.channel);
    let rel = check_release(&cfg.updates.github_repo, channel)?;
    let (asset_name, bytes) = download_verified_release_asset(&rel)?;

    #[cfg(target_os = "macos")]
    {
        let dest = paths.cache_dir.join(&asset_name);
        fs::write(&dest, &bytes)
            .with_context(|| format!("Failed to write {}", dest.display()))?;
        let _ = Command::new("open").arg(&dest).spawn();
        Ok(SelfUpdateOutcome {
            relaunched: false,
            message: format!(
                "Downloaded and verified Phencord v{}. Drag the new Phencord Installer to Applications.",
                rel.version
            ),
            detail: dest.display().to_string(),
        })
    }

    #[cfg(target_os = "windows")]
    {
        let cur_exe = phencord_common::windows_shell::strip_verbatim_prefix(
            &env::current_exe().context("Cannot resolve current installer path")?,
        );
        if let Some(dir) = cur_exe.parent() {
            let pid = std::process::id();
            let tmp_path = dir.join(format!(".phencord-update-{pid}.exe"));
            if fs::write(&tmp_path, &bytes).is_ok() {
                let mut old_os = cur_exe.as_os_str().to_os_string();
                old_os.push(".old");
                let old_path = PathBuf::from(old_os);
                let _ = fs::remove_file(&old_path);
                if fs::rename(&cur_exe, &old_path).is_ok() {
                    if fs::rename(&tmp_path, &cur_exe).is_ok() {
                        Command::new(&cur_exe)
                            .spawn()
                            .context("Updated installer saved, but failed to launch it")?;
                        return Ok(SelfUpdateOutcome {
                            relaunched: true,
                            message: format!("Updated installer to v{}.", rel.version),
                            detail: cur_exe.display().to_string(),
                        });
                    }
                    // Roll back original exe name if swap failed.
                    let _ = fs::rename(&old_path, &cur_exe);
                }
                let _ = fs::remove_file(&tmp_path);
            }
        }
        // Fallback when current folder is read-only: save verified exe in cache and launch it.
        let fallback = paths.cache_dir.join(&asset_name);
        fs::write(&fallback, &bytes)
            .with_context(|| format!("Failed to write {}", fallback.display()))?;
        let clean_fb = phencord_common::windows_shell::strip_verbatim_prefix(&fallback);
        Command::new(&clean_fb)
            .spawn()
            .context("Failed to launch updated installer")?;
        Ok(SelfUpdateOutcome {
            relaunched: true,
            message: format!("Updated installer to v{}.", rel.version),
            detail: clean_fb.display().to_string(),
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::PermissionsExt;
        let cur_exe = env::current_exe().context("Cannot resolve current installer path")?;
        if let Some(dir) = cur_exe.parent() {
            let tmp_path = dir.join(format!(".phencord-update-{}", std::process::id()));
            if fs::write(&tmp_path, &bytes).is_ok() {
                let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755));
                if fs::rename(&tmp_path, &cur_exe).is_ok() {
                    Command::new(&cur_exe)
                        .spawn()
                        .context("Updated installer saved, but failed to launch it")?;
                    return Ok(SelfUpdateOutcome {
                        relaunched: true,
                        message: format!("Updated installer to v{}.", rel.version),
                        detail: cur_exe.display().to_string(),
                    });
                }
                let _ = fs::remove_file(&tmp_path);
            }
        }
        let fallback = paths.cache_dir.join(&asset_name);
        fs::write(&fallback, &bytes)
            .with_context(|| format!("Failed to write {}", fallback.display()))?;
        let _ = fs::set_permissions(&fallback, fs::Permissions::from_mode(0o755));
        Command::new(&fallback)
            .spawn()
            .context("Failed to launch updated installer")?;
        Ok(SelfUpdateOutcome {
            relaunched: true,
            message: format!("Updated installer to v{}.", rel.version),
            detail: fallback.display().to_string(),
        })
    }
}

pub fn check_updates_summary() -> Result<serde_json::Value> {
    let paths = PhencordPaths::resolve()?;
    let cfg = PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default();
    let channel = UpdateChannel::parse(&cfg.updates.channel);
    let rel = check_release(&cfg.updates.github_repo, channel)?;
    let has_update = is_update_available(
        CURRENT_VERSION,
        BUILD_COMMIT,
        BUILD_CHANNEL,
        channel,
        &rel,
    );
    Ok(serde_json::json!({
        "current": CURRENT_VERSION,
        "channel": channel.as_str(),
        "latest": rel.version,
        "has_update": has_update,
        "url": rel.html_url,
        "can_self_update": rel.platform_asset_url.is_some() && rel.checksums_url.is_some(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "phencord-installer-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn open_external_url_rejects_dangerous_schemes_and_metacharacters() {
        assert!(validate_external_url("https://github.com/phencord/phencord").is_ok());
        assert!(validate_external_url("https://github.com/phencord/phencord/releases/tag/v0.1.0").is_ok());
        assert!(validate_external_url("https://discord.com:443/app").is_ok());

        let rejected = [
            "",
            "http://example.com",
            "http://127.0.0.1:37912",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "-a/Applications/Calculator.app",
            "--help",
            "https://example.com/a&calc.exe",
            "https://example.com/a|calc.exe",
            "https://example.com/a^calc.exe",
            "https://example.com/%COMSPEC%",
            "https://example.com/\"evil\"",
            "https://example.com/'evil'",
            "https://example.com/`whoami`",
            "https://example.com/a b",
            "https://example.com/a\nb",
            "https://example.com/a\r\nb",
            "https://example.com/a\0b",
            "https://user@example.com/",
            "https://example.com/a;rm",
            "https://example.com/a>out",
            "https://example.com/$HOME",
        ];

        for bad in rejected {
            assert!(
                open_external_url(bad).is_err(),
                "expected open_external_url({bad:?}) to be rejected"
            );
        }
    }

    #[test]
    fn validate_phoenix_target_rejects_arbitrary_binaries() {
        let root = temp_dir("validate-target");

        // Arbitrary shell script / binary must be rejected.
        let arbitrary = root.join("evil.sh");
        fs::write(&arbitrary, "#!/bin/sh\necho pwn\n").unwrap();
        assert!(validate_phoenix_target(&arbitrary).is_err());
        assert!(launch_phencord(&arbitrary, false).is_err());

        #[cfg(unix)]
        {
            assert!(validate_phoenix_target(Path::new("/bin/sh")).is_err());
            assert!(launch_phencord(Path::new("/bin/sh"), false).is_err());
        }

        // Fake bundle containing a shell script instead of native binary must be rejected.
        #[cfg(target_os = "macos")]
        {
            let fake_app = root.join("Discord Development.app");
            let macos = fake_app.join("Contents/MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::write(fake_app.join("Contents/Info.plist"), "<plist/>").unwrap();
            fs::write(macos.join("Discord Development"), "#!/bin/sh\necho pwn\n").unwrap();
            assert!(validate_phoenix_target(&fake_app).is_err());

            // Symlink inside bundle pointing to /bin/sh must be rejected.
            fs::remove_file(macos.join("Discord Development")).unwrap();
            std::os::unix::fs::symlink("/bin/sh", macos.join("Discord Development")).unwrap();
            assert!(validate_phoenix_target(&fake_app).is_err());

            // Valid synthetic Mach-O 64 bundle passes validation.
            fs::remove_file(macos.join("Discord Development")).unwrap();
            let mut macho = vec![0u8; 64];
            macho[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
            fs::write(macos.join("Discord Development"), &macho).unwrap();
            let valid = validate_phoenix_target(&fake_app).unwrap();
            assert_eq!(valid.macos_bundle, fs::canonicalize(&fake_app).unwrap());

            // Non-Discord .app bundle with Mach-O binary must still be rejected.
            let calc_app = root.join("Calculator.app");
            let calc_macos = calc_app.join("Contents/MacOS");
            fs::create_dir_all(&calc_macos).unwrap();
            fs::write(calc_app.join("Contents/Info.plist"), "<plist/>").unwrap();
            fs::write(calc_macos.join("Discord"), &macho).unwrap();
            assert!(validate_phoenix_target(&calc_app).is_err());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn materialize_payload_file_is_atomic_idempotent_and_self_healing() {
        let root = temp_dir("payload");
        let bin_dir = root.join("bin");

        let v1 = b"phencord-test-payload-v1";
        let path = materialize_payload_file(&bin_dir, "phencord-test.bin", v1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), v1);

        // Second call with identical payload succeeds and preserves content.
        let path2 = materialize_payload_file(&bin_dir, "phencord-test.bin", v1).unwrap();
        assert_eq!(path2, path);
        assert_eq!(fs::read(&path2).unwrap(), v1);

        // Updated payload atomically replaces the old file.
        let v2 = b"phencord-test-payload-v2-updated";
        let path3 = materialize_payload_file(&bin_dir, "phencord-test.bin", v2).unwrap();
        assert_eq!(fs::read(&path3).unwrap(), v2);

        let _ = fs::remove_dir_all(&root);
    }
}
