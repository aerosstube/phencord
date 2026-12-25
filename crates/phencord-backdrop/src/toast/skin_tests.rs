use super::*;

/// Light, dark and in between, with accents of every kind.
const LOOKS: [Look; 5] = [
   DISCORD,
   Look {
      card:      [0xFF, 0xFF, 0xFF],
      strong:    [0x1C, 0x1D, 0x22],
      text:      [0x32, 0x33, 0x3A],
      muted:     [0x68, 0x69, 0x72],
      accent:    [0x58, 0x65, 0xF2],
      on_accent: WHITE,
   },
   Look {
      card:      [0x15, 0x24, 0x3C],
      strong:    [0xF6, 0xF8, 0xFD],
      text:      [0xD5, 0xDD, 0xEB],
      muted:     [0x99, 0xA8, 0xC0],
      accent:    [0xFF, 0xCB, 0x6B],
      on_accent: [0x1A, 0x12, 0x04],
   },
   Look {
      card:      [0xEF, 0xF1, 0xF5],
      strong:    [0x3A, 0x3D, 0x52],
      text:      [0x4C, 0x4F, 0x69],
      muted:     [0x8C, 0x8F, 0xA1],
      accent:    [0xFE, 0x64, 0x0B],
      on_accent: BLACK,
   },
   Look {
      card:      [0x05, 0x05, 0x06],
      strong:    WHITE,
      text:      [0xD0, 0xD0, 0xD0],
      muted:     [0x5A, 0x5A, 0x60],
      accent:    [0x3A, 0x1A, 0x6A],
      on_accent: WHITE,
   },
];

fn seen(color: Color, over: Rgb) -> f32 {
   luminance(mix(over, [color.r, color.g, color.b], color.a as f32))
}

#[test]
fn every_text_is_easy_to_read_in_every_look() {
   for look in &LOOKS {
      let colors = palette(look);
      let card = luminance(look.card);
      for (name, text) in [
         ("title", colors.title),
         ("body", colors.body),
         ("muted", colors.muted),
         ("error", colors.error),
         ("success", colors.success),
         ("close", colors.close),
         ("icon", colors.medal.text),
         ("warning", colors.medal_warning.text),
      ] {
         let found = contrast(seen(text, look.card), card);
         assert!(found >= READABLE, "{name} on {:?}: {found:.2}", look.card);
      }
      for (name, button) in [("update", colors.primary), ("done", colors.done)] {
         let on = |fill: Color, text: Color| contrast(seen(fill, look.card), seen(text, look.card));
         let found = on(button.busy, button.faint);
         assert!(found >= READABLE, "{name}, busy: {found:.2}");
      }
      // Buttons and wells differ from the card.
      for (name, fill) in [
         ("later", colors.secondary.fill),
         ("later, hover", colors.secondary.hover),
         ("track", colors.track),
      ] {
         assert_ne!(fill, colors.card, "{name} on {:?}", look.card);
      }
   }
}

/// A wallpaper with black, white and everything in between next to each other.
fn wallpaper() -> DecodedImage {
   let (width, height) = (640u32, 400u32);
   DecodedImage {
      width,
      height,
      rgba: (0..width * height)
         .flat_map(|i| {
            let (x, y) = (i % width, i / width);
            let value = if (x / 8 + y / 8) % 2 == 0 {
               255
            } else {
               (x * 255 / width) as u8
            };
            [value, value, (y * 255 / height) as u8, 255]
         })
         .collect(),
   }
}

#[test]
fn text_on_the_wallpaper_stays_readable() {
   for look in &LOOKS {
      for dim in [0.0, 0.6] {
         let config = BackdropConfig {
            dim,
            ..BackdropConfig::default()
         };
         let colors = palette(look);
         let picture = piece(&wallpaper(), &config, &colors, [752, 328]).expect("a picture");
         assert_eq!(picture.width, 752);
         assert_eq!(picture.pixels.len(), 752 * 328 * 4);
         let body = seen(colors.body, look.card);
         let mut worst = f32::MAX;
         for pixel in picture.pixels.chunks(4) {
            assert_eq!(pixel[3], 255, "the desktop would shine through");
            worst = worst.min(contrast(luminance([pixel[0], pixel[1], pixel[2]]), body));
         }
         assert!(
            worst >= READABLE_ON_PICTURE - 0.1,
            "{:?}: {worst:.2}",
            look.card
         );
      }
   }
}

#[test]
fn the_card_shows_the_place_with_the_most_on_it() {
   // A blue night with one colorful spot in it.
   let (width, height) = (1280u32, 800u32);
   for spot in [[440, 200], [900, 600], [640, 700]] {
      let picture = DecodedImage {
         width,
         height,
         rgba: (0..width * height)
            .flat_map(|i| {
               let inside = |at: u32, middle: u32| at.abs_diff(middle) < 60;
               if inside(i % width, spot[0]) && inside(i / width, spot[1]) {
                  [250, 180, 60, 255]
               } else {
                  [10, 20, 50, 255]
               }
            })
            .collect(),
      };
      let all = Photo::from_raw(width, height, &picture.rgba).expect("size");
      let [x, y, w, h] = prettiest(&all, 376.0 / 164.0);
      assert!(x + w <= width && y + h <= height, "outside of the picture");
      let middle = x + w * 45 / 100;
      assert!(
         (middle.saturating_sub(60)..x + w + 60).contains(&spot[0])
            && (y..y + h).contains(&spot[1]),
         "{spot:?} is not in {x} {y} {w} {h}"
      );
   }
}

#[test]
fn a_wallpaper_of_any_shape_will_do() {
   let colors = palette(&DISCORD);
   for [width, height] in [[1, 1], [40, 2000], [2000, 40], [3, 900]] {
      for blur in [0.0, 12.0] {
         let odd = DecodedImage {
            width,
            height,
            rgba: vec![128; (width * height * 4) as usize],
         };
         let config = BackdropConfig {
            blur,
            ..BackdropConfig::default()
         };
         let picture = piece(&odd, &config, &colors, [752, 168]).expect("a picture");
         assert_eq!(picture.pixels.len(), 752 * 168 * 4);
      }
   }
}

#[test]
fn bright_places_lose_light_without_an_edge() {
   let text = luminance([0xBA, 0xC5, 0xD8]);
   let mut before = None;
   for value in 0..=255u8 {
      let now = behind_text([value; 3], text)[0];
      if let Some(before) = before {
         assert!(
            now >= before && now - before <= 2,
            "{value}: {before} -> {now}"
         );
      }
      before = Some(now);
   }
   // What was dark enough stays as it is.
   assert_eq!(behind_text([12, 30, 40], text), [12, 30, 40]);
}
