//! The Themes page: the wall with all themes, and links to themes on the web.

use std::sync::PoisonError;

use phencord_common::{
   PhencordConfig,
   PhencordPaths,
};

use super::{
   actions::Action,
   builder::Builder,
   modal_theme::build_theme_info_popup_card,
   page_gallery::render_gallery,
   raw_div::RawDiv,
   state::{
      OPEN_PLUGIN_MODAL,
      PluginModal,
      THEMES_SUBTAB,
      ThemesSubTab,
   },
   style::{
      BtnSize,
      BtnVariant,
      CURSOR_POINTER,
   },
};
use crate::native_input::InputField;

pub(super) fn render_themes_page(
   b: &Builder,
   mut root: RawDiv,
   paths: &PhencordPaths,
   cfg: &PhencordConfig,
) -> RawDiv {
   if !crate::settings::has_overlay_hook() {
      let active_modal = OPEN_PLUGIN_MODAL
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .map(|st| st.modal().clone());
      if let Some(PluginModal::ThemeInfo(fname)) = active_modal {
         let modal = build_theme_info_popup_card(b, paths, cfg, &fname);
         return b.push_div(root, modal);
      }
   }

   let subtab = *THEMES_SUBTAB.lock().unwrap_or_else(PoisonError::into_inner);

   // 1. 1-to-1 Vencord borderless text sub-tabs (no full-width gray border, gap
   //    36px, white active text + 2px blurple bar)
   let mut tab_bar_wrap = b.v_stack(0.0);
   let mut tab_row = b.h_row(36.0, false, false);
   for (idx, lbl, active) in [
      (0u8, "Local Themes", subtab == ThemesSubTab::Local),
      (1u8, "Online Themes", subtab == ThemesSubTab::Online),
   ] {
      let mut item = b.flex_col(b.flex(b.raw_div()));
      item = b.style_div(item, |s| {
         s.padding(2.0, 0.0, 10.0, 0.0);
         if active {
            s.border_widths(0.0, 0.0, 2.0, 0.0);
            s.border_color(b.pal.accent);
         }
         s.cursor(CURSOR_POINTER);
      });
      item = b.push_div(
         item,
         b.text_line(
            lbl,
            15.0,
            Some(if active { 600.0 } else { 500.0 }),
            if active {
               b.pal.text_strong
            } else {
               b.pal.text_muted
            },
         ),
      );
      item = b.on_mouse_down_action(item, Action::SetThemesSubTab(idx));
      tab_row = b.push_div(tab_row, item);
   }
   tab_bar_wrap = b.push_div(tab_bar_wrap, tab_row);
   root = b.push_div(root, tab_bar_wrap);

   match subtab {
      ThemesSubTab::Local => root = render_gallery(b, root, paths, cfg),
      ThemesSubTab::Online => {
         root = b.push_div(
                root,
                b.warning_card(
                    None,
                    "This page is for people who know their way around themes. If it gives you trouble, Local Themes is easier.",
                ),
            );
         let mut hint = b.dark_card(4.0);
         hint = b.push_div(hint, b.card_title("Add links to .theme.css files"));
         hint = b.push_div(hint, b.body_text("Every link goes on a line of its own."));
         hint = b.push_div(
            hint,
            b.body_text(
               "Sync Online Themes saves the files into Local Themes, where you can turn one on.",
            ),
         );
         hint = b.push_div(
            hint,
            b.body_text("@light and @dark in front of a link do nothing."),
         );
         hint = b.push_div(
            hint,
            b.body_text(
               "A link has to open the file itself, like a raw link on GitHub or one on github.io.",
            ),
         );
         root = b.push_div(root, hint);

         let mut on_sec = b.v_stack(8.0);
         on_sec = b.push_div(on_sec, b.section_heading("Online Themes"));

         // 1-to-1 Vencord full-width multi-line textarea (`Enter Theme
         // Links...`, auto-saved line by line)
         let saved_joined = cfg.online_themes.join("\n");
         on_sec = b.push_div(
            on_sec,
            b.text_area(
               InputField::OnlineThemeUrl,
               &saved_joined,
               "Enter Theme Links...",
               240.0,
            ),
         );
         if !cfg.online_themes.is_empty() {
            let mut btns = b.h_row(10.0, false, true);
            btns = b.push_button(
               btns,
               b.button(
                  "pc-on-sync",
                  "Sync Online Themes",
                  BtnVariant::Primary,
                  BtnSize::Md,
                  Action::SyncOnlineThemes,
               ),
            );
            on_sec = b.push_div(on_sec, btns);
         }
         root = b.push_div(root, on_sec);
      },
   }

   root
}
