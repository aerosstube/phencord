use std::{
   fs,
   io::ErrorKind,
   path::{
      Path,
      PathBuf,
   },
   process::Command,
};

#[cfg(target_os = "macos")] use anyhow::bail;
use anyhow::{
   Context,
   Result,
};
use phencord_common::{
   PhencordConfig,
   PhencordPaths,
};
use phencord_processes as processes;
use phencord_sigscan::{
   Arch,
   BinaryFormat,
   BinaryImage,
   ScanReport,
   locate_all,
   patcher,
   prewarm_executable,
   prewarm_sig_cache,
   read_sig_cache,
   resolve_scan_executable,
};
#[cfg(target_os = "windows")]
use phencord_updater::CURRENT_VERSION;
use phencord_updater::{
   current_discord_arch,
   current_discord_platform,
   download_and_install_phoenix_with_progress,
   fetch_phoenix_manifest,
};

use super::{
   ScanSummary,
   launcher_name,
   loader_name,
   payload::resolve_bundled_binary,
   target::{
      find_all_phoenix_installs,
      validate_phoenix_target,
   },
   wasm_payload::sync_bundled_wasm_plugins,
};

/// What the scanner finds in this Discord, from the cache when it has looked at
/// it before.
fn scan_report(app_path: &Path) -> Result<ScanReport> {
   let target = validate_phoenix_target(app_path)?;
   let scan_exe = resolve_scan_executable(&target.canon_exe);
   let bytes =
      fs::read(&scan_exe).with_context(|| format!("Failed to read {}", scan_exe.display()))?;
   let img = BinaryImage::from_bytes(&bytes)?;
   let paths = PhencordPaths::resolve()?;
   if let Some(known) = read_sig_cache(&paths.sig_cache_path(&img.sig_cache_key()), &img) {
      return Ok(known);
   }
   let report = locate_all(&img);
   prewarm_sig_cache(&paths, &img, &report);
   Ok(report)
}

/// Without these three Discord starts, but Phencord cannot show its pages. In
/// Discord for Windows and Linux on ARM it never has any.
pub(super) fn fits(report: &ScanReport) -> bool {
   let has_pages = report.settings.is_ok() && report.gpui.is_ok();
   let never_has = report.arch == Arch::Arm64 && report.format != BinaryFormat::MachO;
   report.access_gate.is_ok() && (has_pages || never_has)
}

/// Looks whether this Phencord can work in this Discord. A new Discord moves
/// things around, and Phencord finds them only when it was made for that build.
pub fn scan_phoenix_binary(app_path: &Path) -> Result<ScanSummary> {
   let r = scan_report(app_path)?;
   let fits = fits(&r);
   let access = r
      .access_gate
      .map(|g| format!("{} evaluator(s)", g.evaluator_rvas.len()));
   let settings = r
      .settings
      .map(|s| format!("{} refs", s.desktop_phoenix_rvas.len()));
   let themes = r.mana_theme.and_then(|m| {
      match m.semantic_get_mut_rva {
         Some(rva) => {
            Ok(format!(
               "get_mut={rva:#x}, {} refs",
               m.mana_theme_ref_rvas.len()
            ))
         },
         None => Err("get_mut not found".to_owned()),
      }
   });
   let gateway = r.gateway.map(|g| {
      format!(
         "{} adopt, {} dispatch",
         g.socket_adopt_rvas.len(),
         g.dispatch_observer_rvas.len()
      )
   });

   let pages = r.gpui.map(|_| "all".to_owned());

   let mut detail = format!(
      "program:  {:?} / {:?}, {} functions",
      r.format, r.arch, r.function_count
   );
   for (name, part) in [
      ("access:  ", access),
      ("settings:", settings),
      ("pages:   ", pages),
      ("themes:  ", themes),
      ("gateway: ", gateway),
   ] {
      let (word, text) = match &part {
         Ok(text) => ("found", text),
         Err(text) => ("missing", text),
      };
      detail.push_str(&format!("\n{name} {word}, {text}"));
   }
   let starts = patcher::is_startable(&validate_phoenix_target(app_path)?.canon_exe);
   Ok(ScanSummary {
      fits,
      starts,
      detail,
   })
}

