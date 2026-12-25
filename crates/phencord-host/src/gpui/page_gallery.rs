//! The wall on the Themes page. Every theme is a picture that hangs on a nail,
//! one click puts it on and another one takes it off.

use phencord_backdrop::card::{
   CARD_HEIGHT,
   CARD_WIDTH,
   FRAME,
   Frame,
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
   builder_page::ROW_GAP,
   raw_div::RawDiv,
   state::OpenSelect,
   style::{
      ALIGN_CENTER,
      BtnSize,
      BtnVariant,
      CURSOR_POINTER,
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

/// Three cards stand beside each other on a page as wide as Discord's own.
const SHOWN: f32 = 11.0 / 12.0;
const WIDTH: f32 = CARD_WIDTH * SHOWN;
const HEIGHT: f32 = CARD_HEIGHT * SHOWN;
/// The framed picture on a card.
const PICTURE: Frame = Frame {
   x:      FRAME.x * SHOWN,
   y:      FRAME.y * SHOWN,
   width:  FRAME.width * SHOWN,
   height: FRAME.height * SHOWN,
   radius: FRAME.radius * SHOWN,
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
   let backdrop = crate::wallpaper::shown();
   let own_backdrop = ThemeEngine::global().active_backdrop();
   let theme_snows = own_backdrop.is_some_and(|own| own.snow == Some(true));
   let falling = backdrop.as_ref().filter(|_| theme_snows);
   if let Some(snow) = snow(b, falling.map(|backdrop| backdrop.snow)) {
      root = b.push_div(root, snow);
   }
   for (group, title, note) in GROUPS {
      let mut wall = b.style_div(b.flex(b.raw_div()), |s| {
         s.flex_wrap(FLEX_WRAP);
         s.gap(4.0, 12.0);
         // The frames line up with the text, the shadows stick out.
         s.margin(0.0, 0.0, 0.0, -PICTURE.x);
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
   if let Some(backdrop) = backdrop {
      root = b.push_div(root, wallpaper(b, &backdrop, theme_snows));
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
         Some(b.icon_colors()),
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
      s.width(gpui_px(WIDTH));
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
      s.size(gpui_px(WIDTH), gpui_px(HEIGHT));
      s.cursor(CURSOR_POINTER);
   });
   if let Some(path) = gallery::card(card) {
      let size = [WIDTH, HEIGHT];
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
   let radius = PICTURE.radius + around;
   b.style_div(b.raw_div(), |s| {
      s.position(POSITION_ABSOLUTE);
      s.inset(
         PICTURE.y - around,
         WIDTH - PICTURE.x - PICTURE.width - around,
         HEIGHT - PICTURE.y - PICTURE.height - around,
         PICTURE.x - around,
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
         PICTURE.y - half + 2.0,
         WIDTH - PICTURE.x - PICTURE.width - half + 5.0,
         HEIGHT - PICTURE.y - half - 2.0,
         PICTURE.x + PICTURE.width - half - 5.0,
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

/// The snow of a theme that brings some, above all pictures: whoever was given
/// the New Year's look finds it at once. `falling` is whether it falls, `None`
/// where it cannot.
fn snow(b: &Builder, falling: Option<bool>) -> Option<RawDiv> {
   let body = b.push_div(b.v_stack(ROW_GAP), falling_snow(b, falling?));
   Some(b.page_section("Snow", "", body))
}

fn falling_snow(b: &Builder, is_on: bool) -> RawDiv {
   b.switch_row(
      "pc-th-snow",
      "Falling snow",
      "It falls behind the messages while Discord is in front",
      is_on,
      Action::ToggleSnow,
   )
}

/// Settings of the wallpaper that is on.
fn wallpaper(b: &Builder, backdrop: &BackdropConfig, theme_snows: bool) -> RawDiv {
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
   if !theme_snows {
      body = b.push_div(body, falling_snow(b, backdrop.snow));
   }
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
      let choices = steps.into_iter().map(|step| {
         let label = format!("{step}{}", self.unit);
         (step.to_string(), label, (self.set)(step))
      });
      let value = self.value.to_string();
      let select = b.select_of(self.id, self.title, self.open, &value, choices, self.select);
      b.field(self.title, select)
   }
}

fn fit(b: &Builder, fit: BackdropFit) -> RawDiv {
   let kinds = [
      (BackdropFit::Cover, "cover", "Fill the window"),
      (BackdropFit::Contain, "contain", "Show all of it"),
      (BackdropFit::Stretch, "stretch", "Stretch"),
   ];
   let value = kinds
      .iter()
      .find(|kind| kind.0 == fit)
      .map_or("cover", |kind| kind.1);
   let choices = kinds.iter().zip(0..).map(|(&(_, value, label), i)| {
      (
         value.to_owned(),
         label.to_owned(),
         Action::SetWallpaperFit(i),
      )
   });
   let title = "Size";
   let select = b.select_of(
      "pc-wp-fit",
      title,
      (6, OpenSelect::WallpaperFit),
      value,
      choices,
      Action::SelectWallpaperFit,
   );
   b.field(title, select)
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
