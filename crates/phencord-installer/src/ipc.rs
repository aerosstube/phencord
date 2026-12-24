use std::{
   path::{
      Path,
      PathBuf,
   },
   sync::atomic::{
      AtomicBool,
      Ordering,
   },
};

use anyhow::{
   Error,
   Result,
};
use serde::Deserialize;
use serde_json::{
   Value,
   json,
};
use tao::event_loop::EventLoopProxy;

use crate::{
   UiEvent,
   actions::{
      self,
      EnvSnapshot,
      InstalledBuild,
   },
};

static MUTATION_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub(crate) struct InFlightGuard;

impl InFlightGuard {
   pub(crate) fn try_acquire() -> Option<Self> {
      MUTATION_IN_FLIGHT
         .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
         .ok()
         .map(|_| Self)
   }
}

impl Drop for InFlightGuard {
   fn drop(&mut self) {
      MUTATION_IN_FLIGHT.store(false, Ordering::SeqCst);
   }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum IpcCommand {
   /// Says what is installed. `path` adds a Discord Phoenix the program did not
   /// find on its own.
   Init {
      #[serde(default)]
      path: Option<String>,
   },
   /// Downloads Discord Phoenix and installs Phencord into it.
   Setup,
   Install {
      path:   String,
      repair: bool,
   },
   Uninstall {
      path: String,
   },
   Launch {
      path: String,
      safe: bool,
   },
   CheckUpdate,
   SelfUpdate,
   OpenUrl {
      url: String,
   },
   Quit,
}

impl IpcCommand {
   /// Commands the page waits for. They run one at a time, and each of them
   /// ends with the event `idle`.
   pub(crate) fn requires_in_flight_guard(&self) -> bool {
      match self {
         Self::Init { path } => path.is_some(),
         Self::Setup
         | Self::Install { .. }
         | Self::Uninstall { .. }
         | Self::Launch { .. }
         | Self::SelfUpdate => true,
         Self::CheckUpdate | Self::OpenUrl { .. } | Self::Quit => false,
      }
   }
}

pub(crate) fn is_mutation_in_flight() -> bool {
   MUTATION_IN_FLIGHT.load(Ordering::SeqCst)
}

pub(crate) fn notify_busy_cannot_quit(proxy: &EventLoopProxy<UiEvent>) {
   Page(proxy.clone()).send(json!({ "type": "wait" }));
}

/// The parts of the way, the page shows them differently.
const STEP_PHOENIX: &str = "phoenix";
const STEP_PHENCORD: &str = "phencord";
const STEP_START: &str = "start";

const REMOVED: &str = "removed";

/// macOS asks this while `codesign` runs, and it calls the key like that
/// whatever its name is.
const SIGNING_NOTE: &str = if cfg!(target_os = "macos") {
   "macOS may ask whether codesign can use the key privateKey. Phencord made it on this Mac to sign \
    the changed Discord. Enter your Mac password and click Always Allow."
} else {
   ""
};

/// The Discord to scan, when it has the Phencord of this installer. Another
/// build knows other Discords, and a newer one would have to scan again after
/// this installer.
pub(crate) fn to_look_at(snap: &EnvSnapshot) -> Option<String> {
   let chosen = snap.chosen.as_ref()?;
   let install = snap.installs.iter().find(|i| &i.path == chosen)?;
   (install.phencord == InstalledBuild::Current).then(|| chosen.clone())
}

#[derive(Clone)]
struct Page(EventLoopProxy<UiEvent>);

impl Page {
   fn send(&self, event: Value) {
      let _ = self.0.send_event(UiEvent::EvalJson(event.to_string()));
   }

   fn snapshot(&self, chosen: Option<&Path>) {
      match actions::collect_snapshot(chosen) {
         Ok(snap) => {
            let look_at = to_look_at(&snap);
            self.send(json!({ "type": "snapshot", "data": snap }));
            // Takes a moment for a Discord that is new here, so it comes after.
            if let Some(path) = look_at {
               if let Ok(found) = actions::scan_phoenix_binary(Path::new(&path)) {
                  self.send(json!({
                      "type": "knows_discord",
                      "path": path,
                      "known": found.fits,
                      "starts": found.starts,
                      "detail": found.detail,
                  }));
               }
            }
         },
         Err(e) => self.send(failure("This Discord cannot be used", "", &e)),
      }
   }

