use super::*;

fn engine_with_css(css: &str) -> ThemeEngine {
   let eng = ThemeEngine::new_empty();
   let sheet = parse_theme_sheet(css, "glass.theme.css", None, &BTreeMap::new());
   *eng.active_file.write().unwrap() = Some("glass.theme.css".to_owned());
   *eng.sheet.write().unwrap() = Some(Arc::new(sheet));
   eng
}

#[test]
fn surfaces_stay_solid_and_only_tints_keep_alpha_over_a_wallpaper() {
   let eng = engine_with_css(
      ":root { --background-primary: rgba(18, 20, 28, 0.5); --background-floating: rgba(20, 22, \
       32, 0.5); --background-mod-strong: rgba(255, 255, 255, 0.1); }",
   );
   let alphas = |token: &str| eng.effective_palette()[token].a;
   assert_eq!(alphas("background-base-low"), 255);
   assert_eq!(alphas("background-surface-highest"), 255);
   assert_eq!(alphas("background-mod-strong"), 255);

   eng.set_backdrop_drawn(true);
   assert_eq!(alphas("background-base-low"), 255);
   assert_eq!(alphas("background-surface-highest"), 255);
   assert_eq!(alphas("background-mod-strong"), 26);

   eng.set_plugin_css("clientTheme", ":root { --brand-experiment: #ff5500; }");
   assert_eq!(eng.plugin_override_count(), 1);
   let pal_with_plugin = eng.effective_palette();
   assert_eq!(
      pal_with_plugin.get("background-brand").copied(),
      Some(Color::rgba(0xFF, 0x55, 0x00, 255))
   );
   // Colors of Discord by their own name, and those an older name stands for.
   eng.set_plugin_css(
      "clientTheme",
      ":root { --text-normal: #102030; --text-code-keyword: #a01020; }",
   );
   let pal = eng.effective_palette();
   assert_eq!(pal["text-code-keyword"], Color::rgba(0xA0, 0x10, 0x20, 255));
   assert_eq!(
      pal["interactive-text-default"],
      Color::rgba(0x10, 0x20, 0x30, 255)
   );
   eng.remove_plugin_css("clientTheme");
   assert_eq!(eng.plugin_override_count(), 0);
}

#[test]
fn switches_active_mode_between_dark_and_light_live() {
   let eng = engine_with_css(
      ":root { --background-primary: #16181d; }\n\
       .theme-light { --background-primary: #f2f3f5; #sidebar-nav { opacity: 0.7; } }\n\
       .theme-dark { #sidebar-nav { opacity: 0.9; } }\n",
   );
   assert_eq!(eng.active_mode(), ThemeMode::Dark);
   assert_eq!(
      eng.effective_palette()["background-base-low"],
      Color::rgba(0x16, 0x18, 0x1D, 255)
   );
   assert!(eng.has_active_element_rules());
   assert_eq!(
      eng.active_element_rules().unwrap().rules[0].style.opacity,
      Some(0.9)
   );

   assert!(eng.set_active_mode(ThemeMode::Light));
   assert!(!eng.set_active_mode(ThemeMode::Light));
   assert_eq!(
      eng.effective_palette()["background-base-low"],
      Color::rgba(0xF2, 0xF3, 0xF5, 255)
   );
   assert_eq!(
      eng.active_element_rules().unwrap().rules[0].style.opacity,
      Some(0.7)
   );
}

unsafe extern "C" fn mock_get_mut(base: *mut u8, name: *const u8, len: usize) -> *mut u32 {
   let tok = unsafe { std::slice::from_raw_parts(name, len) };
   if tok == b"background-base-low" {
      base.cast::<u32>()
   } else if tok == b"background-brand" {
      // Deliberately out-of-bounds pointer past a 16-byte table.
      unsafe { base.add(64).cast::<u32>() }
   } else {
      std::ptr::null_mut()
   }
}

