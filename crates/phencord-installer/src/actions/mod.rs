#[cfg(target_os = "macos")] mod macos_self_update;
mod ops;
mod payload;
mod target;
#[cfg(test)] mod tests;
mod update;
mod wasm_payload;

pub use ops::{
   close_discord,
   close_every_discord,
   download_official_phoenix,
   install_phencord,
   launch_phencord,
   scan_phoenix_binary,
   uninstall_phencord,
};
use serde::Serialize;
pub use target::collect_snapshot;
pub use update::{
   check_updates_summary,
   cleanup_old_installer_backup,
   open_external_url,
   self_update_installer,
};

/// What a Discord Phoenix already has, compared with this installer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstalledBuild {
   None,
   Older,
   Current,
   Newer,
}

#[derive(Clone, Debug, Serialize)]
pub struct DetectedInstall {
   pub label:            String,
   pub path:             String,
   pub phencord:         InstalledBuild,
   pub phencord_version: Option<String>,
   /// Says what is missing from an installed Phencord, for the person.
   pub trouble:          Option<String>,
   pub is_managed:       bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnvSnapshot {
   pub version:       String,
   pub os:            String,
   pub arch:          String,
   pub phencord_home: String,
   /// Phencord has been installed here at some time.
   pub was_here:      bool,
   pub installs:      Vec<DetectedInstall>,
   /// Path of the install the page should work on, out of `installs`.
   pub chosen:        Option<String>,
   /// Shows how a path looks on this system.
   pub path_example:  String,
   pub has_loader:    bool,
}

#[derive(Clone, Debug)]
pub struct ScanSummary {
   pub fits:   bool,
   /// The system does not refuse to start it.
   pub starts: bool,
   /// One line for each part of Discord that Phencord has to find.
   pub detail: String,
}

pub(super) fn loader_name() -> &'static str {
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

pub(super) fn launcher_name() -> &'static str {
   if cfg!(windows) {
      "phencord.exe"
   } else {
      "phencord"
   }
}
