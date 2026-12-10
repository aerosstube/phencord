//! Native macOS application menu bar for `Phencord Installer`.
//!
//! `tao` 0.38 does not install a default `NSMenu`, so standard macOS shortcuts (`Cmd+Q`, `Cmd+W`,
//! `Cmd+H`, and `Cmd+C/V/X/A/Z` in text inputs) are otherwise ignored by AppKit. Building the
//! standard menu bar via `muda` restores native macOS shortcuts across all keyboard layouts
//! without any `unsafe` code in this crate.

use std::cell::RefCell;

use muda::{Menu, PredefinedMenuItem, Submenu};

thread_local! {
    static APP_MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

/// Installs a standard macOS menu bar (`App`, `File`, `Edit`) on `NSApp` so `Cmd+Q`, `Cmd+W`,
/// `Cmd+H`, and clipboard/undo shortcuts work natively.
pub fn install_default_menu() {
    let menu = Menu::new();

    let app_menu = Submenu::with_items(
        "Phencord Installer",
        true,
        &[
            &PredefinedMenuItem::hide(Some("Hide Phencord Installer")),
            &PredefinedMenuItem::hide_others(Some("Hide Others")),
            &PredefinedMenuItem::show_all(Some("Show All")),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(Some("Quit Phencord Installer")),
        ],
    );
    let file_menu = Submenu::with_items(
        "File",
        true,
        &[&PredefinedMenuItem::close_window(Some("Close Window"))],
    );
    let edit_menu = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(Some("Undo")),
            &PredefinedMenuItem::redo(Some("Redo")),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(Some("Cut")),
            &PredefinedMenuItem::copy(Some("Copy")),
            &PredefinedMenuItem::paste(Some("Paste")),
            &PredefinedMenuItem::select_all(Some("Select All")),
        ],
    );

    if let (Ok(app), Ok(file), Ok(edit)) = (app_menu, file_menu, edit_menu) {
        let _ = menu.append_items(&[&app, &file, &edit]);
        menu.init_for_nsapp();
        APP_MENU.with(|slot| {
            *slot.borrow_mut() = Some(menu);
        });
    }
}
