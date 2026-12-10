//! Native macOS application menu bar for `Phencord Installer`.
//!
//! `tao` 0.38 does not install a default `NSMenu`, so standard macOS shortcuts (`Cmd+Q`, `Cmd+W`,
//! `Cmd+H`, and `Cmd+C/V/X/A/Z` in text inputs) are otherwise ignored by AppKit. Installing a
//! minimal standard menu bar restores native macOS shortcuts across all keyboard layouts.

use std::ffi::{c_char, c_void, CStr};
use std::ptr;

type Id = *mut c_void;
type Sel = *mut c_void;

const NS_EVENT_MODIFIER_FLAG_SHIFT: usize = 1 << 17;
const NS_EVENT_MODIFIER_FLAG_OPTION: usize = 1 << 19;
const NS_EVENT_MODIFIER_FLAG_COMMAND: usize = 1 << 20;

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    unsafe fn new() -> Self {
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

struct OwnedId(Id);

impl OwnedId {
    fn get(&self) -> Id {
        self.0
    }
}

impl Drop for OwnedId {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let f: unsafe extern "C" fn(Id, Sel) =
                    std::mem::transmute(objc_msgSend as *const ());
                f(self.0, sel(c"release"));
            }
            self.0 = ptr::null_mut();
        }
    }
}

#[inline]
unsafe fn sel(name: &CStr) -> Sel {
    unsafe { sel_registerName(name.as_ptr()) }
}

#[inline]
unsafe fn cls(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

unsafe fn ns_string(text: &CStr) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, *const c_char) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    f(cls(c"NSString"), sel(c"stringWithUTF8String:"), text.as_ptr())
}

unsafe fn alloc_init_menu(title: &CStr) -> OwnedId {
    let alloc: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let init: unsafe extern "C" fn(Id, Sel, Id) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let raw = alloc(cls(c"NSMenu"), sel(c"alloc"));
    OwnedId(init(raw, sel(c"initWithTitle:"), ns_string(title)))
}

unsafe fn add_item(
    menu: Id,
    title: &CStr,
    action: Sel,
    key_equivalent: &CStr,
    modifiers: Option<usize>,
    target: Id,
) {
    let alloc: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let init: unsafe extern "C" fn(Id, Sel, Id, Sel, Id) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let set_mask: unsafe extern "C" fn(Id, Sel, usize) =
        std::mem::transmute(objc_msgSend as *const ());
    let set_target: unsafe extern "C" fn(Id, Sel, Id) =
        std::mem::transmute(objc_msgSend as *const ());
    let add: unsafe extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());

    let raw = alloc(cls(c"NSMenuItem"), sel(c"alloc"));
    let item = OwnedId(init(
        raw,
        sel(c"initWithTitle:action:keyEquivalent:"),
        ns_string(title),
        action,
        ns_string(key_equivalent),
    ));
    if !item.get().is_null() {
        if let Some(mask) = modifiers {
            set_mask(item.get(), sel(c"setKeyEquivalentModifierMask:"), mask);
        }
        if !target.is_null() {
            set_target(item.get(), sel(c"setTarget:"), target);
        }
        add(menu, sel(c"addItem:"), item.get());
    }
}

unsafe fn add_separator(menu: Id) {
    let sep_fn: unsafe extern "C" fn(Id, Sel) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let add: unsafe extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());
    let sep = sep_fn(cls(c"NSMenuItem"), sel(c"separatorItem"));
    if !sep.is_null() {
        add(menu, sel(c"addItem:"), sep);
    }
}

unsafe fn attach_submenu(main_menu: Id, submenu: Id) {
    let alloc: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let init: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let set_sub: unsafe extern "C" fn(Id, Sel, Id) =
        std::mem::transmute(objc_msgSend as *const ());
    let add: unsafe extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());

    let item = OwnedId(init(alloc(cls(c"NSMenuItem"), sel(c"alloc")), sel(c"init")));
    if !item.get().is_null() {
        set_sub(item.get(), sel(c"setSubmenu:"), submenu);
        add(main_menu, sel(c"addItem:"), item.get());
    }
}

/// Installs a standard macOS menu bar (`App`, `File`, `Edit`) on `NSApp` so `Cmd+Q`, `Cmd+W`,
/// `Cmd+H`, and clipboard/undo shortcuts work natively.
pub fn install_default_menu() {
    unsafe {
        let _pool = AutoreleasePool::new();
        let shared_app: unsafe extern "C" fn(Id, Sel) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let ns_app = shared_app(cls(c"NSApplication"), sel(c"sharedApplication"));
        if ns_app.is_null() {
            return;
        }

        let main_menu = alloc_init_menu(c"");

        // Application menu (Phencord Installer)
        let app_menu = alloc_init_menu(c"Phencord Installer");
        add_item(app_menu.get(), c"Hide Phencord Installer", sel(c"hide:"), c"h", None, ns_app);
        add_item(
            app_menu.get(),
            c"Hide Others",
            sel(c"hideOtherApplications:"),
            c"h",
            Some(NS_EVENT_MODIFIER_FLAG_COMMAND | NS_EVENT_MODIFIER_FLAG_OPTION),
            ns_app,
        );
        add_item(
            app_menu.get(),
            c"Show All",
            sel(c"unhideAllApplications:"),
            c"",
            None,
            ns_app,
        );
        add_separator(app_menu.get());
        add_item(
            app_menu.get(),
            c"Quit Phencord Installer",
            sel(c"terminate:"),
            c"q",
            None,
            ns_app,
        );
        attach_submenu(main_menu.get(), app_menu.get());

        // File menu
        let file_menu = alloc_init_menu(c"File");
        add_item(file_menu.get(), c"Close Window", sel(c"performClose:"), c"w", None, ptr::null_mut());
        attach_submenu(main_menu.get(), file_menu.get());

        // Edit menu (enables Cmd+C/V/X/A/Z in WKWebView inputs)
        let edit_menu = alloc_init_menu(c"Edit");
        add_item(edit_menu.get(), c"Undo", sel(c"undo:"), c"z", None, ptr::null_mut());
        add_item(
            edit_menu.get(),
            c"Redo",
            sel(c"redo:"),
            c"z",
            Some(NS_EVENT_MODIFIER_FLAG_COMMAND | NS_EVENT_MODIFIER_FLAG_SHIFT),
            ptr::null_mut(),
        );
        add_separator(edit_menu.get());
        add_item(edit_menu.get(), c"Cut", sel(c"cut:"), c"x", None, ptr::null_mut());
        add_item(edit_menu.get(), c"Copy", sel(c"copy:"), c"c", None, ptr::null_mut());
        add_item(edit_menu.get(), c"Paste", sel(c"paste:"), c"v", None, ptr::null_mut());
        add_item(edit_menu.get(), c"Select All", sel(c"selectAll:"), c"a", None, ptr::null_mut());
        attach_submenu(main_menu.get(), edit_menu.get());

        let set_main_menu: unsafe extern "C" fn(Id, Sel, Id) =
            std::mem::transmute(objc_msgSend as *const ());
        set_main_menu(ns_app, sel(c"setMainMenu:"), main_menu.get());
    }
}
