use phencord_themes::BACKDROP_MARKS;

use super::{
   backdrop::{
      Place,
      let_through,
   },
   quad::{
      Fill,
      PAINT_QUAD_SIZE,
      fill,
      set_gradient_alphas,
      set_solid_alpha,
   },
};

const WINDOW: f32 = BACKDROP_MARKS[0].1 as f32 / 255.0;
const PANE: f32 = BACKDROP_MARKS[1].1 as f32 / 255.0;
const COMPOSER: f32 = BACKDROP_MARKS[2].1 as f32 / 255.0;

// Where client 2.0.102043 paints, `?` for an element without a name.
const ROOT: &str = "?/page-language/root/?/?";
const SCREEN: &str = "?/page-language/root/?/?/?/workspace";
const SETTINGS: &str =
   "?/page-language/root/?/?/?/workspace/?/?/layer/layer-trap-user-settings/?/{}-scrim/{}";

fn body(rest: &str) -> String {
   format!("{SCREEN}/app-body/{rest}")
}

fn place(path: &str) -> Place {
   Place::from_ids(path.split('/').map(|id| (id != "?").then_some(id)))
}

fn solid(alpha: f32, width: f32, height: f32) -> [u8; PAINT_QUAD_SIZE] {
   let mut quad = [0u8; PAINT_QUAD_SIZE];
   for (off, val) in [
      (0x0C, 0.6f32),
      (0x10, 0.1),
      (0x14, 0.2),
      (0x54, width),
      (0x58, height),
   ] {
      quad[off..off + 4].copy_from_slice(&val.to_ne_bytes());
   }
   set_solid_alpha(&mut quad, alpha);
   quad
}

fn fade(stops: [f32; 2]) -> [u8; PAINT_QUAD_SIZE] {
   let mut quad = solid(0.0, 889.0, 16.0);
   quad[4..8].copy_from_slice(&1u32.to_ne_bytes());
   set_gradient_alphas(&mut quad, stops);
   quad
}

/// The fill a rectangle of the main screen or of something above it ends with.
fn painted(quad: &[u8; PAINT_QUAD_SIZE], opacity: f32, path: &str) -> Fill {
   fill(&let_through(quad, opacity, || place(path)).expect("a marked background"))
}

fn alpha_at(mark: f32, opacity: f32, path: &str) -> f32 {
   match painted(&solid(mark, 905.0, 766.0), opacity, path) {
      Fill::Solid(alpha) => alpha,
      other => panic!("{other:?}"),
   }
}

/// How much of the wallpaper is covered where `pane` is painted on top of the
/// three backgrounds of the window.
fn covered(opacity: f32, pane: &[(f32, &str)]) -> f32 {
   let window = [(WINDOW, ROOT), (WINDOW, ROOT), (WINDOW, SCREEN)];
   let clear = window
      .iter()
      .chain(pane)
      .map(|&(mark, path)| 1.0 - alpha_at(mark, opacity, path));
   1.0 - clear.product::<f32>()
}

#[test]
fn the_chat_comes_out_at_the_chosen_opacity_whatever_lies_under_it() {
   let (list, frame) = (body("?/sidebar-nav"), body("?"));
   let (friends, header) = (body("?/?/?/friends-main"), body("?/?/?/friends-main/?/el"));
   let composer = body("?/?/?/chat-pane/?/composer-area");
   let chat = [(WINDOW, frame.as_str()), (PANE, &frame)];
   for opacity in [0.1, 0.4, 0.72, 0.95] {
      let near = |got: f32, want: f32, what: &str| {
         assert!(
            (got - want).abs() < 1.0e-3,
            "{what} at {opacity}: {got} instead of {want}"
         );
      };
      let clear: f32 = 1.0 - opacity;
      let sides = 1.0 - clear.powf(0.75);
      near(covered(opacity, &[]), sides, "server rail");
      near(covered(opacity, &[(WINDOW, &list)]), sides, "channel list");
      near(covered(opacity, &chat), opacity, "chat");
      let deeper = [chat[0], chat[1], (PANE, &friends), (PANE, &header)];
      near(covered(opacity, &deeper), opacity, "friends");
      let message = [
         chat[0],
         chat[1],
         (COMPOSER, &composer),
         (COMPOSER, &composer),
      ];
      near(
         covered(opacity, &message),
         1.0 - clear.powf(1.3),
         "message box",
      );
   }
   assert_eq!(covered(1.0, &chat), 1.0);
}

