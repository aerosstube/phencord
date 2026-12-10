#[cfg(not(target_os = "macos"))]
use std::env;
use std::fs;
#[cfg(target_os = "windows")]
use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};
use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_updater::{
    check_release, download_verified_release_asset, is_update_available, UpdateChannel,
    BUILD_CHANNEL, BUILD_COMMIT, CURRENT_VERSION,
};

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
