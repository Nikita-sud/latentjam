// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The menu bar of the app on macOS, with the usual keyboard shortcuts.
//!
//! The window toolkit installs a bare menu of its own (the app menu only) while the app finishes
//! launching. [`install_app_menu`] replaces it and, for the first seconds, puts its menu back if
//! the toolkit's arrives later; it can be called at any time and from any thread. The menu is built on the main thread, and the handler
//! is called there too.
//!
//! Space is deliberately not a menu shortcut: a menu shortcut wins over the window, so it would
//! also fire while the user types a space into a search field drawn by the toolkit. The window
//! is the place for Space. The same will hold for ⌘← and ⌘→ (Previous, Next) once the window has
//! a text field: they are also "start of line" and "end of line" there.

use std::cell::Cell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

const APP_NAME: &str = "LatentJam";

/// What the user chose in the menu bar (or with its shortcut) that the app itself must do. The
/// rest (quit, hide, minimise, full screen, close) is done by the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// File > Add Music Folder…, ⌘O.
    AddFolder,
    /// Controls > Play/Pause.
    TogglePlay,
    /// Controls > Next, ⌘→.
    Next,
    /// Controls > Previous, ⌘←.
    Previous,
}

impl MenuCommand {
    const ALL: [MenuCommand; 4] = [
        MenuCommand::AddFolder,
        MenuCommand::TogglePlay,
        MenuCommand::Next,
        MenuCommand::Previous,
    ];

    fn tag(self) -> isize {
        self as isize + 1
    }

    fn from_tag(tag: isize) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.tag() == tag)
    }
}

/// Replaces the menu bar with the app's own. See the module text.
pub fn install_app_menu(handler: impl Fn(MenuCommand) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            // One window, no tabs: without this the system adds "Show Tab Bar", "Merge All
            // Windows" and the like to the Window menu.
            // SAFETY: a class property of NSWindow taking a BOOL, set on the main thread.
            let _: () = unsafe {
                msg_send![objc2::class!(NSWindow), setAllowsAutomaticWindowTabbing: false]
            };
            let menus = build(mtm, Box::new(handler));
            menus.install(mtm);
            keep_installed(menus, GUARD_CHECKS);
        }
    });
}

/// The toolkit puts its own menu in at some point of the launch, which may be after this one.
/// There is no signal for "the toolkit is done" ("the app has finished launching" is reported
/// before it), so for the first seconds the menu is checked this many times, [`GUARD_EVERY`]
/// apart, and put back if something replaced it.
const GUARD_CHECKS: u32 = 60;
const GUARD_EVERY: Duration = Duration::from_millis(50);

/// The menus as addresses, so the guard's timer can carry them. They are leaked, so the
/// addresses stay valid; they are only turned back into menus on the main thread.
#[derive(Clone, Copy)]
struct Menus {
    bar: usize,
    services: usize,
    window: usize,
}

impl Menus {
    fn install(self, mtm: MainThreadMarker) {
        // SAFETY: the three addresses are leaked `NSMenu`s (see `build`), and `mtm` proves this
        // is the main thread.
        let (bar, services, window) = unsafe {
            (
                &*(self.bar as *const NSMenu),
                &*(self.services as *const NSMenu),
                &*(self.window as *const NSMenu),
            )
        };
        let app = NSApplication::sharedApplication(mtm);
        app.setMainMenu(Some(bar));
        app.setServicesMenu(Some(services));
        app.setWindowsMenu(Some(window));
    }

    fn is_installed(self, mtm: MainThreadMarker) -> bool {
        NSApplication::sharedApplication(mtm)
            .mainMenu()
            .is_some_and(|m| Retained::as_ptr(&m) as usize == self.bar)
    }
}

fn keep_installed(menus: Menus, checks_left: u32) {
    if checks_left == 0 {
        return;
    }
    let Ok(when) = DispatchTime::try_from(GUARD_EVERY) else {
        return;
    };
    let _ = DispatchQueue::main().after(when, move || {
        if let Some(mtm) = MainThreadMarker::new() {
            if !menus.is_installed(mtm) {
                menus.install(mtm);
            }
            keep_installed(menus, checks_left - 1);
        }
    });
}

struct Ivars {
    handler: Box<dyn Fn(MenuCommand)>,
    // A handler that opens a dialog runs the event loop again; a second menu choice made in that
    // time is dropped instead of re-entering the handler.
    busy: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LJMenuTarget"]
    #[ivars = Ivars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(menuCommand:))]
        fn menu_command(&self, sender: &NSMenuItem) {
            let Some(command) = MenuCommand::from_tag(sender.tag()) else {
                return;
            };
            let ivars = self.ivars();
            if ivars.busy.replace(true) {
                return;
            }
            (ivars.handler)(command);
            ivars.busy.set(false);
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}
);

