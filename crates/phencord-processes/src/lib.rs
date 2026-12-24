//! Closes a Discord Phoenix that is open. Windows locks the files of a running
//! program, and on every system Phencord gets into Discord or out of it only
//! with a start.
//!
//! The installer and the launcher use this. The library inside Discord must not
//! depend on it, or it would bring `sysinfo` into Discord.
#![forbid(unsafe_code)]

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

use anyhow::{
   Context,
   Result,
   bail,
};
use phencord_common::PhencordPaths;
#[cfg(windows)] use sysinfo::Pid;
use sysinfo::{
   Process,
   ProcessRefreshKind,
   ProcessStatus,
   ProcessesToUpdate,
   Signal,
   System,
   UpdateKind,
};

/// First Discord is asked to go, then it is ended.
const ATTEMPTS: [(Signal, Duration); 2] = [
   (Signal::Term, Duration::from_secs(3)),
   (Signal::Kill, Duration::from_secs(7)),
];

/// The bundle or the folder with all programs of this Discord.
fn home_of(exe: &Path) -> Option<&Path> {
   let bundle =
      |dir: &&Path| cfg!(target_os = "macos") && dir.extension().is_some_and(|e| e == "app");
   exe.ancestors().find(bundle).or_else(|| exe.parent())
}

/// `home` can hold other programs too when somebody unpacked Discord into a
/// folder of their own, so the name counts as well.
fn belongs_to(exe: &Path, home: &Path) -> bool {
   let named_discord = exe
      .file_name()
      .is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with("discord"));
   named_discord && fs::canonicalize(exe).is_ok_and(|exe| exe.starts_with(home))
}

fn running<'a>(system: &'a mut System, homes: &[PathBuf]) -> Vec<&'a Process> {
   system.refresh_processes_specifics(
      ProcessesToUpdate::All,
      true,
      ProcessRefreshKind::nothing()
         .with_exe(UpdateKind::Always)
         .without_tasks(),
   );
   system
      .processes()
      .values()
      // Has ended, only the program that started it has not asked how.
      .filter(|process| process.status() != ProcessStatus::Zombie)
      .filter(|process| {
         process
            .exe()
            .is_some_and(|exe| homes.iter().any(|home| belongs_to(exe, home)))
      })
      .collect()
}

/// Windows has no signal that asks. `sysinfo` would start the first
/// `taskkill.exe` it meets, and it looks beside this program before it looks
/// into Windows. An installer lies among the downloads.
#[cfg(windows)]
fn end(pid: Pid) {
   use std::{
      os::windows::process::CommandExt,
      process::{
         Command,
         Stdio,
      },
   };
   const CREATE_NO_WINDOW: u32 = 0x0800_0000;

   let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
   let _ = Command::new(Path::new(&windows).join(r"System32\taskkill.exe"))
      .args(["/F", "/PID", &pid.to_string()])
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .creation_flags(CREATE_NO_WINDOW)
      .status();
}

/// Where the programs of this Discord are. On a Mac `phencord run` starts a
/// copy of the app out of `shadow`.
fn homes_of(exe: &Path, shadow: Option<&Path>) -> Result<Vec<PathBuf>> {
   let exe = fs::canonicalize(exe).with_context(|| format!("{} is not there", exe.display()))?;
   let mut homes = vec![
      home_of(&exe)
         .context("Discord has no folder")?
         .to_path_buf(),
   ];
   homes.extend(shadow.and_then(|dir| fs::canonicalize(dir).ok()));
   Ok(homes)
}

/// Closes the Discord with this executable and says whether it was open.
/// `on_open` is called before the closing.
pub fn close_discord(exe: &Path, on_open: impl FnOnce()) -> Result<bool> {
   let shadow = PhencordPaths::resolve().ok().map(|paths| paths.shadow_dir);
   close_all_in(&homes_of(exe, shadow.as_deref())?, on_open)
}

fn close_all_in(homes: &[PathBuf], on_open: impl FnOnce()) -> Result<bool> {
   let mut system = System::new().context("the running programs cannot be listed")?;
   if running(&mut system, homes).is_empty() {
      return Ok(false);
   }
   on_open();
   for (signal, patience) in ATTEMPTS {
      for process in running(&mut system, homes) {
         #[cfg(windows)]
         {
            let _ = signal;
            end(process.pid());
         }
         #[cfg(not(windows))]
         process.kill_with(signal);
      }
      let until = Instant::now() + patience;
      while Instant::now() < until {
         thread::sleep(Duration::from_millis(100));
         if running(&mut system, homes).is_empty() {
            return Ok(true);
         }
      }
   }
   bail!("Discord does not close (close Discord Phoenix first)")
}

#[cfg(test)]
#[path = "../../phencord-common/src/test_dir.rs"]
mod test_dir;