#[test]
fn apply_to_semantic_table_checks_null_and_bounds() {
   let eng = engine_with_css(":root { --background-primary: #112233; --brand-500: #abcdef; }");
   eng.get_mut_verified.store(true, Ordering::Release);
   eng.semantic_table_bytes.store(16, Ordering::Release);
   let _ = eng.get_mut_fn.set(mock_get_mut);

   assert_eq!(
      unsafe { eng.apply_to_semantic_table(std::ptr::null_mut(), false) },
      0
   );

   let mut table = [0u32; 4];
   let applied = unsafe { eng.apply_to_semantic_table(table.as_mut_ptr().cast::<u8>(), false) };
   assert_eq!(applied, 1);
   assert_eq!(table[0], Color::rgba(0x11, 0x22, 0x33, 255).to_rgba_u32());

   let mut aligned_buf = [0u32; 8];
   let misaligned_ptr = unsafe { aligned_buf.as_mut_ptr().cast::<u8>().add(1) };
   let applied_misaligned = unsafe { eng.apply_to_semantic_table(misaligned_ptr, false) };
   assert_eq!(applied_misaligned, 0);
   assert_eq!(aligned_buf, [0u32; 8]);

   eng.semantic_table_bytes.store(0, Ordering::Release);
   let mut zero_table = [0u32; 4];
   let applied_zero =
      unsafe { eng.apply_to_semantic_table(zero_table.as_mut_ptr().cast::<u8>(), false) };
   assert_eq!(applied_zero, 0);
   assert_eq!(zero_table, [0u32; 4]);
}

unsafe extern "C" fn mock_main_screen(base: *mut u8, name: *const u8, len: usize) -> *mut u32 {
   let index = match unsafe { std::slice::from_raw_parts(name, len) } {
      b"background-base-low" => 0,
      b"background-base-lowest" => 1,
      b"background-base-lower" => 2,
      b"chat-background-default" => 3,
      _ => return std::ptr::null_mut(),
   };
   unsafe { base.cast::<u32>().add(index) }
}

#[test]
fn a_wallpaper_marks_the_main_screen_over_theme_and_discord_colors() {
   let eng = engine_with_css(
      ":root { --background-primary: #112233; --background-tertiary: rgba(1, 2, 3, 0.4); }",
   );
   eng.get_mut_verified.store(true, Ordering::Release);
   eng.semantic_table_bytes.store(16, Ordering::Release);
   let _ = eng.get_mut_fn.set(mock_main_screen);
   let table = |mark_backdrop| {
      let mut table = [0xAAAA_AAFF_u32, 0xBBBB_BBFF, 0xCCCC_CCFF, 0xDDDD_DDFF];
      unsafe { eng.apply_to_semantic_table(table.as_mut_ptr().cast::<u8>(), mark_backdrop) };
      table
   };

   // Discord's own color where the theme has none, solid ones everywhere.
   assert_eq!(table(false), [
      0x1122_33FF,
      0x0102_03FF,
      0xCCCC_CCFF,
      0x1122_33FF
   ]);
   // The wallpaper changes nothing but the alpha of the main screen and cards;
   // menus and settings share those colors and stay solid in `theme_paint`.
   assert_eq!(table(true), [
      0x1122_33FA,
      0x0102_03FD,
      0xCCCC_CCFC,
      0x1122_33FB
   ]);
}

#[test]
fn a_see_through_theme_leaves_the_chat_solid_with_and_without_a_wallpaper() {
   for css in [
      ":root { --background-primary: rgba(18, 20, 28, 0.68); }",
      ":root { --bg-primary: transparent; }",
      ":root { --chat-background-default: rgba(18, 20, 28, 0.5); }",
   ] {
      let eng = engine_with_css(css);
      eng.get_mut_verified.store(true, Ordering::Release);
      eng.semantic_table_bytes.store(16, Ordering::Release);
      let _ = eng.get_mut_fn.set(mock_main_screen);
      let chat_alpha = |has_wallpaper| {
         eng.set_backdrop_drawn(has_wallpaper);
         assert_eq!(
            eng.effective_palette()["chat-background-default"].a,
            255,
            "{css}"
         );
         let mut table = [0u32; 4];
         unsafe { eng.apply_to_semantic_table(table.as_mut_ptr().cast::<u8>(), has_wallpaper) };
         table[3] & 0xFF
      };
      assert_eq!(chat_alpha(false), 0xFF, "{css}");
      assert_eq!(chat_alpha(true), 0xFB, "{css}");
      // The wallpaper is gone again.
      assert_eq!(chat_alpha(false), 0xFF, "{css}");
   }
}

#[test]
fn backdrop_marks_look_solid_and_differ() {
   let mut marks = BACKDROP_MARKS.map(|(_, mark)| mark).to_vec();
   assert!(marks.iter().all(|mark| (250..255).contains(mark)));
   marks.sort_unstable();
   marks.dedup();
   assert_eq!(marks.len(), BACKDROP_MARKS.len());
}

