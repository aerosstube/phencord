//! The New Year's look. It is put on when Discord starts, once in a winter, and
//! our small window asks whether it stays. Without an answer the next start
//! brings the old look back.

#![forbid(unsafe_code)]

use std::{
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      SystemTime,
      UNIX_EPOCH,
   },
};

use phencord_backdrop::toast::{
   PromptHeaderMeta,
   PromptTone,
   UpdatePromptSpec,
   dismiss_update_prompt,
   show_update_prompt,
};
use phencord_common::{
   PhencordConfig,
   PhencordPaths,
   holiday::{
      Start,
      holidays_of,
   },
   local_time::LocalZone,
};
use phencord_themes::built_in::NEW_YEAR;

use crate::{
   gallery,
   gpui,
   native_input,
};

/// The first picture may take a while on a slow computer. After this time there
/// is none, and nothing to ask about.
const TIME_FOR_THE_PICTURE: Duration = Duration::from_secs(40);
/// The user sees the new look for a moment before the question comes.
const TIME_TO_LOOK: Duration = Duration::from_secs(4);

type Later = Box<dyn FnOnce() + Send>;

/// `Some` from the start until the answer, with what has to wait for it.
static QUESTION: Mutex<Option<Vec<Later>>> = Mutex::new(None);

/// Changes the look for the holidays, or takes back what nobody wanted to keep.
/// Runs before anything of the look is applied.
pub(crate) fn at_start(paths: &PhencordPaths, config: &mut PhencordConfig) {
   // Our small window is there on two systems only.
   if cfg!(not(any(target_os = "macos", target_os = "windows"))) {
      return;
   }
   if change_at_start(paths, config, holidays_now()) == Start::PutOn {
      *QUESTION.lock().unwrap_or_else(PoisonError::into_inner) = Some(Vec::new());
      let asking = std::thread::Builder::new()
         .name("phencord-new-year".to_owned())
         .spawn(ask_when_it_is_seen);
      if asking.is_err() {
         close();
      }
   }
}

/// Whether today is one of the days around New Year.
pub(crate) fn is_now() -> bool {
   holidays_now().is_some()
}

fn holidays_now() -> Option<i32> {
   let unix = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
   let zone = LocalZone::load().unwrap_or(LocalZone::fixed(0));
   let (year, month, day) = zone.date_at(unix.try_into().ok()?);
   holidays_of(year.try_into().ok()?, month, day)
}

fn change_at_start(
   paths: &PhencordPaths,
   config: &mut PhencordConfig,
   holidays: Option<i32>,
) -> Start {
   let mut changed = config.clone();
   let start = changed.start_in_holidays(holidays, NEW_YEAR);
   if changed == *config {
      return Start::Nothing;
   }
   if start == Start::PutOn {
      if let Err(e) = gallery::unpack(paths, NEW_YEAR) {
         log::warn!("new year: the theme could not be written: {e:#}");
         return Start::Nothing;
      }
   }
   if let Err(e) = changed.save(&paths.config_file) {
      log::warn!("new year: the settings could not be saved: {e:#}");
      return Start::Nothing;
   }
   log::info!("new year: {start:?}");
   *config = changed;
   start
}

fn ask_when_it_is_seen() {
   let step = Duration::from_millis(250);
   let mut waited = Duration::ZERO;
   while !phencord_backdrop::is_drawn() {
      if waited >= TIME_FOR_THE_PICTURE {
         log::warn!("new year: there is no wallpaper to ask about");
         return close();
      }
      std::thread::sleep(step);
      waited += step;
   }
   std::thread::sleep(TIME_TO_LOOK);
   if !is_open() {
      return;
   }
   show_update_prompt(UpdatePromptSpec {
      tone:               PromptTone::Holiday,
      title:              "Happy New Year!".to_owned(),
      busy_title:         None,
      complete_title:     None,
      header_meta:        PromptHeaderMeta::StatusBadges {
         subject: "New Year theme".to_owned(),
         status:  "Put on for you".to_owned(),
      },
      body:               "Discord got a knitted sweater, and it is snowing. Your mouse sweeps \
                           the snow away. Keep it on?"
         .to_owned(),
      primary_label:      "Keep It On".to_owned(),
      busy_primary_label: None,
      secondary_label:    Some("Take It Off".to_owned()),
      primary_dismisses:  true,
      on_update:          Arc::new(|| answer(PhencordConfig::keep_look)),
      on_dismiss:         Arc::new(|_| answer(PhencordConfig::take_holiday_off)),
   });
}

