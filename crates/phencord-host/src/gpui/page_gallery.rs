//! The wall on the Themes page. Every theme is a picture that hangs on a nail,
//! one click puts it on and another one takes it off.

use phencord_backdrop::card::{
   CARD_HEIGHT,
   CARD_WIDTH,
   FRAME,
};
use phencord_common::{
   PhencordConfig,
   PhencordPaths,
   config::{
      BackdropConfig,
      BackdropFit,
   },
};
use phencord_themes::ThemeEngine;

use super::{
   actions::Action,
   builder::Builder,
   raw_div::RawDiv,
   state::{
      OPEN_SELECT,
      OpenSelect,
   },
   style::{
      ALIGN_CENTER,
      BtnSize,
      BtnVariant,
      CURSOR_POINTER,
      FG_ICON_MUTED,
      FLEX_WRAP,
      JUSTIFY_CENTER,
      POSITION_ABSOLUTE,
      POSITION_RELATIVE,
      gpui_px,
   },
};
use crate::{
   gallery::{
      self,
      Entry,
      FREE_NAIL,
      Group,
      Kind,
   },
   native_input,
};

/// Ring around the picture that is on, the same as Discord's own Appearance
/// page has around a color.
const RING: f32 = 3.0;
const RING_GAP: f32 = 2.0;
const CHECK_SIZE: f32 = 24.0;

const GROUPS: [(Group, &str, &str); 3] = [
   (
      Group::Wallpapers,
      "With a wallpaper",
      "Click a picture to put it on, click it again to take it off.",
   ),
   (Group::Colors, "Colors only", ""),
   (
      Group::Yours,
      "Yours",
      "Hang up any picture. It becomes a theme with colors to match.",
   ),
];

pub(super) fn render_gallery(
   b: &Builder,
   mut root: RawDiv,
   paths: &PhencordPaths,
   cfg: &PhencordConfig,
) -> RawDiv {
   let mode = ThemeEngine::global().active_mode();
   let entries = gallery::entries(paths, mode, native_input::schedule_ui_refresh);
   for (group, title, note) in GROUPS {
      let mut wall = b.style_div(b.flex(b.raw_div()), |s| {
         s.flex_wrap(FLEX_WRAP);
         s.gap(4.0, 12.0);
         // The frames line up with the text, the shadows stick out.
         s.margin(0.0, 0.0, 0.0, -FRAME.x);
      });
      for entry in entries.iter().filter(|entry| entry.group == group) {
         let is_on =
            entry.kind == Kind::Theme && cfg.active_theme.as_deref() == Some(entry.file.as_str());
         wall = b.push_div(wall, picture(b, entry, is_on));
      }
      if group == Group::Yours {
         wall = b.push_div(wall, free_nail(b));
      }
      root = b.push_div(root, b.page_section(title, note, wall));
   }
   if let Some(backdrop) = crate::wallpaper::shown() {
      root = b.push_div(root, wallpaper(b, &backdrop));
   }
   b.push_div(root, files(b))
}

fn picture(b: &Builder, entry: &Entry, is_on: bool) -> RawDiv {
   let action = match entry.kind {
      Kind::Theme => Action::WearTheme(entry.file.clone()),
      Kind::Picture => Action::WearPicture(entry.file.clone()),
   };
   let mut frame = hanging(b, &entry.file, action);
   if is_on {
      frame = b.push_div(frame, ring(b));
      frame = b.push_div(frame, check(b));
   }
   let color = if is_on {
      b.pal.text_strong
   } else {
      b.pal.text_primary
   };
   let weight = if is_on { 600.0 } else { 500.0 };
   let mut label = b.style_div(b.h_row_auto(2.0, false), |s| {
      s.justify_content(JUSTIFY_CENTER);
      s.align_items(ALIGN_CENTER);
      s.min_height(gpui_px(24.0));
   });
   label = b.push_div(label, b.text_line(&entry.name, 14.0, Some(weight), color));
   if entry.group == Group::Yours && entry.kind == Kind::Theme {
      let icon = b.sym.icons.as_ref().map(|icons| icons.info);
      let info = b.icon_button_styled(
         &format!("pc-th-info-{}", entry.file),
         icon,
         "ⓘ",
         "Theme info",
         22.0,
         None,
         Some(FG_ICON_MUTED),
         Action::OpenThemeInfo(entry.file.clone()),
      );
      label = b.push_button(label, b.with_custom_icon_size(info, 18.0));
   }
   under_the_nail(b, frame, label)
}