#[test]
fn reload_rejects_oversized_css_file() {
   let tmp = std::env::temp_dir().join(format!("phencord-theme-size-{}", std::process::id()));
   let _ = fs::remove_dir_all(&tmp);
   let paths = PhencordPaths::from_root(tmp.clone());
   paths.ensure_dirs().unwrap();
   let big = vec![b'a'; (MAX_CSS_BYTES as usize) + 64];
   fs::write(paths.themes_dir.join("huge.theme.css"), &big).unwrap();

   let eng = ThemeEngine::new_empty();
   let cfg = PhencordConfig {
      active_theme: Some("huge.theme.css".to_owned()),
      ..Default::default()
   };
   assert!(eng.reload_from_config(&paths, &cfg).is_err());

   let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reload_from_config_applies_saved_theme_params() {
   let tmp = std::env::temp_dir().join(format!("phencord-theme-param-{}", std::process::id()));
   let _ = fs::remove_dir_all(&tmp);
   let paths = PhencordPaths::from_root(tmp.clone());
   paths.ensure_dirs().unwrap();
   fs::write(
      paths.themes_dir.join("param.theme.css"),
      "/**\n * @name Param Test\n * @param glow color #ff0000 Glow\n */\n:root { --accent: var(--param-glow); }\n",
   )
   .unwrap();

   let eng = ThemeEngine::new_empty();
   let mut cfg = PhencordConfig {
      active_theme: Some("param.theme.css".to_owned()),
      ..Default::default()
   };
   cfg.set_theme_param("param.theme.css", "glow", "#00ff88".to_owned());
   let parsed = eng.reload_from_config(&paths, &cfg).unwrap().unwrap();
   assert_eq!(
      parsed.semantic_colors.get("background-brand"),
      Some(&Color::rgba(0x00, 0xFF, 0x88, 255))
   );
   assert!(!eng.has_active_element_rules());

   let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn active_backdrop_tracks_dark_and_light_modes() {
   let eng = engine_with_css(
      ".theme-dark { --phencord-bg-blur: 8px; }\n\
       .theme-light { --phencord-bg-blur: 20px; }\n",
   );
   assert_eq!(eng.active_backdrop().and_then(|b| b.blur), Some(8.0));
   assert!(eng.set_active_mode(ThemeMode::Light));
   assert_eq!(eng.active_backdrop().and_then(|b| b.blur), Some(20.0));
}

#[test]
fn reports_phase2_element_rules_and_active_font_faces() {
   use crate::fonts::FontFaceSrc;

   let empty = ThemeEngine::new_empty();
   assert!(!empty.has_active_element_rules());
   assert!(!empty.has_active_font_faces());
   assert!(empty.active_font_faces().is_empty());

   for css in [
      "#card::box { background: #112233; }",
      "#pic::image { opacity: 0.5; }",
      "#btn::icon { color: #ff0000; }",
      "#btn svg { width: 16px; }",
      "#wrap > node { gap: 4px; }",
      ".theme-light { #card::box { opacity: 0.8; } }",
   ] {
      let eng = engine_with_css(css);
      assert!(
         eng.has_active_element_rules(),
         "expected has_active_element_rules() for '{css}'"
      );
      assert!(!eng.has_active_font_faces());
   }

   let font_eng = engine_with_css(
      r#"
@media (prefers-color-scheme: dark) {
   @font-face { font-family: "gg sans"; src: url("fonts/Dark.ttf"); }
}
@media (prefers-color-scheme: light) {
   @font-face { font-family: "gg sans"; src: local("LightFace"); }
}
"#,
   );
   assert!(!font_eng.has_active_element_rules());
   assert!(font_eng.has_active_font_faces());
   let dark_faces = font_eng.active_font_faces();
   assert_eq!(dark_faces.len(), 1);
   assert_eq!(
      dark_faces[0].src,
      FontFaceSrc::File("fonts/Dark.ttf".to_owned())
   );

   assert!(font_eng.set_active_mode(ThemeMode::Light));
   let light_faces = font_eng.active_font_faces();
   assert_eq!(light_faces.len(), 1);
   assert_eq!(
      light_faces[0].src,
      FontFaceSrc::Local("LightFace".to_owned())
   );
}
