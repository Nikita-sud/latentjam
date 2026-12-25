// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/.../app/AppSettings.kt (`PageLayout`, `StartPage`, `startPageFromPersisted`),
// PageReorder.kt (`reorderPageAfterDrop`), BrowsePages.kt (`resolveActiveBrowsePage`) and
// SettingsScreens.kt `PagesSettings`.

//! Settings → Pages: the order of the sidebar's pages and the page the window opens on, kept in
//! the phone's stored forms so a backup carries them both ways.
//!
//! The phone can also switch pages off; the desktop shows every page (its sidebar has room for
//! all nine), so the switches are left out. The pages the phone hides are kept as they came and
//! go back in the next backup.

use iced::widget::operation;
use iced::Task;
use lj_backup::settings::{PageLayout, StartPage};

use super::{App, Message, Page};
use crate::settings::Settings;
use crate::strings as s;

/// What Settings → Pages asks for.
#[derive(Clone, Debug)]
pub enum Po {
    /// A page `offset` places along (its arrows, Alt+↑/↓).
    Move(StartPage, i32),
    /// A row clicked: the one Alt+↑/↓ moves.
    Choose(StartPage),
    /// The drag list: a row lifted, dropped, the list scrolled under it, the drag let go.
    Lift(usize),
    Drop(usize, usize),
    Scroll(f32),
    Cancel,
    /// The page the window opens on.
    Opens(StartPage),
    /// The phone's "Reset pages": the default order and Tracks.
    Reset,
}

/// What the page holds while it is open.
#[derive(Debug, Default)]
pub struct PageState {
    /// The row Alt+↑/↓ moves.
    pub chosen: Option<StartPage>,
    /// The row being dragged.
    pub lifted: Option<usize>,
}

/// The phone's never-changed opening page (AppSettings.kt:156 `startPageFromPersisted`).
pub const DEFAULT_START_PAGE: StartPage = StartPage::Tracks;

pub fn page_of(p: StartPage) -> Page {
    match p {
        StartPage::ForYou => Page::ForYou,
        StartPage::Map => Page::Map,
        StartPage::Playlists => Page::Playlists,
        StartPage::Tracks => Page::Tracks,
        StartPage::Albums => Page::Albums,
        StartPage::Artists => Page::Artists,
        StartPage::Genres => Page::Genres,
        StartPage::Folders => Page::Folders,
        StartPage::Statistics => Page::Statistics,
    }
}

pub fn name_of(p: StartPage) -> &'static str {
    match p {
        StartPage::ForYou => s::tab_for_you(),
        StartPage::Map => s::tab_map(),
        StartPage::Playlists => s::tab_playlists(),
        StartPage::Tracks => s::tab_tracks(),
        StartPage::Albums => s::tab_albums(),
        StartPage::Artists => s::tab_artists(),
        StartPage::Genres => s::tab_genres(),
        StartPage::Folders => s::tab_folders(),
        StartPage::Statistics => s::tab_statistics(),
    }
}

/// The stored layout, the phone's default when none was saved or it does not read
/// (AppSettings.kt:33-36: every page in order, Map and Statistics switched off).
pub fn layout(st: &Settings) -> PageLayout {
    PageLayout::decode(&st.page_layout)
        .unwrap_or_default()
        .normalized()
}

/// The pages in the sidebar's order, every one of them shown.
pub fn order(st: &Settings) -> Vec<StartPage> {
    layout(st).order
}

/// The chosen opening page (`startPageFromPersisted`).
pub fn start_page(st: &Settings) -> StartPage {
    StartPage::from_persisted(&st.start_page).unwrap_or(DEFAULT_START_PAGE)
}

/// The page the window opens on: the chosen one, which is always among the pages shown here
/// (BrowsePages.kt:20-26 `resolveActiveBrowsePage`; the phone's switched-off pages are all
/// shown on the desktop, and its Map stays a page while SMART is off).
pub fn opening_page(st: &Settings) -> Page {
    page_of(start_page(st))
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    /// The words the menu bar was last given on this thread.
    pub(super) static MENU: std::cell::RefCell<Option<lj_platform::MenuTitles>> =
        const { std::cell::RefCell::new(None) };
}

/// The macOS menu's page titles in the sidebar's order, so Cmd+1…9 name what they open.
#[cfg(target_os = "macos")]
pub fn menu_titles(st: &Settings) -> lj_platform::MenuTitles {
    let mut t = crate::strings::menu_titles();
    for (slot, p) in t.pages.iter_mut().zip(order(st)) {
        *slot = name_of(p).to_string();
    }
    t
}

impl App {
    /// The sidebar's pages, in the listener's order (Ctrl+1…9 follow it).
    pub fn sidebar_pages(&self) -> Vec<Page> {
        order(&self.settings).into_iter().map(page_of).collect()
    }