   fn work(&self, step: &str, label: &str, note: &str) {
      self.send(json!({ "type": "work", "step": step, "label": label, "note": note }));
   }

   fn finished(&self, what: &str, message: &str) {
      self.send(json!({ "type": "finished", "what": what, "message": message }));
   }

   /// `hint` says what to do. Without one the page shows the error itself.
   fn failed(&self, title: &str, hint: &str, error: &Error) {
      self.send(failure(title, hint, error));
   }

   fn closing(&self, step: &str) {
      self.work(step, "Closing Discord", "");
   }

   /// Says whether Discord starts.
   fn start(&self, path: &Path, safe: bool) -> bool {
      self.work(STEP_START, "Starting Discord", "");
      match actions::launch_phencord(path, safe) {
         Ok(detail) => {
            self.finished("started", &detail);
            true
         },
         Err(e) => {
            self.failed("Discord did not start", "", &e);
            false
         },
      }
   }

   /// Closes Discord, changes it and starts it again when it was open.
   fn change(
      &self,
      path: &Path,
      mut was_open: bool,
      news: &str,
      trouble: &str,
      change: impl FnOnce() -> Result<String>,
   ) {
      let closed = actions::close_discord(path, || {
         was_open = true;
         self.closing(STEP_START);
      });
      match closed.and_then(|_| change()) {
         Ok(detail) => {
            self.snapshot(Some(path));
            // A start has its own news, only a removal is worth more.
            if !was_open || (self.start(path, false) && news == REMOVED) {
               self.finished(news, &detail);
            }
         },
         Err(e) => {
            if was_open {
               self.start(path, false);
            }
            self.failed(trouble, "", &e);
         },
      }
   }

   fn install(&self, path: &Path, repair: bool, was_open: bool) {
      let trouble = "Phencord could not be installed";
      self.change(path, was_open, "installed", trouble, || {
         let label = if repair {
            "Installing Phencord again"
         } else {
            "Installing Phencord"
         };
         self.work(STEP_PHENCORD, label, SIGNING_NOTE);
         actions::install_phencord(path, repair)
      });
   }

   fn uninstall(&self, path: &Path) {
      let trouble = "Phencord could not be removed";
      self.change(path, false, REMOVED, trouble, || {
         self.work("", "Removing Phencord", SIGNING_NOTE);
         actions::uninstall_phencord(path)
      });
   }

