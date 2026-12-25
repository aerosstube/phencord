//! The New Year's look. Phencord puts it on by itself, once in a winter, and
//! keeps what was on before until the user says that the new look stays.

use serde::{
   Deserialize,
   Serialize,
};

use crate::config::{
   BackdropConfig,
   PhencordConfig,
   is_safe_plain_filename,
};

/// What Discord wore before.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Before {
   pub theme:    Option<String>,
   pub backdrop: BackdropConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Holiday {
   /// The year that began in the winter it was put on for the last time.
   pub year:   i32,
   /// Until there is an answer.
   #[serde(skip_serializing_if = "Option::is_none")]
   pub before: Option<Before>,
}

/// What the start of Discord changed about the look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
   Nothing,
   /// The user has to be asked whether it stays.
   PutOn,
   /// Discord was closed without an answer the last time.
   TookOff,
}

/// The year that begins in the holidays around this day, `None` outside of
/// them.
pub fn holidays_of(year: i32, month: u32, day: u32) -> Option<i32> {
   match (month, day) {
      (12, 15..) => Some(year + 1),
      (1, ..=14) => Some(year),
      _ => None,
   }
}

impl PhencordConfig {
   /// Discord starts, `holidays` is the year from [`holidays_of`] and `theme`
   /// the file of the New Year's theme.
   pub fn start_in_holidays(&mut self, holidays: Option<i32>, theme: &str) -> Start {
      if self.is_holiday_open() {
         self.take_holiday_off();
         return Start::TookOff;
      }
      let Some(year) = holidays else {
         return Start::Nothing;
      };
      if self.holiday.year == year {
         return Start::Nothing;
      }
      self.holiday.year = year;
      if self.active_theme.as_deref() == Some(theme) {
         return Start::Nothing;
      }
      self.holiday.before = Some(Before {
         theme:    self.active_theme.replace(theme.to_owned()),
         backdrop: self.backdrop.clone(),
      });
      // A picture chosen for all themes would lie over the theme's own one.
      self.backdrop.enabled = false;
      self.backdrop.image = None;
      Start::PutOn
   }

   /// Whether the user has not said yet if the New Year's look stays.
   pub fn is_holiday_open(&self) -> bool {
      self.holiday.before.is_some()
   }

   /// The look that is on stays, and there is nothing to ask anymore.
   pub fn keep_look(&mut self) {
      self.holiday.before = None;
   }

   /// Everything looks like before. Does nothing without an open question.
   pub fn take_holiday_off(&mut self) {
      if let Some(before) = self.holiday.before.take() {
         self.active_theme = before.theme;
         self.backdrop = before.backdrop;
      }
   }
}

impl Holiday {
   pub(crate) fn is_unused(&self) -> bool {
      *self == Self::default()
   }

   pub(crate) fn sanitize(&mut self) {
      if let Some(before) = &mut self.before {
         before.theme.take_if(|theme| !is_safe_plain_filename(theme));
         before.backdrop.sanitize();
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   const THEME: &str = "new-year.theme.css";

   fn own_look() -> PhencordConfig {
      PhencordConfig {
         active_theme: Some("mine.theme.css".to_owned()),
         backdrop: BackdropConfig {
            enabled: true,
            image: Some("backgrounds/cat.jpg".to_owned()),
            dim: 0.2,
            ..BackdropConfig::default()
         },
         ..PhencordConfig::default()
      }
   }

   #[test]
   fn holidays_are_around_the_new_year() {
      for (day, year) in [
         ((2026, 12, 14), None),
         ((2026, 12, 15), Some(2027)),
         ((2026, 12, 31), Some(2027)),
         ((2027, 1, 1), Some(2027)),
         ((2027, 1, 14), Some(2027)),
         ((2027, 1, 15), None),
         ((2027, 7, 1), None),
      ] {
         assert_eq!(holidays_of(day.0, day.1, day.2), year, "{day:?}");
      }
   }

   #[test]
   fn it_is_put_on_once_in_a_winter() {
      let mut config = own_look();
      assert_eq!(config.start_in_holidays(None, THEME), Start::Nothing);
      assert_eq!(config, own_look());

      assert_eq!(config.start_in_holidays(Some(2027), THEME), Start::PutOn);
      assert_eq!(config.active_theme.as_deref(), Some(THEME));
      assert!(!config.backdrop.enabled && config.backdrop.image.is_none());
      assert!(config.is_holiday_open());

      config.keep_look();
      let kept = config.clone();
      for holidays in [Some(2027), None] {
         assert_eq!(config.start_in_holidays(holidays, THEME), Start::Nothing);
         assert_eq!(config, kept);
      }
      // The next winter it comes back, if another look is on by then.
      assert_eq!(
         config.clone().start_in_holidays(Some(2028), THEME),
         Start::Nothing
      );
      config.active_theme = None;
      assert_eq!(config.start_in_holidays(Some(2028), THEME), Start::PutOn);
   }

   #[test]
   fn without_an_answer_the_old_look_comes_back() {
      let mut config = own_look();
      config.start_in_holidays(Some(2027), THEME);
      // Whenever the next start is, also after the holidays.
      for holidays in [Some(2027), None] {
         let mut config = config.clone();
         assert_eq!(config.start_in_holidays(holidays, THEME), Start::TookOff);
         assert_eq!(config.active_theme, own_look().active_theme);
         assert_eq!(config.backdrop, own_look().backdrop);
         assert_eq!(
            config.start_in_holidays(Some(2027), THEME),
            Start::Nothing,
            "it must not ask a second time"
         );
      }
   }

   #[test]
   fn an_answer_ends_the_question() {
      let mut config = own_look();
      config.start_in_holidays(Some(2027), THEME);
      config.take_holiday_off();
      assert_eq!(config.active_theme, own_look().active_theme);
      assert!(!config.is_holiday_open());

      // The user put on something else and did not look at the question.
      let mut config = own_look();
      config.start_in_holidays(Some(2027), THEME);
      config.active_theme = Some("midnight.theme.css".to_owned());
      config.keep_look();
      config.take_holiday_off();
      assert_eq!(config.active_theme.as_deref(), Some("midnight.theme.css"));
   }

   #[test]
   fn the_old_look_survives_the_file_and_is_checked() {
      let mut config = own_look();
      config.backdrop.lying_snow = false;
      config.start_in_holidays(Some(2027), THEME);
      let text = serde_json::to_string(&config).unwrap();
      let mut read: PhencordConfig = serde_json::from_str(&text).unwrap();
      assert_eq!(read, config);
      read.take_holiday_off();
      assert!(
         !read.backdrop.lying_snow,
         "holiday restore must preserve prior lying_snow setting"
      );

      let before = config.holiday.before.as_mut().unwrap();
      before.theme = Some("../../evil.css".to_owned());
      before.backdrop.dim = f32::NAN;
      before.backdrop.blur = 9.0e9;
      config.sanitize();
      config.take_holiday_off();
      assert_eq!(config.active_theme, None);
      assert!(config.backdrop.dim.is_finite() && config.backdrop.blur <= 64.0);

      // A file from before has no such field, and one without an open question
      // stays as short as it was.
      assert_eq!(
         serde_json::from_str::<PhencordConfig>("{}")
            .unwrap()
            .holiday,
         Holiday::default()
      );
      let plain = serde_json::to_string(&PhencordConfig::default()).unwrap();
      assert!(!plain.contains("holiday"));
   }
}
