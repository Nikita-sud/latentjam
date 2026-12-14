// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The menu bar of the app on macOS, with the usual keyboard shortcuts.
//!
//! The window toolkit installs a bare menu of its own (the app menu only) while the app finishes
//! launching. [`install_app_menu`] replaces it and, for the first seconds, puts its menu back if
//! the toolkit's arrives later; it can be called at any time and from any thread. The menu is built on the main thread, and the handler
//! is called there too.
//!
//! A menu shortcut wins over the window, so it also fires while the user types into a text field
//! the toolkit draws. Shortcuts that mean something in a text field are therefore left to the
//! window and their items carry no shortcut here: Space, the single letters (M, S, R, Q, L, N, F),
//! ⌘← and ⌘→ (start and end of the line), ⌘↑ and ⌘↓. For the same reason there is no Edit menu:
//! its ⌘C, ⌘V, ⌘X and ⌘A would be taken from the toolkit's text field and sent to a responder
//! chain that has nobody to answer them.
//!
//! The shortcuts that are here (⌘O, ⌘R, ⌘F, ⌘, and so on) are matched by the system on the key's
//! position, so they also work while a non-Latin keyboard layout is active.

use std::cell::Cell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

const APP_NAME: &str = "LatentJam";

/// The pages of the sidebar, in its order; ⌘1 … ⌘9 open them.
const PAGES: [&str; 9] = [
    "For You",
    "Map",
    "Playlists",
    "Tracks",
    "Albums",
    "Artists",
    "Genres",
    "Folders",
    "Statistics",
];

/// What the user chose in the menu bar (or with its shortcut) that the app itself must do. The
/// rest (quit, hide, minimise, full screen, close) is done by the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// LatentJam > Settings…, ⌘,.
    Settings,
    /// File > Add Music Folder…, ⌘O.
    AddFolder,
    /// File > Refresh Library, ⌘R.
    Refresh,
    /// View > Search, ⌘F.
    Search,
    /// View > Queue.
    Queue,
    /// View > Lyrics.
    Lyrics,
    /// View > Player (the big player, opened or closed).
    BigPlayer,
    /// View > one of the sidebar's pages, 0-based in the sidebar's order, ⌘1 … ⌘9.
    Page(u8),
    /// View > Back, ⌘[.
    Back,
    /// Controls > Play/Pause.
    TogglePlay,
    /// Controls > Next.
    Next,
    /// Controls > Previous.
    Previous,
    /// Controls > Volume Up.
    VolumeUp,
    /// Controls > Volume Down.
    VolumeDown,
    /// Controls > Mute.
    Mute,
    /// Controls > Shuffle.
    Shuffle,
    /// Controls > Repeat.
    Repeat,
    /// Track > Favorite (the playing track).
    Favorite,
    /// Track > Information, ⌘I (the selected tracks).
    Information,
    /// Track > Edit Tags…, ⌘E (the selected tracks).
    EditTags,
}

impl MenuCommand {
    /// The commands that are not pages, in the order of their tags.
    const PLAIN: [MenuCommand; 19] = [
        MenuCommand::Settings,
        MenuCommand::AddFolder,
        MenuCommand::Refresh,
        MenuCommand::Search,
        MenuCommand::Queue,
        MenuCommand::Lyrics,
        MenuCommand::BigPlayer,
        MenuCommand::Back,
        MenuCommand::TogglePlay,
        MenuCommand::Next,
        MenuCommand::Previous,
        MenuCommand::VolumeUp,
        MenuCommand::VolumeDown,
        MenuCommand::Mute,
        MenuCommand::Shuffle,
        MenuCommand::Repeat,
        MenuCommand::Favorite,
        MenuCommand::Information,
        MenuCommand::EditTags,
    ];
    /// Pages are tagged from here up; plain commands from 1.
    const PAGE_TAGS: isize = 100;

    /// The number a menu item carries for this command. Never 0: that is the tag of an item that
    /// was not given one.
    fn tag(self) -> isize {
        match self {
            MenuCommand::Page(n) => Self::PAGE_TAGS + n as isize,
            plain => Self::PLAIN
                .iter()
                .position(|c| *c == plain)
                .map_or(0, |i| i as isize + 1),
        }
    }