#[cfg(test)]
mod tests {
   use std::{
      collections::BTreeMap,
      env,
      process::{
         Child,
         Command,
         Stdio,
      },
   };

   use super::*;
   use crate::test_dir::TestDir;

   const STAND_IN: &str = "PHENCORD_TEST_STAND_IN";

   /// Does nothing on its own. Copies of this program run it with the variable
   /// set and stand in for an open Discord.
   #[test]
   fn stand_in_for_discord() {
      if env::var_os(STAND_IN).is_some() {
         thread::sleep(Duration::from_secs(60));
      }
   }

   fn open(exe: &Path) -> Child {
      fs::create_dir_all(exe.parent().unwrap()).unwrap();
      fs::copy(env::current_exe().unwrap(), exe).unwrap();
      let child = Command::new(exe)
         .args(["--exact", "tests::stand_in_for_discord"])
         .env(STAND_IN, "1")
         .stdout(Stdio::null())
         .spawn()
         .unwrap();
      thread::sleep(Duration::from_millis(300));
      child
   }

   #[test]
   fn only_the_programs_of_this_discord_are_closed() {
      let dir = TestDir::new("close");
      let root = dir.path();
      let (exe, helper) = if cfg!(target_os = "macos") {
         (
            "Discord Development.app/Contents/MacOS/Discord Development",
            "Discord Development.app/Contents/Frameworks/Discord Development Helper.app/Contents/\
             MacOS/Discord Development Helper",
         )
      } else {
         ("DiscordDevelopment.exe", "discord_media.exe")
      };
      let this = root.join("this").join(exe);
      let shadow = root.join("shadow");
      let told = std::cell::Cell::new(0);
      let close = || {
         let homes = homes_of(&this, Some(&shadow)).unwrap();
         close_all_in(&homes, || told.set(told.get() + 1)).unwrap()
      };

      let mut other_discord = open(&root.join("other").join(exe));
      let mut neighbour = open(&this.with_file_name("notes.exe"));
      fs::write(&this, b"").unwrap();
      assert!(!close(), "this Discord is not open");
      assert_eq!(told.get(), 0);

      let mut discord = open(&this);
      let mut helper = open(&root.join("this").join(helper));
      let mut copy = open(&shadow.join(exe));
      // Outside Windows the file of an open Discord may have been replaced.
      #[cfg(unix)]
      {
         fs::remove_file(&this).unwrap();
         fs::write(&this, b"new").unwrap();
      }
      assert!(close());
      assert_eq!(told.get(), 1);
      for child in [&mut discord, &mut helper, &mut copy] {
         assert!(!child.wait().unwrap().success());
      }
      // Windows lets go of the file only when the program is gone.
      fs::write(&this, b"new").unwrap();

      for child in [&mut other_discord, &mut neighbour] {
         let still_open = child.try_wait().unwrap().is_none();
         child.kill().unwrap();
         child.wait().unwrap();
         assert!(still_open);
      }
   }

   /// `cargo tree` cannot tell this. The scripts build all of Phencord with one
   /// command, and then every crate gets the features any of them asks for.
   #[test]
   fn the_library_inside_discord_does_not_list_programs() {
      let lock = include_str!("../../../Cargo.lock");
      let mut needs = BTreeMap::<&str, Vec<&str>>::new();
      for package in lock.split("[[package]]").skip(1) {
         // `name = "a"` comes first, ` "b",` or ` "b 1.0.0",` are what it
         // needs.
         let mut names = package.lines().filter_map(|line| {
            let line = line.strip_prefix("name = ").or(line.strip_prefix(' '))?;
            line.trim_matches(['"', ',']).split(' ').next()
         });
         let name = names.next().unwrap();
         needs.entry(name).or_default().extend(names);
      }
      let mut inside = vec!["phencord-loader"];
      let mut at = 0;
      while let Some(name) = inside.get(at) {
         let new: Vec<&str> = needs[name]
            .iter()
            .filter(|name| !inside.contains(name))
            .copied()
            .collect();
         inside.extend(new);
         at += 1;
      }
      assert!(inside.contains(&"phencord-common"));
      for unwanted in ["phencord-processes", "sysinfo"] {
         assert!(!inside.contains(&unwanted), "{unwanted} is inside Discord");
      }
   }

   /// Windows looks for a program beside the one that calls it first.
   #[cfg(windows)]
   #[test]
   fn a_taskkill_from_the_downloads_is_not_called() {
      let dir = TestDir::new("downloads");
      let installer = dir.path().join("installer.exe");
      fs::copy(env::current_exe().unwrap(), &installer).unwrap();
      fs::write(dir.path().join("taskkill.exe"), b"").unwrap();
      let test = "tests::only_the_programs_of_this_discord_are_closed";
      let closed = Command::new(installer).args(["--exact", test]).status();
      assert!(closed.unwrap().success());
   }
}