fn build(mtm: MainThreadMarker, handler: Box<dyn Fn(MenuCommand)>) -> Menus {
    let target = mtm.alloc::<MenuTarget>().set_ivars(Ivars {
        handler,
        busy: Cell::new(false),
    });
    // SAFETY: the plain NSObject initialiser.
    let target: Retained<MenuTarget> = unsafe { msg_send![super(target), init] };

    let cmd = NSEventModifierFlags::Command;
    let own = |menu: &NSMenu, title: &str, command: MenuCommand, key: &str| {
        let item = add(mtm, menu, title, Some(sel!(menuCommand:)), key, cmd);
        item.setTag(command.tag());
        // SAFETY: the target answers `menuCommand:` with one object argument. A menu item does
        // not keep its target alive; the target is leaked below and so outlives every item.
        unsafe { item.setTarget(Some(&target)) };
    };

    let bar = NSMenu::new(mtm);

    let app_menu = submenu(mtm, &bar, APP_NAME);
    add(
        mtm,
        &app_menu,
        &format!("About {APP_NAME}"),
        Some(sel!(orderFrontStandardAboutPanel:)),
        "",
        cmd,
    );
    separator(mtm, &app_menu);
    let services = submenu(mtm, &app_menu, "Services");
    separator(mtm, &app_menu);
    add(
        mtm,
        &app_menu,
        &format!("Hide {APP_NAME}"),
        Some(sel!(hide:)),
        "h",
        cmd,
    );
    add(
        mtm,
        &app_menu,
        "Hide Others",
        Some(sel!(hideOtherApplications:)),
        "h",
        cmd | NSEventModifierFlags::Option,
    );
    add(
        mtm,
        &app_menu,
        "Show All",
        Some(sel!(unhideAllApplications:)),
        "",
        cmd,
    );
    separator(mtm, &app_menu);
    add(
        mtm,
        &app_menu,
        &format!("Quit {APP_NAME}"),
        Some(sel!(terminate:)),
        "q",
        cmd,
    );

    let file = submenu(mtm, &bar, "File");
    own(&file, "Add Music Folder…", MenuCommand::AddFolder, "o");
    separator(mtm, &file);
    add(
        mtm,
        &file,
        "Close Window",
        Some(sel!(performClose:)),
        "w",
        cmd,
    );

    let controls = submenu(mtm, &bar, "Controls");
    own(&controls, "Play/Pause", MenuCommand::TogglePlay, "");
    // The arrow keys as AppKit names them (NSRightArrowFunctionKey, NSLeftArrowFunctionKey).
    own(&controls, "Next", MenuCommand::Next, "\u{F703}");
    own(&controls, "Previous", MenuCommand::Previous, "\u{F702}");

    let window = submenu(mtm, &bar, "Window");
    add(
        mtm,
        &window,
        "Minimize",
        Some(sel!(performMiniaturize:)),
        "m",
        cmd,
    );
    add(mtm, &window, "Zoom", Some(sel!(performZoom:)), "", cmd);
    // The system adds "Enter Full Screen" to this menu itself.
    separator(mtm, &window);
    add(
        mtm,
        &window,
        "Bring All to Front",
        Some(sel!(arrangeInFront:)),
        "",
        cmd,
    );

    // The target and the menus live as long as the process.
    let _ = Retained::into_raw(target);
    Menus {
        bar: Retained::into_raw(bar) as usize,
        services: Retained::into_raw(services) as usize,
        window: Retained::into_raw(window) as usize,
    }
}

fn submenu(mtm: MainThreadMarker, parent: &NSMenu, title: &str) -> Retained<NSMenu> {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(mtm.alloc(), &title);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title);
    item.setSubmenu(Some(&menu));
    parent.addItem(&item);
    menu
}

fn add(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    title: &str,
    action: Option<Sel>,
    key: &str,
    modifiers: NSEventModifierFlags,
) -> Retained<NSMenuItem> {
    // SAFETY: every action used here takes the sender as its one argument, and is sent to the
    // item's target or, without one, along the responder chain, which ignores what it does not
    // implement.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    if !key.is_empty() {
        item.setKeyEquivalentModifierMask(modifiers);
    }
    menu.addItem(&item);
    item
}

fn separator(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(mtm));
}

#[cfg(test)]
mod tests {
    use super::MenuCommand;

    #[test]
    fn every_command_survives_the_trip_through_a_menu_item_tag() {
        for command in MenuCommand::ALL {
            assert_ne!(
                command.tag(),
                0,
                "0 is the tag of an item that was never given one"
            );
            assert_eq!(MenuCommand::from_tag(command.tag()), Some(command));
        }
        assert_eq!(MenuCommand::from_tag(0), None);
        assert_eq!(MenuCommand::from_tag(99), None);
    }
}
