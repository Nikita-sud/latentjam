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
//!
//! The titles are the window's language ([`MenuTitles`]); [`relabel_app_menu`] changes them in
//! place when the user picks another one. Shortcuts stay as they are in every language.

use std::cell::Cell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

const APP_NAME: &str = "LatentJam";

/// How many pages of the sidebar the View menu lists; ⌘1 … ⌘9 open them.
const PAGES: usize = 9;

/// The menu bar's words, in the window's language. [`Default`] is English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuTitles {
    pub about: String,
    pub settings: String,
    pub services: String,
    pub hide: String,
    pub hide_others: String,
    pub show_all: String,
    pub quit: String,
    pub file: String,
    pub add_folder: String,
    pub refresh: String,
    pub close_window: String,
    pub view: String,
    pub search: String,
    pub queue: String,
    pub lyrics: String,
    pub player: String,
    /// The sidebar's pages, in its order.
    pub pages: [String; PAGES],
    pub back: String,
    pub full_screen: String,
    pub controls: String,
    pub play_pause: String,
    pub next: String,
    pub previous: String,
    pub volume_up: String,
    pub volume_down: String,
    pub mute: String,
    pub shuffle: String,
    pub repeat: String,
    pub track: String,
    pub favorite: String,
    pub information: String,
    pub edit_tags: String,
    pub window: String,
    pub minimize: String,
    pub zoom: String,
    pub bring_all_to_front: String,
}

impl Default for MenuTitles {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        MenuTitles {
            about: format!("About {APP_NAME}"),
            settings: s("Settings…"),
            services: s("Services"),
            hide: format!("Hide {APP_NAME}"),
            hide_others: s("Hide Others"),
            show_all: s("Show All"),
            quit: format!("Quit {APP_NAME}"),
            file: s("File"),
            add_folder: s("Add Music Folder…"),
            refresh: s("Refresh Library"),
            close_window: s("Close Window"),
            view: s("View"),
            search: s("Search"),
            queue: s("Queue"),
            lyrics: s("Lyrics"),
            player: s("Player"),
            pages: [
                "For You",
                "Map",
                "Playlists",
                "Tracks",
                "Albums",
                "Artists",
                "Genres",
                "Folders",
                "Statistics",
            ]
            .map(s),
            back: s("Back"),
            full_screen: s("Enter Full Screen"),
            controls: s("Controls"),
            play_pause: s("Play/Pause"),
            next: s("Next"),
            previous: s("Previous"),
            volume_up: s("Volume Up"),
            volume_down: s("Volume Down"),
            mute: s("Mute"),
            shuffle: s("Shuffle"),
            repeat: s("Repeat"),
            track: s("Track"),
            favorite: s("Favorite"),
            information: s("Information"),
            edit_tags: s("Edit Tags…"),
            window: s("Window"),
            minimize: s("Minimize"),
            zoom: s("Zoom"),
            bring_all_to_front: s("Bring All to Front"),
        }
    }
}

/// Which of [`MenuTitles`] an item shows.
type Pick = for<'a> fn(&'a MenuTitles) -> &'a str;

#[derive(Clone, Copy)]
enum Word {
    Field(Pick),
    Page(usize),
}

impl Word {
    fn of(self, t: &MenuTitles) -> &str {
        match self {
            Word::Field(pick) => pick(t),
            Word::Page(n) => &t.pages[n],
        }
    }
}

thread_local! {
    /// The items with a title of the app's, and the submenu each opens (0 when none), on the main
    /// thread where they were made. They are never removed from their menus, which are leaked.
    static LABELLED: std::cell::RefCell<Vec<(usize, usize, Word)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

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
        if (0..PAGES as isize).contains(&page) {
            return Some(MenuCommand::Page(page as u8));
        }
        let index = usize::try_from(tag - 1).ok()?;
        Self::PLAIN.get(index).copied()
    }
}

/// Replaces the menu bar with the app's own. See the module text.
pub fn install_app_menu(titles: MenuTitles, handler: impl Fn(MenuCommand) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            // One window, no tabs: without this the system adds "Show Tab Bar", "Merge All
            // Windows" and the like to the Window menu.
            // SAFETY: a class property of NSWindow taking a BOOL, set on the main thread.
            let _: () = unsafe {
                msg_send![objc2::class!(NSWindow), setAllowsAutomaticWindowTabbing: false]
            };
            let menus = build(mtm, &titles, Box::new(handler));
            menus.install(mtm);
            keep_installed(menus, GUARD_CHECKS);
        }
    });
}