/// The place for the next picture.
fn free_nail(b: &Builder) -> RawDiv {
   let frame = hanging(b, FREE_NAIL, Action::AddPicture);
   let label = b.style_div(b.h_row_auto(0.0, false), |s| {
      s.justify_content(JUSTIFY_CENTER);
      s.min_height(gpui_px(24.0));
   });
   let label = b.push_div(
      label,
      b.text_line("Add a picture", 14.0, Some(500.0), b.pal.text_primary),
   );
   under_the_nail(b, frame, label)
}

fn under_the_nail(b: &Builder, frame: RawDiv, label: RawDiv) -> RawDiv {
   let mut column = b.style_div(b.flex_col(b.flex(b.raw_div())), |s| {
      s.width(gpui_px(CARD_WIDTH));
      s.flex_shrink(0.0);
   });
   column = b.push_div(column, frame);
   b.push_div(column, label)
}

/// A card with the click on it. The card is drawn on another thread, until then
/// its place stays empty.
fn hanging(b: &Builder, card: &str, action: Action) -> RawDiv {
   let mut frame = b.style_div(b.raw_div(), |s| {
      s.position(POSITION_RELATIVE);
      s.size(gpui_px(CARD_WIDTH), gpui_px(CARD_HEIGHT));
      s.cursor(CURSOR_POINTER);
   });
   if let Some(path) = gallery::card(card) {
      let size = [CARD_WIDTH, CARD_HEIGHT];
      match b.file_img("phencord-theme-card", &path.to_string_lossy(), size) {
         Some(img) => frame = b.push_div(frame, img),
         None => frame = b.push_div(frame, plain_frame(b)),
      }
   }
   b.on_mouse_down_action(frame, action)
}

/// Where this build of Discord cannot show files, a card is an empty frame.
fn plain_frame(b: &Builder) -> RawDiv {
   b.style_div(over_the_frame(b, 0.0), |s| {
      s.border_widths(1.0, 1.0, 1.0, 1.0);
      s.border_color(b.pal.card_border);
      s.bg(b.pal.card_bg);
   })
}

/// A box over the picture that is `around` points larger on every side.
fn over_the_frame(b: &Builder, around: f32) -> RawDiv {
   let radius = FRAME.radius + around;
   b.style_div(b.raw_div(), |s| {
      s.position(POSITION_ABSOLUTE);
      s.inset(
         FRAME.y - around,
         CARD_WIDTH - FRAME.x - FRAME.width - around,
         CARD_HEIGHT - FRAME.y - FRAME.height - around,
         FRAME.x - around,
      );
      s.corner_radii(radius, radius, radius, radius);
   })
}

fn ring(b: &Builder) -> RawDiv {
   b.style_div(over_the_frame(b, RING + RING_GAP), |s| {
      s.border_widths(RING, RING, RING, RING);
      s.border_color(b.pal.accent);
   })
}

