//! Native OS file pickers, external path/URL opener, and Discord relaunch helpers.

use std::path::PathBuf;
use std::process::Command;

use super::net_backup::sanitize_dialog_filename;

pub(super) fn native_save_json_dialog(default_name: &str) -> Option<PathBuf> {
    let safe_name = sanitize_dialog_filename(default_name);
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose file name with prompt \"Export Phencord Settings\" default name \"{safe_name}\")"
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.SaveFileDialog; $d.Filter = 'JSON (*.json)|*.json'; $d.FileName = '{safe_name}'; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}"
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                &format!("--filename={safe_name}"),
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

pub(super) fn native_open_json_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = "POSIX path of (choose file with prompt \"Import Phencord Settings\" of type {\"public.json\"})";
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'JSON (*.json)|*.json'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--file-filter=*.json"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

pub(super) fn native_open_image_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = "POSIX path of (choose file with prompt \"Choose Background Wallpaper\" of type {\"public.image\"})";
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'Images (*.png;*.jpg;*.jpeg;*.webp)|*.png;*.jpg;*.jpeg;*.webp'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--file-filter=*.png *.jpg *.jpeg *.webp"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

pub(super) fn relaunch_discord() {
    #[cfg(target_os = "macos")]
    {
        let app_path = std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.ancestors()
                    .find(|a| a.extension().and_then(|e| e.to_str()) == Some("app"))
                    .map(std::path::Path::to_path_buf)
            })
            .unwrap_or_else(|| PathBuf::from("/Applications/Discord Development.app"));
        let _ = Command::new("/bin/sh")
            .args([
                "-c",
                "sleep 0.7 && open -n \"$1\"",
                "phencord-relaunch",
                &app_path.to_string_lossy(),
            ])
            .spawn();
        std::process::exit(0);
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(exe) = std::env::current_exe() {
            let clean = phencord_common::windows_shell::strip_verbatim_prefix(&exe);
            let _ = Command::new(clean).spawn();
            std::process::exit(0);
        }
    }
}

pub(super) fn open_path_or_url(target: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").args(["--", target]).spawn();
    #[cfg(target_os = "windows")]
    {
        if target.starts_with("https://") || target.starts_with("http://") {
            let _ = Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", target])
                .spawn();
        } else {
            let _ = Command::new("explorer.exe").arg(target).spawn();
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").args(["--", target]).spawn();
}