/// Gives the menu bar's items new titles (another language); from any thread. The system's own
/// items (the Services list, the window list, the full-screen item's Enter/Exit once toggled)
/// keep the system's words.
pub fn relabel_app_menu(titles: MenuTitles) {
    DispatchQueue::main().exec_async(move || {
        if MainThreadMarker::new().is_none() {
            return;
        }
        LABELLED.with(|l| {
            for &(item, menu, word) in l.borrow().iter() {
                let title = NSString::from_str(word.of(&titles));
                // SAFETY: the addresses are of items and menus kept by the leaked menu bar (see
                // `LABELLED`), used on the main thread they were made on.
                unsafe {
                    (*(item as *const NSMenuItem)).setTitle(&title);
                    if menu != 0 {
                        (*(menu as *const NSMenu)).setTitle(&title);
                    }
                }
            }
        });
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
            // A shortcut held down does its work once.
            if key_repeats(self.mtm()) {
                return;
            }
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

/// The event being handled is a key held down that the system repeats.
fn key_repeats(mtm: MainThreadMarker) -> bool {
    // Only a key event may be asked whether it is a repeat.
    NSApplication::sharedApplication(mtm)
        .currentEvent()
        .is_some_and(|e| e.r#type() == NSEventType::KeyDown && e.isARepeat())
}

fn build(mtm: MainThreadMarker, t: &MenuTitles, handler: Box<dyn Fn(MenuCommand)>) -> Menus {
    let target = mtm.alloc::<MenuTarget>().set_ivars(Ivars {
        handler,
        busy: Cell::new(false),
    });
    // SAFETY: the plain NSObject initialiser.
    let target: Retained<MenuTarget> = unsafe { msg_send![super(target), init] };

    let cmd = NSEventModifierFlags::Command;
    let mut labelled: Vec<(usize, usize, Word)> = Vec::new();
    let mut note = |item: &NSMenuItem, menu: Option<&NSMenu>, word: Word| {
        labelled.push((
            item as *const NSMenuItem as usize,
            menu.map_or(0, |m| m as *const NSMenu as usize),
            word,
        ));
    };
    let own = |menu: &NSMenu, word: Word, command: MenuCommand, key: &str| {
        let item = add(mtm, menu, word.of(t), Some(sel!(menuCommand:)), key, cmd);
        item.setTag(command.tag());
        // SAFETY: the target answers `menuCommand:` with one object argument. A menu item does
        // not keep its target alive; the target is leaked below and so outlives every item.
        unsafe { item.setTarget(Some(&target)) };
        item
    };
    let f = |pick: Pick| Word::Field(pick);

    let bar = NSMenu::new(mtm);
    // Each item named here is noted with the word it shows, for `relabel_app_menu`.
    macro_rules! sub {
        ($parent:expr, $pick:expr) => {{
            let word = f($pick);
            let (item, menu) = submenu(mtm, $parent, word.of(t));
            note(&item, Some(&menu), word);
            menu
        }};
    }
    macro_rules! mine {
        ($menu:expr, $pick:expr, $command:expr, $key:expr) => {{
            let word = f($pick);
            let item = own($menu, word, $command, $key);
            note(&item, None, word);
        }};
    }
    macro_rules! system {
        ($menu:expr, $pick:expr, $action:expr, $key:expr, $mods:expr) => {{
            let word = f($pick);
            let item = add(mtm, $menu, word.of(t), Some($action), $key, $mods);
            note(&item, None, word);
            item
        }};
    }

    let (_, app_menu) = submenu(mtm, &bar, APP_NAME);
    system!(
        &app_menu,
        |t| &t.about,
        sel!(orderFrontStandardAboutPanel:),
        "",
        cmd
    );
    separator(mtm, &app_menu);
    mine!(&app_menu, |t| &t.settings, MenuCommand::Settings, ",");
    separator(mtm, &app_menu);
    let services = sub!(&app_menu, |t| &t.services);
    separator(mtm, &app_menu);
    system!(&app_menu, |t| &t.hide, sel!(hide:), "h", cmd);
    system!(
        &app_menu,
        |t| &t.hide_others,
        sel!(hideOtherApplications:),
        "h",
        cmd | NSEventModifierFlags::Option
    );
    system!(
        &app_menu,
        |t| &t.show_all,
        sel!(unhideAllApplications:),
        "",
        cmd
    );
    separator(mtm, &app_menu);
    system!(&app_menu, |t| &t.quit, sel!(terminate:), "q", cmd);

    let file = sub!(&bar, |t| &t.file);
    mine!(&file, |t| &t.add_folder, MenuCommand::AddFolder, "o");
    mine!(&file, |t| &t.refresh, MenuCommand::Refresh, "r");
    separator(mtm, &file);
    system!(&file, |t| &t.close_window, sel!(performClose:), "w", cmd);

    // The system adds "Enter Full Screen" to the menu called View (in English: the menu's
    // title is not how it finds it, the item below with the action is).
    let view = sub!(&bar, |t| &t.view);
    mine!(&view, |t| &t.search, MenuCommand::Search, "f");
    separator(mtm, &view);
    mine!(&view, |t| &t.queue, MenuCommand::Queue, "");
    mine!(&view, |t| &t.lyrics, MenuCommand::Lyrics, "");
    mine!(&view, |t| &t.player, MenuCommand::BigPlayer, "");
    separator(mtm, &view);
    for n in 0..PAGES {
        let item = own(
            &view,
            Word::Page(n),
            MenuCommand::Page(n as u8),
            &(n + 1).to_string(),
        );
        note(&item, None, Word::Page(n));
    }
    separator(mtm, &view);
    mine!(&view, |t| &t.back, MenuCommand::Back, "[");
    // Full screen is the window's own action. Naming the item here gives it ⌃⌘F, the shortcut
    // Mac apps use: the item the system adds by itself to a View menu only has the Globe key
    // one, and ⌃⌘F then does nothing. The system keeps the title in step (Enter / Exit) and
    // adds no second item when one with this action is already there.
    separator(mtm, &view);
    system!(
        &view,
        |t| &t.full_screen,
        sel!(toggleFullScreen:),
        "f",
        cmd | NSEventModifierFlags::Control
    );

    // No shortcuts on these: see the module text.
    let controls = sub!(&bar, |t| &t.controls);
    mine!(&controls, |t| &t.play_pause, MenuCommand::TogglePlay, "");
    mine!(&controls, |t| &t.next, MenuCommand::Next, "");
    mine!(&controls, |t| &t.previous, MenuCommand::Previous, "");
    separator(mtm, &controls);
    mine!(&controls, |t| &t.volume_up, MenuCommand::VolumeUp, "");
    mine!(&controls, |t| &t.volume_down, MenuCommand::VolumeDown, "");
    mine!(&controls, |t| &t.mute, MenuCommand::Mute, "");
    separator(mtm, &controls);
    mine!(&controls, |t| &t.shuffle, MenuCommand::Shuffle, "");
    mine!(&controls, |t| &t.repeat, MenuCommand::Repeat, "");

    let track = sub!(&bar, |t| &t.track);
    mine!(&track, |t| &t.favorite, MenuCommand::Favorite, "");
    separator(mtm, &track);
    mine!(&track, |t| &t.information, MenuCommand::Information, "i");
    mine!(&track, |t| &t.edit_tags, MenuCommand::EditTags, "e");

    let window = sub!(&bar, |t| &t.window);
    system!(
        &window,
        |t| &t.minimize,
        sel!(performMiniaturize:),
        "m",
        cmd
    );
    system!(&window, |t| &t.zoom, sel!(performZoom:), "", cmd);
    separator(mtm, &window);
    // A window that was closed is not in the list the system keeps at the end of this menu,
    // so the app names its window itself. ⌘0 is what Mac apps with one main window use.
    let main_window = add(
        mtm,
        &window,
        APP_NAME,
        Some(sel!(showMainWindow:)),
        "0",
        cmd,
    );
    // SAFETY: the target answers `showMainWindow:` with one object argument and is leaked below.
    unsafe { main_window.setTarget(Some(&target)) };
    super::window::keep_out_of_window_list();
    separator(mtm, &window);
    system!(
        &window,
        |t| &t.bring_all_to_front,
        sel!(arrangeInFront:),
        "",
        cmd
    );
    LABELLED.with(|l| *l.borrow_mut() = labelled);

    // The target and the menus live as long as the process.
    let _ = Retained::into_raw(target);
    Menus {
        bar: Retained::into_raw(bar) as usize,
        services: Retained::into_raw(services) as usize,
        window: Retained::into_raw(window) as usize,
    }
}

fn submenu(
    mtm: MainThreadMarker,
    parent: &NSMenu,
    title: &str,
) -> (Retained<NSMenuItem>, Retained<NSMenu>) {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(mtm.alloc(), &title);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title);
    item.setSubmenu(Some(&menu));
    parent.addItem(&item);
    (item, menu)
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
        let pages = (0..PAGES as u8).map(MenuCommand::Page);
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
        assert_eq!(MenuCommand::from_tag(100 + PAGES as isize), None);
        assert_eq!(MenuCommand::from_tag(isize::MAX), None);
    }

    #[test]
    fn a_page_out_of_the_sidebar_has_a_tag_that_maps_to_nothing() {
        // A page number past the sidebar is not something the menu builds; if one were made, its
        // tag must not come back as another command.
        assert_eq!(
            MenuCommand::from_tag(MenuCommand::Page(PAGES as u8).tag()),
            None
        );
    }
}