#[test]
fn settings_menus_and_cards_stay_solid() {
   let menu = format!("{SCREEN}/?/mana_gpui::components::floating::Floating/{{}}");
   let profile = format!("{SCREEN}/?/?/overlay-dialog/overlay-trap-0/popup-root");
   let tooltip = "?/page-language/root/?/mana_foundation::leaf::Leaf/layers-tips/?";
   let tip = body("?/user-panels-host/leyline::hosted::popover::PopoverLayer/el");
   for path in [SETTINGS, &menu, &profile, tooltip, &tip] {
      for mark in [WINDOW, PANE, COMPOSER] {
         assert_eq!(alpha_at(mark, 0.3, path), 1.0, "{path}");
      }
   }
   // A page without the main screen, the login for one, keeps its cards.
   assert_eq!(alpha_at(PANE, 0.3, ROOT), 1.0);
}

#[test]
fn rings_around_status_dots_stay() {
   let path = body("?/?/?/friends-main/friends-active-now/el/el");
   for (width, height) in [(16.0, 16.0), (16.0, 200.0), (200.0, 16.0)] {
      let ring = solid(WINDOW, width, height);
      assert_eq!(
         painted(&ring, 0.5, &path),
         Fill::Solid(1.0),
         "{width}x{height}"
      );
   }
   let button = solid(PANE, 36.0, 36.0);
   assert_eq!(painted(&button, 0.5, &path), Fill::Solid(0.0));
}

#[test]
fn strips_that_fade_into_the_background_go() {
   let chat = body("?/?/?/chat-pane/?");
   for stops in [[0.0, PANE], [WINDOW, 0.0], [PANE, PANE]] {
      assert_eq!(
         painted(&fade(stops), 0.72, &chat),
         Fill::Gradient([0.0, 0.0]),
         "{stops:?}"
      );
      // In the settings there is a color to fade into.
      let solid = stops.map(|stop| if stop == 0.0 { 0.0 } else { 1.0 });
      assert_eq!(
         painted(&fade(stops), 0.72, SETTINGS),
         Fill::Gradient(solid),
         "{stops:?}"
      );
   }
   // A gradient between two colors is a picture, not a fade.
   assert!(let_through(&fade([0.451, PANE]), 0.72, || place(&chat)).is_none());
}

#[test]
fn everything_unmarked_is_left_alone_without_asking_for_the_place() {
   let ask = || -> Place { panic!("asked for the place") };
   for alpha in [0.0, 0.08, 0.5, 0.95, 0.975, 254.0 / 255.0, 1.0, f32::NAN] {
      let quad = solid(alpha, 905.0, 766.0);
      assert!(let_through(&quad, 0.72, ask).is_none(), "{alpha}");
   }
   assert!(let_through(&fade([0.45, 0.45]), 0.72, ask).is_none());
   let mut pattern = solid(PANE, 905.0, 766.0);
   pattern[4..8].copy_from_slice(&2u32.to_ne_bytes());
   assert!(let_through(&pattern, 0.72, ask).is_none());
}

#[test]
fn only_the_alpha_changes() {
   let quad = solid(PANE, 905.0, 766.0);
   let mut out = let_through(&quad, 0.72, || place(&body("?"))).unwrap();
   assert_ne!(out, quad);
   set_solid_alpha(&mut out, PANE);
   assert_eq!(out, quad);
}