/// Closes this Discord Phoenix and says whether it was open. `on_open` is
/// called before the closing.
pub fn close_discord(app_path: &Path, on_open: impl FnOnce()) -> Result<bool> {
   processes::close_discord(&validate_phoenix_target(app_path)?.canon_exe, on_open)
}

/// Closes every Discord Phoenix the installer knows. A new copy may replace it,
/// and could not start next to it. `on_open` gets each one that was open.
fn close_every_discord(mut on_open: impl FnMut(&Path)) -> Result<()> {
   for install in find_all_phoenix_installs(None) {
      let path = PathBuf::from(install.path);
      close_discord(&path, || on_open(&path))?;
   }
   Ok(())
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

/// Scans the executable now, so that the first Discord start after the install
/// finds the signatures in the cache instead of scanning before its window
/// opens. An executable that cannot be scanned here is left to that start.
pub(super) fn prewarm_signatures(paths: &PhencordPaths, exe: &Path) -> bool {
   prewarm_executable(paths, exe)
}

pub fn install_phencord(phoenix_app: &Path, repair: bool) -> Result<String> {
   let target = validate_phoenix_target(phoenix_app)?;
   let paths = ensure_starter_home()?;
   if repair && paths.cache_dir.exists() {
      let _ = fs::remove_dir_all(&paths.cache_dir);
      let _ = fs::create_dir_all(&paths.cache_dir);
   }
   let _ = sync_bundled_wasm_plugins(&paths, repair)?;
   let loader = resolve_bundled_binary(loader_name())
      .context("Phencord loader library was not found next to the installer")?;
   // Before patching: on Linux the patch puts a script in place of the
   // executable (`prewarm_executable` follows `<exe>.phencord-orig` on Repair).
   prewarm_signatures(&paths, &target.canon_exe);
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

pub(super) fn cleanup_managed_dirs(paths: &PhencordPaths) -> Result<()> {
   let remove = |dir: &Path| {
      match fs::remove_dir_all(dir) {
         Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("failed to remove {}", dir.display()))
         },
         _ => Ok(()),
      }
   };
   // What is in the way of one does not keep the others.
   let plugins = phencord_updater::remove_builtin_plugins(paths).map(drop);
   let shadow = remove(&paths.shadow_dir);
   let cache = remove(&paths.cache_dir);
   plugins.and(shadow).and(cache)
}

/// Discord comes first. When Phencord cannot be taken out of it, it needs its
/// files. Files that stay afterwards do no harm, so they are only told.
pub(super) fn uninstall_with(
   unpatch: impl FnOnce() -> Result<String>,
   paths: Option<&PhencordPaths>,
) -> Result<String> {
   let mut msg = unpatch()?;
   if let Some(Err(e)) = paths.map(cleanup_managed_dirs) {
      msg.push_str(&format!(" (some files of Phencord are still there: {e:#})"));
   }
   Ok(msg)
}

pub fn uninstall_phencord(phoenix_app: &Path) -> Result<String> {
   let target = validate_phoenix_target(phoenix_app)?;
   let unpatch = || -> Result<String> {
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
   };
   uninstall_with(unpatch, PhencordPaths::resolve().ok().as_ref())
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

/// Downloads the newest Discord Phoenix and returns where it is now.
/// `on_progress` gets its version, the bytes so far and all bytes. Discord can
/// stay open for all of the download, `on_open` gets it when it is closed.
pub fn download_official_phoenix(
   mut on_progress: impl FnMut(&str, u64, Option<u64>),
   on_open: impl FnMut(&Path),
) -> Result<PathBuf> {
   let paths = PhencordPaths::resolve()?;
   paths.ensure_dirs()?;
   let plat = current_discord_platform();
   let arch = current_discord_arch();
   let manifest = fetch_phoenix_manifest(plat, arch)?;
   let managed = paths.root.join("phoenix");
   download_and_install_phoenix_with_progress(
      &manifest,
      &managed,
      |done, total| on_progress(&manifest.version, done, total),
      || close_every_discord(on_open),
   )
}
