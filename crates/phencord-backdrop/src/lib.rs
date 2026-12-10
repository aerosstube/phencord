//! Cross-platform event-driven custom wallpaper backdrop engine for Discord Phoenix.
//!
//! Draws only when the wallpaper, settings, or window bounds change (~0% CPU and GPU in idle).

#[forbid(unsafe_code)]
pub mod picture;
#[cfg(any(target_os = "windows", test))]
#[forbid(unsafe_code)]
pub(crate) mod render_cpu;
pub mod toast;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
#[forbid(unsafe_code)]
mod linux;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use anyhow::Result;
use phencord_common::{BackdropConfig, PhencordPaths};

pub use picture::DecodedImage;

static BACKDROP_DRAWN: AtomicBool = AtomicBool::new(false);
static ON_DRAWN_CHANGED: OnceLock<fn(bool)> = OnceLock::new();

/// Registers a callback invoked whenever the OS backdrop transitions between drawn and not-drawn.
pub fn set_drawn_callback(cb: fn(bool)) {
    let _ = ON_DRAWN_CHANGED.set(cb);
}

/// Returns true only after the OS backdrop backend has successfully presented a frame
/// behind Discord's GPUI layer.
pub fn is_drawn() -> bool {
    BACKDROP_DRAWN.load(Ordering::Acquire)
}

pub(crate) fn set_drawn(v: bool) {
    let prev = BACKDROP_DRAWN.swap(v, Ordering::AcqRel);
    if prev != v {
        if let Some(&cb) = ON_DRAWN_CHANGED.get() {
            cb(v);
        }
    }
}

/// Applies or updates the wallpaper backdrop configuration.
/// Safe to call repeatedly on hot-reload; does nothing expensive when unchanged.
pub fn apply(paths: &PhencordPaths, cfg: &BackdropConfig) -> Result<()> {
    if !cfg.enabled {
        set_drawn(false);
        #[cfg(target_os = "macos")]
        macos::disable();
        #[cfg(target_os = "windows")]
        windows::disable();
        #[cfg(all(unix, not(target_os = "macos")))]
        linux::disable();
        return Ok(());
    }

    let img_path = match cfg.image.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
                anyhow::bail!("disallowed UNC backdrop path: {raw}");
            }
            let p = std::path::Path::new(trimmed);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                paths
                    .resolve_contained(trimmed)
                    .ok_or_else(|| anyhow::anyhow!("disallowed backdrop path: {raw}"))?
            }
        }
        _ => {
            set_drawn(false);
            return Ok(());
        }
    };

    let meta = std::fs::metadata(&img_path)
        .map_err(|e| anyhow::anyhow!("backdrop image not found: {} ({e})", img_path.display()))?;
    if !meta.is_file() {
        anyhow::bail!(
            "backdrop path is not a regular file: {}",
            img_path.display()
        );
    }

    let decoded = picture::load_picture(&img_path)?;
    log::info!(
        "backdrop: decoded {} ({}x{}, {:.1} MiB RGBA)",
        img_path.display(),
        decoded.width,
        decoded.height,
        decoded.rgba.len() as f64 / (1024.0 * 1024.0)
    );

    #[cfg(target_os = "macos")]
    {
        macos::update(decoded, cfg.clone())?;
    }
    #[cfg(target_os = "windows")]
    {
        windows::update(decoded, cfg.clone())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::update(decoded, cfg.clone())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unc_and_directory_paths() {
        let tmp = std::env::temp_dir().join(format!("phencord-bd-lib-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());

        let mut cfg = BackdropConfig {
            enabled: true,
            image: Some(r"\\server\share\wall.png".to_owned()),
            ..Default::default()
        };
        assert!(apply(&paths, &cfg).is_err());

        cfg.image = Some("//server/share/wall.png".to_owned());
        assert!(apply(&paths, &cfg).is_err());

        // Directory is not a regular file.
        cfg.image = Some(tmp.to_string_lossy().into_owned());
        assert!(apply(&paths, &cfg).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn drawn_callback_fires_on_state_transitions() {
        use std::sync::atomic::AtomicUsize;

        static EVENTS: AtomicUsize = AtomicUsize::new(0);
        fn on_change(_drawn: bool) {
            EVENTS.fetch_add(1, Ordering::AcqRel);
        }

        set_drawn(false);
        set_drawn_callback(on_change);
        let before = EVENTS.load(Ordering::Acquire);
        set_drawn(false);
        assert_eq!(EVENTS.load(Ordering::Acquire), before);
        set_drawn(true);
        assert!(is_drawn());
        assert_eq!(EVENTS.load(Ordering::Acquire), before + 1);
        set_drawn(true);
        assert_eq!(EVENTS.load(Ordering::Acquire), before + 1);
        set_drawn(false);
        assert!(!is_drawn());
        assert_eq!(EVENTS.load(Ordering::Acquire), before + 2);
    }
}
