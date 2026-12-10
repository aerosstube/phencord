//! Native GPUI / Mana widget bindings and Vencord-style Phencord Settings pages
//! rendered directly inside Discord Phoenix's own User Settings window.

mod actions;
mod builder;
mod builder_buttons;
mod builder_cards;
mod builder_inputs;
mod cache;
mod callbacks;
mod dispatch;
mod dispatch_async;
mod modal;
mod modal_fakenitro;
mod modal_plugin;
mod net_backup;
mod os_dialogs;
mod page_backup;
mod page_cloud;
mod page_general;
mod page_plugins;
mod page_themes;
mod page_updater;
mod raw_div;
mod state;
mod style;
mod symbols;
#[cfg(test)]
mod tests;

use phencord_common::PhencordPaths;

#[allow(unused_imports)]
pub use cache::{flush_pending_config_save, invalidate_ui_caches, on_native_input_changed};
pub use modal::build_modal_overlay_element;
#[allow(unused_imports)]
pub use raw_div::{
    intern, noop_drop, RawAnyElement, RawButton, RawDiv, RawImg, RawSelect, RawSwitch, RcFnVtbl,
    RcInner, Scratch, SharedString,
};
#[allow(unused_imports)]
pub use state::{
    clear_notice, close_modal, close_modal_immediate, has_active_modal, has_open_modal, select_tab,
    selected_tab, Tab,
};
pub use symbols::{init, supports_floating_modal};

use builder::Builder;
use cache::cached_config;
use page_backup::render_backup_page;
use page_cloud::render_cloud_page;
use page_general::render_general_page;
use page_plugins::render_plugins_page;
use page_themes::render_themes_page;
use page_updater::render_updater_page;
use state::active_notice_for;
use style::{write_edges_px, write_gap};
use symbols::SYMBOLS;

/// Renders the currently selected Phencord settings tab natively into Discord's `sret: *mut RawAnyElement`.
pub fn render_phencord_page(sret: *mut RawAnyElement) -> bool {
    let Some(sym) = SYMBOLS.get() else {
        return false;
    };
    let b = Builder::new(sym);
    let Ok(paths) = PhencordPaths::resolve() else {
        return false;
    };
    let cfg = cached_config(&paths);

    let mut root = b.flex_col(b.flex(b.raw_div()));
    root = b.style_div(root, |p, st| unsafe {
        write_gap(p, st.gap, 14.0, 14.0);
        // Expand symmetrically inside Phoenix's centered 627pt settings column to match
        // Vencord's ~697pt content width (two 340pt plugin cards + 16pt gap).
        write_edges_px(p, st.margin, 0.0, -35.0, 0.0, -35.0);
        // Breathing room at bottom of scrollable settings pane.
        write_edges_px(p, st.padding, 0.0, 0.0, 44.0, 0.0);
    });

    let tab = selected_tab();
    if let Some(note) = active_notice_for(tab) {
        root = b.push_div(root, b.notice_card(&note));
    }

    root = match tab {
        Tab::General => render_general_page(&b, root, &cfg),
        Tab::Plugins => render_plugins_page(&b, root, &cfg),
        Tab::Themes => render_themes_page(&b, root, &paths, &cfg),
        Tab::Updater => render_updater_page(&b, root, &cfg),
        Tab::Cloud => render_cloud_page(&b, root, &cfg),
        Tab::Backup => render_backup_page(&b, root),
    };

    b.write_any(root, sret);
    true
}