   fn setup(&self) {
      self.work(STEP_PHOENIX, "Asking Discord for the newest Phoenix", "");
      let mut shown = None;
      let mut open = None;
      let downloaded = actions::download_official_phoenix(
         |version, done, total| {
            if let Some(event) = download_event(version, done, total, &mut shown) {
               self.send(event);
            }
         },
         |path| {
            open = Some(path.to_path_buf());
            self.closing(STEP_PHOENIX);
         },
      );
      match downloaded {
         Ok(path) => {
            self.snapshot(Some(&path));
            self.install(&path, false, open.is_some());
         },
         Err(e) => {
            if let Some(path) = open {
               self.start(&path, false);
            }
            self.failed(
               "Discord Phoenix could not be downloaded",
               "Check your internet connection and the free space on your disk, then try again.",
               &e,
            );
         },
      }
   }
}

/// Lets go of the guard and tells the page, also when a command panics.
struct EndOfWork {
   guard: Option<InFlightGuard>,
   page:  Page,
}

impl Drop for EndOfWork {
   fn drop(&mut self) {
      if self.guard.take().is_some() {
         self.page.send(json!({ "type": "idle" }));
      }
   }
}

pub(crate) fn failure(title: &str, hint: &str, error: &Error) -> Value {
   let all = format!("{error:#}");
   // From `close_discord`, and from `patcher` for a file somebody else holds.
   let (title, message) = if all.contains("close Discord Phoenix first") {
      (
         "Discord Phoenix is still open",
         "The installer could not close it. Quit it yourself, also next to the clock, and try \
          again."
            .to_owned(),
      )
   } else if all.contains("codesign (persistent local signer) failed") {
      (
         "macOS did not let Phencord use the key",
         "Without this signature Discord does not start. Try again, enter your Mac password and \
          click Always Allow."
            .to_owned(),
      )
   } else if hint.is_empty() {
      (title, error.to_string())
   } else {
      (title, hint.to_owned())
   };
   let detail = if all == message { "" } else { all.as_str() };
   json!({ "type": "failed", "title": title, "message": message, "detail": detail })
}

/// The next state of a running download, or `None` while the page would show
/// the same megabyte again. Every event is a script the window has to run.
pub(crate) fn download_event(
   version: &str,
   done: u64,
   total: Option<u64>,
   shown: &mut Option<u64>,
) -> Option<Value> {
   if total.is_some_and(|total| done >= total) {
      return Some(json!({
          "type": "work",
          "step": STEP_PHOENIX,
          "label": "Checking and unpacking Discord Phoenix",
      }));
   }
   let megabyte = done / 1_000_000;
   if shown.replace(megabyte) == Some(megabyte) {
      return None;
   }
   Some(json!({
       "type": "work",
       "step": STEP_PHOENIX,
       "label": format!("Downloading Discord Phoenix {version}"),
       "done": done,
       "total": total,
   }))
}

pub(crate) fn handle_ipc(raw: String, proxy: EventLoopProxy<UiEvent>) {
   let page = Page(proxy);
   let cmd: IpcCommand = match serde_json::from_str(&raw) {
      Ok(c) => c,
      Err(e) => {
         page.failed("This does not work", "", &Error::new(e));
         return;
      },
   };

   if matches!(cmd, IpcCommand::Quit) {
      if is_mutation_in_flight() {
         notify_busy_cannot_quit(&page.0);
      } else {
         let _ = page.0.send_event(UiEvent::Quit);
      }
      return;
   }

   let guard = if cmd.requires_in_flight_guard() {
      match InFlightGuard::try_acquire() {
         Some(g) => Some(g),
         None => return,
      }
   } else {
      None
   };

   std::thread::spawn(move || {
      let end = EndOfWork { guard, page };
      run(cmd, &end.page);
   });
}

fn run(cmd: IpcCommand, page: &Page) {
   match cmd {
      IpcCommand::Init { path } => page.snapshot(path.as_deref().map(Path::new)),
      IpcCommand::Setup => page.setup(),
      IpcCommand::Install { path, repair } => page.install(&PathBuf::from(path), repair, false),
      IpcCommand::Uninstall { path } => page.uninstall(&PathBuf::from(path)),
      IpcCommand::Launch { path, safe } => {
         let path = PathBuf::from(path);
         // One that is open would only come to the front, with all its plugins.
         if safe {
            if let Err(e) = actions::close_discord(&path, || page.closing(STEP_START)) {
               return page.failed("Discord did not start", "", &e);
            }
         }
         page.start(&path, safe);
      },
      IpcCommand::CheckUpdate => {
         // Without an answer the page just shows the version of this installer.
         if let Ok(update) = actions::check_updates_summary() {
            page.send(json!({ "type": "update", "data": update }));
         }
      },
      IpcCommand::SelfUpdate => {
         page.work("", "Downloading the new installer", "");
         match actions::self_update_installer() {
            Ok(outcome) if outcome.relaunched => std::process::exit(0),
            Ok(outcome) => {
               page.finished(
                  "updated",
                  &format!("{} {}", outcome.message, outcome.detail),
               )
            },
            Err(e) => {
               let mut event = failure("The new installer could not be downloaded", "", &e);
               event["offer_release"] = true.into();
               page.send(event);
            },
         }
      },
      IpcCommand::OpenUrl { url } => {
         if let Err(e) = actions::open_external_url(&url) {
            page.failed("This page cannot be opened", "", &e);
         }
      },
      IpcCommand::Quit => {},
   }
}