fn answer(change: fn(&mut PhencordConfig)) {
   gpui::change_config(change);
   native_input::schedule_ui_refresh();
   close();
}

/// Whether the user has still to say if the look stays.
pub(crate) fn is_open() -> bool {
   QUESTION
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_some()
}

/// The user put on another look, that is an answer as well.
pub(crate) fn withdraw() {
   if is_open() {
      dismiss_update_prompt();
      close();
   }
}

/// There is room for one small window. Shows another one now, or after the
/// question.
pub(crate) fn after_the_question(show: impl FnOnce() + Send + 'static) {
   let mut question = QUESTION.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(later) = question.as_mut() {
      later.push(Box::new(show));
      return;
   }
   drop(question);
   show();
}

fn close() {
   let later = QUESTION
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take();
   for show in later.into_iter().flatten() {
      show();
   }
}

#[cfg(test)]
mod tests {
   use std::{
      fs,
      sync::atomic::{
         AtomicU32,
         Ordering,
      },
   };

   use super::*;

   fn folder(name: &str) -> PhencordPaths {
      let root = std::env::temp_dir().join(format!("phencord-ny-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&root);
      let paths = PhencordPaths::from_root(root);
      paths.ensure_dirs().unwrap();
      paths
   }

   #[test]
   fn the_new_look_and_the_old_one_are_on_disk() {
      let paths = folder("start");
      let mut config = PhencordConfig {
         active_theme: Some("mine.theme.css".to_owned()),
         ..PhencordConfig::default()
      };
      let mine = config.clone();
      let read = || PhencordConfig::load_or_default(&paths.config_file).unwrap();

      assert_eq!(change_at_start(&paths, &mut config, None), Start::Nothing);
      assert!(!paths.config_file.exists(), "nothing had to be saved");

      assert_eq!(
         change_at_start(&paths, &mut config, Some(2027)),
         Start::PutOn
      );
      assert_eq!(config.active_theme.as_deref(), Some(NEW_YEAR));
      assert_eq!(read(), config);
      assert!(paths.themes_dir.join(NEW_YEAR).is_file());

      // Discord was closed without an answer.
      assert_eq!(
         change_at_start(&paths, &mut config, Some(2027)),
         Start::TookOff
      );
      assert_eq!(config.active_theme, mine.active_theme);
      assert_eq!(read(), config);
      assert_eq!(
         change_at_start(&paths, &mut config, Some(2027)),
         Start::Nothing
      );
      let _ = fs::remove_dir_all(&paths.root);
   }

   #[test]
   fn a_look_that_cannot_be_saved_is_not_put_on() {
      let paths = folder("broken");
      // The settings are a folder, nobody can write them.
      fs::create_dir_all(&paths.config_file).unwrap();
      let mut config = PhencordConfig::default();
      assert_eq!(
         change_at_start(&paths, &mut config, Some(2027)),
         Start::Nothing
      );
      assert_eq!(config, PhencordConfig::default());
      let _ = fs::remove_dir_all(&paths.root);
   }

   #[test]
   fn other_windows_wait_for_the_answer() {
      static SHOWN: AtomicU32 = AtomicU32::new(0);
      let show = || {
         SHOWN.fetch_add(1, Ordering::Relaxed);
      };
      after_the_question(show);
      assert_eq!(SHOWN.load(Ordering::Relaxed), 1);

      *QUESTION.lock().unwrap() = Some(Vec::new());
      after_the_question(show);
      after_the_question(show);
      assert_eq!(SHOWN.load(Ordering::Relaxed), 1);
      close();
      assert_eq!(SHOWN.load(Ordering::Relaxed), 3);
      assert!(!is_open());
   }
}
