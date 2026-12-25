//! The wallpaper behind Discord: the one the theme brings, changed by the
//! user's settings, and what the surfaces above it have to know.

use std::sync::{
   Mutex,
   PoisonError,
   atomic::{
      AtomicBool,
      AtomicU32,
      Ordering,
   },
};

use phencord_common::{
   BackdropConfig,
   PhencordConfig,
   PhencordPaths,
   config::BackdropTweak,
   health::{
      self,
      HookState,
   },
};
use phencord_themes::ThemeEngine;

use crate::{
   native_input,
   theme_hook,
};

static EFFECTIVE_BG_ENABLED: AtomicBool = AtomicBool::new(false);
static EFFECTIVE_BG_OPACITY_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000);
static BACKDROP_SYNC_LOCK: Mutex<()> = Mutex::new(());
/// The user's changes to the wallpaper of the theme that is on.
static BACKDROP_TWEAK: Mutex<BackdropTweak> = Mutex::new(BackdropTweak {
   hidden:          false,
   dim:             None,
   surface_opacity: None,
   blur:            None,
   fit:             None,
   snow:            None,
});
static LAST_BACKDROP_STATE: Mutex<Option<(PhencordPaths, BackdropConfig, Option<BackdropConfig>)>> =
   Mutex::new(None);

/// Serializes backdrop drawn/config state into `ThemeEngine`, `theme_hook`, and
/// health status so concurrent config reloads and async backdrop callbacks
/// never publish stale transparency.
fn sync_theme_state(refresh_ui: bool) {
   {
      let _guard = BACKDROP_SYNC_LOCK
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      let enabled = EFFECTIVE_BG_ENABLED.load(Ordering::Acquire);
      let opacity = f32::from_bits(EFFECTIVE_BG_OPACITY_BITS.load(Ordering::Acquire));
      let drawn = phencord_backdrop::is_drawn();
      let active_transparent = enabled && drawn;
      ThemeEngine::global().set_backdrop_drawn(active_transparent);
      theme_hook::notify_config_changed(active_transparent);
      crate::theme_paint::backdrop::set_opacity(opacity);
      let (state, detail) = if enabled {
         (HookState::Active, format!("enabled (drawn={drawn})"))
      } else {
         (HookState::Skipped, "disabled in config".to_owned())
      };
      health::set_subsystem("backdrop", state, detail);
      crate::window_backdrop::sync(active_transparent);
      crate::ui_tap::sync_backdrop(active_transparent);
   }
   if refresh_ui {
      native_input::schedule_ui_refresh();
   }
}

/// Re-notifies `theme_hook` using the last merged config + live backdrop drawn
/// state so lightweight plugin setting edits do not clobber `--phencord-bg-*`
/// transparency.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn tell_theme_hook() {
   let _guard = BACKDROP_SYNC_LOCK
      .lock()
      .unwrap_or_else(PoisonError::into_inner);
   let enabled = EFFECTIVE_BG_ENABLED.load(Ordering::Acquire);
   theme_hook::notify_config_changed(enabled && phencord_backdrop::is_drawn());
}

pub(crate) fn on_drawn_changed(_drawn: bool) {
   sync_theme_state(true);
}

/// Shows the wallpaper that `config` asks for, or none.
pub(crate) fn apply_config(paths: &PhencordPaths, config: &PhencordConfig) {
   *BACKDROP_TWEAK
      .lock()
      .unwrap_or_else(PoisonError::into_inner) = config
      .active_theme
      .as_ref()
      .and_then(|theme| config.theme_backdrops.get(theme))
      .copied()
      .unwrap_or_default();
   apply_for_active_mode(paths, &config.backdrop, false, true);
}

/// The colors that Discord wears now, for our own window over it.
pub(crate) fn card_look() -> phencord_backdrop::toast::Look {
   let palette = theme_hook::live_palette();
   let plain = |[h, s, l, _]: theme_hook::Hsla| {
      let color = theme_hook::hsla_to_rgb_u32([h, s, l, 1.0]).unwrap_or_default();
      let [_, red, green, blue] = color.to_be_bytes();
      [red, green, blue]
   };
   phencord_backdrop::toast::Look {
      card:      plain(palette.modal_bg),
      strong:    plain(palette.text_strong),
      text:      plain(palette.text_primary),
      muted:     plain(palette.text_muted),
      accent:    plain(palette.accent),
      on_accent: plain(palette.on_accent),
   }
}