    fn from_tag(tag: isize) -> Option<Self> {
        let page = tag - Self::PAGE_TAGS;
        if (0..PAGES.len() as isize).contains(&page) {
            return Some(MenuCommand::Page(page as u8));
        }
        let index = usize::try_from(tag - 1).ok()?;
        Self::PLAIN.get(index).copied()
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

        /// Window > LatentJam: the window back on the screen, as a click on the Dock icon.
        #[unsafe(method(showMainWindow:))]
        fn show_main_window(&self, _sender: &NSMenuItem) {
            super::window::reopen();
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
    own(&app_menu, "Settings…", MenuCommand::Settings, ",");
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
    own(&file, "Refresh Library", MenuCommand::Refresh, "r");
    separator(mtm, &file);
    add(
        mtm,
        &file,
        "Close Window",
        Some(sel!(performClose:)),
        "w",
        cmd,
    );

    // The system adds "Enter Full Screen" to the menu called View.
    let view = submenu(mtm, &bar, "View");
    own(&view, "Search", MenuCommand::Search, "f");
    separator(mtm, &view);
    own(&view, "Queue", MenuCommand::Queue, "");
    own(&view, "Lyrics", MenuCommand::Lyrics, "");
    own(&view, "Player", MenuCommand::BigPlayer, "");
    separator(mtm, &view);
    for (n, page) in PAGES.iter().enumerate() {
        own(
            &view,
            page,
            MenuCommand::Page(n as u8),
            &(n + 1).to_string(),
        );
    }
    separator(mtm, &view);
    own(&view, "Back", MenuCommand::Back, "[");
    // Full screen is the window's own action. Naming the item here gives it ⌃⌘F, the shortcut
    // Mac apps use: the item the system adds by itself to a View menu only has the Globe key
    // one, and ⌃⌘F then does nothing. The system keeps the title in step (Enter / Exit) and
    // adds no second item when one with this action is already there.
    separator(mtm, &view);
    add(
        mtm,
        &view,
        "Enter Full Screen",
        Some(sel!(toggleFullScreen:)),
        "f",
        cmd | NSEventModifierFlags::Control,
    );

    // No shortcuts on these: see the module text.
    let controls = submenu(mtm, &bar, "Controls");
    own(&controls, "Play/Pause", MenuCommand::TogglePlay, "");
    own(&controls, "Next", MenuCommand::Next, "");
    own(&controls, "Previous", MenuCommand::Previous, "");
    separator(mtm, &controls);
    own(&controls, "Volume Up", MenuCommand::VolumeUp, "");
    own(&controls, "Volume Down", MenuCommand::VolumeDown, "");
    own(&controls, "Mute", MenuCommand::Mute, "");
    separator(mtm, &controls);
    own(&controls, "Shuffle", MenuCommand::Shuffle, "");
    own(&controls, "Repeat", MenuCommand::Repeat, "");

    let track = submenu(mtm, &bar, "Track");
    own(&track, "Favorite", MenuCommand::Favorite, "");
    separator(mtm, &track);
    own(&track, "Information", MenuCommand::Information, "i");
    own(&track, "Edit Tags…", MenuCommand::EditTags, "e");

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
    separator(mtm, &window);
    // A window that was closed is not in the list the system keeps at the end of this menu,
    // so the app names its window itself. ⌘0 is what Mac apps with one main window use.
    let main_window = add(
        mtm,
        &window,
        "LatentJam",
        Some(sel!(showMainWindow:)),
        "0",
        cmd,
    );
    // SAFETY: the target answers `showMainWindow:` with one object argument and is leaked below.
    unsafe { main_window.setTarget(Some(&target)) };
    super::window::keep_out_of_window_list();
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
    use super::{MenuCommand, PAGES};

    #[test]
    fn every_command_survives_the_trip_through_a_menu_item_tag() {
        let pages = (0..PAGES.len() as u8).map(MenuCommand::Page);
        let all: Vec<MenuCommand> = MenuCommand::PLAIN.into_iter().chain(pages).collect();
        for command in &all {
            assert_ne!(
                command.tag(),
                0,
                "0 is the tag of an item that was never given one"
            );
            assert_eq!(MenuCommand::from_tag(command.tag()), Some(*command));
        }
        let mut tags: Vec<isize> = all.iter().map(|c| c.tag()).collect();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), all.len(), "two commands share a tag");
    }

    #[test]
    fn a_tag_nobody_gave_is_no_command() {
        assert_eq!(MenuCommand::from_tag(0), None);
        assert_eq!(MenuCommand::from_tag(-1), None);
        assert_eq!(MenuCommand::from_tag(99), None);
        assert_eq!(MenuCommand::from_tag(100 + PAGES.len() as isize), None);
        assert_eq!(MenuCommand::from_tag(isize::MAX), None);
    }

    #[test]
    fn a_page_out_of_the_sidebar_has_a_tag_that_maps_to_nothing() {
        // A page number past the sidebar is not something the menu builds; if one were made, its
        // tag must not come back as another command.
        assert_eq!(
            MenuCommand::from_tag(MenuCommand::Page(PAGES.len() as u8).tag()),
            None
        );
    }
}