fn check(b: &Builder) -> RawDiv {
   let half = CHECK_SIZE / 2.0;
   let badge = b.style_div(b.flex(b.raw_div()), |s| {
      s.position(POSITION_ABSOLUTE);
      s.inset(
         FRAME.y - half + 2.0,
         CARD_WIDTH - FRAME.x - FRAME.width - half + 5.0,
         CARD_HEIGHT - FRAME.y - half - 2.0,
         FRAME.x + FRAME.width - half - 5.0,
      );
      s.corner_radii(half, half, half, half);
      s.bg(b.pal.accent);
      s.align_items(ALIGN_CENTER);
      s.justify_content(JUSTIFY_CENTER);
      s.text_color(b.pal.on_accent);
   });
   let mark = b.text_line("✓", 14.0, Some(800.0), b.pal.on_accent);
   b.push_div(badge, mark)
}

/// Settings of the wallpaper that is on.
fn wallpaper(b: &Builder, backdrop: &BackdropConfig) -> RawDiv {
   let mut body = b.v_stack(16.0);
   body = b.push_div(
      body,
      b.switch_row(
         "pc-th-backdrop",
         "Show the wallpaper",
         "Without it only the colors of the theme stay",
         backdrop.enabled,
         Action::ToggleBackdrop,
      ),
   );
   body = b.push_div(
      body,
      b.switch_row(
         "pc-th-snow",
         "Falling snow",
         "It falls behind the messages while Discord is in front",
         backdrop.snow,
         Action::ToggleSnow,
      ),
   );
   let percent = |share: f32| (share * 100.0).round() as u16;
   let numbers = [
      Number {
         id:     "pc-wp-op",
         title:  "How much the window hides",
         unit:   "%",
         value:  percent(backdrop.surface_opacity),
         steps:  &[30, 45, 60, 70, 80, 90, 100],
         open:   (5, OpenSelect::WallpaperOpacity),
         select: Action::SelectWallpaperOpacity,
         set:    Action::SetWallpaperOpacity,
      },
      Number {
         id:     "pc-wp-dim",
         title:  "Shade on the picture",
         unit:   "%",
         value:  percent(backdrop.dim),
         steps:  &[0, 10, 20, 35, 50, 65, 80],
         open:   (4, OpenSelect::WallpaperDim),
         select: Action::SelectWallpaperDim,
         set:    Action::SetWallpaperDim,
      },
      Number {
         id:     "pc-wp-blur",
         title:  "Blur",
         unit:   "px",
         value:  backdrop.blur.round() as u16,
         steps:  &[0, 4, 8, 12, 18, 24],
         open:   (3, OpenSelect::WallpaperBlur),
         select: Action::SelectWallpaperBlur,
         set:    Action::SetWallpaperBlur,
      },
   ];
   let mut fields: Vec<RawDiv> = numbers.into_iter().map(|number| number.field(b)).collect();
   fields.push(fit(b, backdrop.fit));
   body = b.push_div(body, b.two_col_grid(fields, None));
   let mut buttons = b.h_row(10.0, false, true);
   for (id, label, action) in [
      (
         "pc-wp-choose",
         "Use another picture...",
         Action::ChooseWallpaperImage,
      ),
      (
         "pc-wp-dir",
         "Open Backgrounds Folder",
         Action::OpenBackgroundsDir,
      ),
   ] {
      buttons = b.push_button(
         buttons,
         b.button(id, label, BtnVariant::Secondary, BtnSize::Sm, action),
      );
   }
   body = b.push_div(body, buttons);
   b.page_section("Wallpaper", "", body)
}

struct Number {
   id:     &'static str,
   title:  &'static str,
   unit:   &'static str,
   value:  u16,
   steps:  &'static [u16],
   open:   (u8, OpenSelect),
   select: Action,
   set:    fn(u16) -> Action,
}

impl Number {
   fn field(self, b: &Builder) -> RawDiv {
      // A theme can have a value of its own that is no step.
      let mut steps = self.steps.to_vec();
      if let Err(at) = steps.binary_search(&self.value) {
         steps.insert(at, self.value);
      }
      let text = |value: u16| format!("{value}{}", self.unit);
      let options: Vec<_> = steps.iter().map(|&v| (v.to_string(), text(v))).collect();
      let (open_id, open) = self.open;
      let select = b
         .native_select(
            self.id,
            self.title,
            &self.value.to_string(),
            &options,
            self.select,
         )
         .unwrap_or_else(|| {
            let options = steps
               .iter()
               .map(|&v| (text(v), v == self.value, (self.set)(v)))
               .collect();
            b.select_dropdown(self.id, open_id, is_open(open), &text(self.value), options)
         });
      field(b, self.title, select)
   }
}