    fn set_layout(&mut self, next: PageLayout) {
        let next = next.normalized();
        if next == layout(&self.settings) {
            return;
        }
        // Never changed and back to the default: nothing stored, as a fresh install.
        self.settings.page_layout = if next == PageLayout::default() {
            String::new()
        } else {
            next.encode()
        };
        self.settings.save(&self.deps.dirs.data);
        #[cfg(target_os = "macos")]
        self.relabel_menu();
    }

    /// The menu bar takes the window's language and page order as they are now.
    #[cfg(target_os = "macos")]
    pub(super) fn relabel_menu(&self) {
        let titles = menu_titles(&self.settings);
        #[cfg(test)]
        MENU.with(|m| *m.borrow_mut() = Some(titles.clone()));
        lj_platform::relabel_app_menu(titles);
    }

    pub(super) fn update_pages(&mut self, po: Po) -> Task<Message> {
        if matches!(po, Po::Move(..) | Po::Choose(_) | Po::Drop(..)) {
            // The keys act on this list's row now, not the queue's.
            self.queue_sel = None;
        }
        match po {
            Po::Move(page, offset) => {
                self.page_state.chosen = Some(page);
                self.set_layout(layout(&self.settings).move_page(page, offset));
            }
            Po::Choose(page) => self.page_state.chosen = Some(page),
            Po::Lift(i) => self.page_state.lifted = Some(i),
            Po::Drop(from, to) => {
                self.page_state.lifted = None;
                // PageReorder.kt:8-12: only while the order is still the one the drag began on.
                let current = layout(&self.settings);
                let n = current.order.len();
                if from < n && to < n {
                    let page = current.order[from];
                    self.page_state.chosen = Some(page);
                    self.set_layout(current.move_page(page, to as i32 - from as i32));
                }
            }
            Po::Scroll(dy) => {
                return operation::scroll_by(
                    super::MAIN_LIST,
                    operation::AbsoluteOffset { x: 0.0, y: dy },
                )
            }
            Po::Cancel => self.page_state.lifted = None,
            Po::Opens(page) => {
                self.settings.start_page = page.persisted().to_string();
                self.settings.save(&self.deps.dirs.data);
            }
            Po::Reset => {
                self.set_layout(PageLayout::default());
                self.settings.start_page = DEFAULT_START_PAGE.persisted().to_string();
                self.settings.save(&self.deps.dirs.data);
            }
        }
        Task::none()
    }

    /// Settings → Pages is in front with a row chosen: Alt+↑/↓ move that row.
    pub(super) fn pages_open(&self) -> bool {
        self.page == Page::Settings
            && self.x.section == super::extra::Section::Pages
            && !self.page_hidden()
            && crate::views::settings::section_shown(self)
            && self.page_state.chosen.is_some()
    }

    /// Alt+↑/↓ on Settings → Pages: the chosen row one place along.
    pub(super) fn key_move_page(&mut self, offset: i32) {
        if let Some(page) = self.page_state.chosen {
            let _ = self.update_pages(Po::Move(page, offset));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_layout(value: &str) -> Settings {
        Settings {
            page_layout: value.to_string(),
            ..Settings::default()
        }
    }

    #[test]
    fn a_fresh_window_has_the_phones_order_and_opens_on_tracks() {
        let st = Settings::default();
        assert_eq!(order(&st), StartPage::ALL.to_vec());
        assert_eq!(opening_page(&st), Page::Tracks);
        // The window's own order before this setting was the phone's.
        let pages: Vec<Page> = order(&st).into_iter().map(page_of).collect();
        assert_eq!(pages, Page::SIDEBAR.to_vec());
    }

    #[test]
    fn the_phones_stored_layout_reads_and_a_broken_one_is_the_default() {
        let st =
            with_layout("LJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres");
        // A layout from before Statistics: it comes last, as on the phone.
        assert_eq!(
            order(&st),
            vec![
                StartPage::Map,
                StartPage::Tracks,
                StartPage::Albums,
                StartPage::Artists,
                StartPage::Genres,
                StartPage::Folders,
                StartPage::Playlists,
                StartPage::ForYou,
                StartPage::Statistics,
            ]
        );
        // The phone's switched-off pages are kept for the next backup.
        assert!(layout(&st).is_hidden(StartPage::Genres));
        for broken in ["", "LJPL2|tracks|", "LJPL1|nothing|", "LJPL1|tracks"] {
            assert_eq!(
                layout(&with_layout(broken)),
                PageLayout::default(),
                "{broken}"
            );
        }
        let st = Settings {
            start_page: "statistics".into(),
            ..Settings::default()
        };
        assert_eq!(opening_page(&st), Page::Statistics);
        let st = Settings {
            start_page: "radio".into(),
            ..Settings::default()
        };
        assert_eq!(opening_page(&st), Page::Tracks);
    }
}