/// The wallpaper with its settings, also while it is hidden. `None` when there
/// is no picture.
pub(crate) fn shown() -> Option<BackdropConfig> {
   let guard = LAST_BACKDROP_STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner);
   let (_, _, last) = guard.as_ref()?;
   last.clone().filter(|backdrop| {
      backdrop
         .image
         .as_deref()
         .is_some_and(|image| !image.is_empty())
   })
}

/// Re-evaluates `--phencord-bg-*` overrides for the active Dark/Light mode
/// after Discord switches appearance mode, applying changes only when the
/// merged backdrop config differs from the last applied one.
pub(crate) fn reapply_for_active_mode() {
   let snapshot = {
      let guard = LAST_BACKDROP_STATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      guard.as_ref().map(|(p, base, _)| (p.clone(), base.clone()))
   };
   if let Some((paths, base_bg)) = snapshot {
      if crate::theme_fonts::sync(&paths) {
         crate::ui_tap::request_theme_repaint();
      }
      apply_for_active_mode(&paths, &base_bg, true, false);
   }
}

fn apply_for_active_mode(
   paths: &PhencordPaths,
   base_bg: &BackdropConfig,
   refresh_ui: bool,
   force_apply: bool,
) {
   // Merge active-mode `--phencord-bg-*` overrides with explicit `config.json`
   // backdrop settings.
   let mut effective_bg = base_bg.clone();
   if let Some(bg) = ThemeEngine::global().active_backdrop() {
      if effective_bg.image.is_none() {
         if let Some(ref img) = bg.image {
            let trimmed = img.trim();
            if !trimmed.is_empty() && paths.resolve_contained(trimmed).is_some() {
               effective_bg.image = Some(trimmed.to_owned());
               effective_bg.enabled = true;
            } else if !trimmed.is_empty() {
               log::warn!(
                  "backdrop: ignored theme --phencord-bg-image outside Phencord root: {trimmed}"
               );
            }
         }
      }
      if let Some(blur) = bg.blur {
         if effective_bg.blur == 0.0 {
            effective_bg.blur = blur;
         }
      }
      if let Some(dim) = bg.dim {
         effective_bg.dim = dim;
      }
      if let Some(op) = bg.opacity {
         effective_bg.surface_opacity = op;
      }
      if let Some(fit) = bg.fit {
         effective_bg.fit = fit;
      }
      if let Some(snow) = bg.snow {
         effective_bg.snow = snow && !phencord_backdrop::prefers_less_motion();
      }
   }
   BACKDROP_TWEAK
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .apply(&mut effective_bg);

   {
      let mut state = LAST_BACKDROP_STATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      let unchanged = !force_apply
         && state
            .as_ref()
            .and_then(|(_, _, last)| last.as_ref())
            .is_some_and(|last| last == &effective_bg);
      *state = Some((paths.clone(), base_bg.clone(), Some(effective_bg.clone())));
      if unchanged {
         return;
      }
   }

   {
      let _guard = BACKDROP_SYNC_LOCK
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      EFFECTIVE_BG_ENABLED.store(effective_bg.enabled, Ordering::Release);
      EFFECTIVE_BG_OPACITY_BITS.store(effective_bg.surface_opacity.to_bits(), Ordering::Release);
   }
   match phencord_backdrop::apply(paths, &effective_bg) {
      Ok(()) => sync_theme_state(refresh_ui),
      Err(e) => {
         log::warn!("backdrop: apply failed: {e}");
         let _guard = BACKDROP_SYNC_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
         EFFECTIVE_BG_ENABLED.store(false, Ordering::Release);
         ThemeEngine::global().set_backdrop_drawn(false);
         theme_hook::notify_config_changed(false);
         health::set_subsystem("backdrop", HookState::Failed, e.to_string());
      },
   }
}