fn fit(b: &Builder, fit: BackdropFit) -> RawDiv {
   let kinds = [
      (BackdropFit::Cover, "cover", "Fill the window"),
      (BackdropFit::Contain, "contain", "Show all of it"),
      (BackdropFit::Stretch, "stretch", "Stretch"),
   ];
   let options: Vec<_> = kinds
      .iter()
      .map(|&(_, value, label)| (value.to_owned(), label.to_owned()))
      .collect();
   let (_, value, label) = kinds
      .into_iter()
      .find(|&(kind, ..)| kind == fit)
      .unwrap_or(kinds[0]);
   let title = "Size";
   let select = b
      .native_select(
         "pc-wp-fit",
         title,
         value,
         &options,
         Action::SelectWallpaperFit,
      )
      .unwrap_or_else(|| {
         let options = kinds
            .iter()
            .zip(0..)
            .map(|(&(kind, _, label), i)| {
               (label.to_owned(), kind == fit, Action::SetWallpaperFit(i))
            })
            .collect();
         b.select_dropdown(
            "pc-wp-fit",
            6,
            is_open(OpenSelect::WallpaperFit),
            label,
            options,
         )
      });
   field(b, title, select)
}

fn is_open(select: OpenSelect) -> bool {
   *OPEN_SELECT
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      == select
}

fn field(b: &Builder, title: &str, select: RawDiv) -> RawDiv {
   let mut field = b.v_stack(8.0);
   field = b.push_div(
      field,
      b.text_line(title, 14.0, Some(500.0), b.pal.text_primary),
   );
   b.push_div(field, select)
}

/// For people who have theme files of their own.
fn files(b: &Builder) -> RawDiv {
   let icons = b.sym.icons.as_ref();
   let mut body = b.v_stack(12.0);
   let mut buttons = b.h_row(10.0, false, true);
   for (id, label, icon, action) in [
      (
         "pc-th-open",
         "Open Themes Folder",
         icons.map(|i| i.folder),
         Action::OpenThemesDir,
      ),
      (
         "pc-th-load",
         "Load missing Themes",
         icons.map(|i| i.retry),
         Action::ReloadAll,
      ),
      (
         "pc-th-qcss",
         "Edit QuickCSS",
         icons.map(|i| i.pencil_sparkle),
         Action::EditQuickCss,
      ),
   ] {
      buttons = b.push_button(
         buttons,
         b.button_with_icon(id, label, icon, BtnVariant::Secondary, BtnSize::Md, action),
      );
   }
   body = b.push_div(body, buttons);
   let mut more = b.h_row_auto(6.0, true);
   more = b.push_div(more, b.note("More themes are in the"));
   for (label, url, after) in [
      (
         "BetterDiscord list",
         "https://betterdiscord.app/themes",
         "and on",
      ),
      (
         "GitHub",
         "https://github.com/topics/betterdiscord-theme",
         "",
      ),
   ] {
      let link = b.style_div(
         b.text_line(label, 14.0, Some(500.0), b.pal.text_link),
         |s| {
            s.cursor(CURSOR_POINTER);
         },
      );
      more = b.push_div(
         more,
         b.on_mouse_down_action(link, Action::OpenExternalUrl(url)),
      );
      if !after.is_empty() {
         more = b.push_div(more, b.note(after));
      }
   }
   body = b.push_div(body, more);
   b.page_section(
      "Theme files",
      "Put a .theme.css file into the themes folder and it shows up under Yours.",
      body,
   )
}
