// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Pages in the real window at the pinned clock, over a data folder in a temporary
//! folder: the opening page chosen, rows moved by their arrows, by Alt+↑ and by a drag, the
//! sidebar and Ctrl+1…9 following, a new window opening where it was told, and Reset.

use std::sync::Arc;

use iced::advanced::widget::Tree;
use iced::advanced::{clipboard, layout::Limits, Layout, Shell};
use iced::keyboard::{key::Named, Key, Modifiers};
use iced::{mouse, Point, Rectangle, Size};
use lj_backup::settings::StartPage;

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::extra::{Section, X};
use crate::app::library::Lib;
use crate::app::page_order::{name_of, order, Po};
use crate::app::{App, Message, Page};
use crate::strings as s;

/// Every place `words` is drawn, in the order the view draws them.
fn all(r: &iced::Renderer, a: &App, words: &str) -> Vec<Rectangle> {
    texts(r, a)
        .into_iter()
        .filter(|(t, _)| t == words)
        .map(|(_, b)| b)
        .collect()
}

/// A page's row in the order: its name drawn last (the sidebar and the chips come before it).
fn row(r: &iced::Renderer, a: &App, page: StartPage) -> Rectangle {
    *all(r, a, name_of(page))
        .last()
        .unwrap_or_else(|| panic!("{page:?} has no row"))
}

/// A page's chip under "Opening page": its name drawn just before its row's.
fn chip(r: &iced::Renderer, a: &App, page: StartPage) -> Rectangle {
    let shown = all(r, a, name_of(page));
    assert!(shown.len() >= 2, "{page:?}: {shown:?}");
    shown[shown.len() - 2]
}

fn centre(b: Rectangle) -> Point {
    Point::new(b.center_x(), b.center_y())
}

/// What clicks along a row give, from the window's right edge leftwards, each once.
fn along(r: &iced::Renderer, a: &App, page: StartPage) -> Vec<Message> {
    let b = row(r, a, page);
    let mut found: Vec<Message> = Vec::new();
    let mut x = a.size.width - 2.0;
    while x > b.x + b.width {
        for m in click(r, a, Point::new(x, b.center_y())) {
            if !found.iter().any(|f| format!("{f:?}") == format!("{m:?}")) {
                found.push(m);
            }
        }
        x -= 4.0;
    }
    found
}

/// A press at `from`, a move past the drag threshold, a move to `to`, and the release.
pub(super) fn drag(r: &iced::Renderer, a: &App, from: Point, to: Point) -> Vec<Message> {
    let mut root = a.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, a.size));
    let viewport = Rectangle::with_size(a.size);
    let mut messages = Vec::new();
    let nudge = Point::new(from.x, from.y + 10.0);
    for (event, at) in [
        (mouse::Event::CursorMoved { position: from }, from),
        (mouse::Event::ButtonPressed(mouse::Button::Left), from),
        (mouse::Event::CursorMoved { position: nudge }, nudge),
        (mouse::Event::CursorMoved { position: to }, to),
        (mouse::Event::ButtonReleased(mouse::Button::Left), to),
    ] {
        let mut shell = Shell::new(&mut messages);
        root.as_widget_mut().update(
            &mut tree,
            &iced::Event::Mouse(event),
            Layout::new(&node),
            mouse::Cursor::Available(at),
            r,
            &mut clipboard::Null,
            &mut shell,
            &viewport,
        );
    }
    messages
}

fn apply(a: &mut App, messages: Vec<Message>) {
    assert!(!messages.is_empty(), "the gesture gave nothing");
    for m in messages {
        let _ = a.update(m);
    }
}

fn primary() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::COMMAND
    } else {
        Modifiers::CTRL
    }
}

fn open(root: &std::path::Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 2400.0);
    a
}

#[test]
fn settings_pages_reorder_the_sidebar_and_choose_the_opening_page() {
    let root = scratch("pages");
    let r = renderer();
    let mut a = open(&root);
    // A fresh window: the phone's order and its opening page, Tracks (AppSettings.kt:156).
    assert_eq!(a.page, Page::Tracks);
    assert_eq!(a.sidebar_pages(), Page::SIDEBAR.to_vec());
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Pages)));
    for words in [
        s::pages_body(),
        s::opens_on_launch(),
        s::start_page_body(),
        s::pages_reset(),
    ] {
        assert!(!all(&r, &a, words).is_empty(), "{words:?}");
    }
    for page in StartPage::ALL {
        row(&r, &a, page);
    }

    // A click chooses Albums; Alt+↑ moves it above Tracks.
    let m = click(&r, &a, centre(row(&r, &a, StartPage::Albums)));
    apply(&mut a, m);
    assert_eq!(a.page_state.chosen, Some(StartPage::Albums));
    let _ = a.update(Message::Key(Key::Named(Named::ArrowUp), Modifiers::ALT));
    let mut want = StartPage::ALL.to_vec();
    want.swap(3, 4);
    assert_eq!(order(&a.settings), want);
    // In a narrow window the list of sections takes the page's place: the order is not in sight.
    let wide = std::mem::replace(&mut a.size, Size::new(700.0, 800.0));
    let _ = a.update(Message::X(X::SectionBack));
    let _ = a.update(Message::Key(Key::Named(Named::ArrowUp), Modifiers::ALT));
    assert_eq!(order(&a.settings), want);
    let _ = a.update(Message::X(X::Section(Section::Pages)));
    a.size = wide;

    // Its arrows: the rightmost moves it down, the one before it up.
    let arrows = along(&r, &a, StartPage::Albums);
    let moves: Vec<(StartPage, i32)> = arrows
        .iter()
        .filter_map(|m| match m {
            Message::Pages(Po::Move(p, d)) => Some((*p, *d)),
            _ => None,
        })
        .collect();
    assert_eq!(
        moves,
        vec![(StartPage::Albums, 1), (StartPage::Albums, -1)],
        "{arrows:?}"
    );
    let _ = a.update(Message::Pages(Po::Move(StartPage::Albums, -1)));
    assert_eq!(order(&a.settings)[2], StartPage::Albums);
    // The first row has no way up.
    let first = along(&r, &a, StartPage::ForYou);
    assert!(!first
        .iter()
        .any(|m| matches!(m, Message::Pages(Po::Move(_, -1)))));

    // A drag lifts Statistics from the last row and lets it go on the first.
    let from = centre(row(&r, &a, StartPage::Statistics));
    let to = centre(row(&r, &a, StartPage::ForYou));
    let gesture = drag(&r, &a, from, Point::new(from.x, to.y - 20.0));
    assert!(
        gesture
            .iter()
            .any(|m| matches!(m, Message::Pages(Po::Lift(8)))),
        "{gesture:?}"
    );
    apply(&mut a, gesture);
    assert_eq!(order(&a.settings)[0], StartPage::Statistics);
    assert_eq!(a.page_state.lifted, None);
    // Let go beside the list: nothing moves.
    let before = order(&a.settings);
    let from = centre(row(&r, &a, StartPage::Genres));
    let m = drag(&r, &a, from, Point::new(1.0, from.y - 200.0));
    apply(&mut a, m);
    assert_eq!(order(&a.settings), before);

    // The opening page: Statistics.
    let m = click(&r, &a, centre(chip(&r, &a, StartPage::Statistics)));
    apply(&mut a, m);
    assert_eq!(a.settings.start_page, "statistics");

    // The sidebar and Ctrl+1…9 follow the order.
    let pages = a.sidebar_pages();
    assert_eq!(pages[0], Page::Statistics);
    assert_eq!(pages[3], Page::Albums);
    let _ = a.update(Message::Key(Key::Character("4".into()), primary()));
    assert_eq!(a.page, Page::Albums);
    let _ = a.update(Message::Key(Key::Character("1".into()), primary()));
    assert_eq!(a.page, Page::Statistics);
    // Alt+↑ away from Settings → Pages leaves the order alone.
    let _ = a.update(Message::Key(Key::Named(Named::ArrowUp), Modifiers::ALT));
    assert_eq!(order(&a.settings), before);

    // A new window opens on Statistics, with the same sidebar.
    let stored = a.settings.page_layout.clone();
    assert!(stored.starts_with("LJPL1|statistics,"), "{stored}");
    drop(a);
    // The settings' save may still be on its way: the next window's reading waits for it.
    let mut a = open(&root);
    assert_eq!(a.page, Page::Statistics);
    assert_eq!(a.sidebar_pages(), pages);

    // Reset: the phone's order and Tracks, nothing stored.
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Pages)));
    let reset = all(&r, &a, s::pages_reset());
    let m = click(&r, &a, centre(reset[0]));
    apply(&mut a, m);
    assert_eq!(a.sidebar_pages(), Page::SIDEBAR.to_vec());
    assert_eq!(
        (
            a.settings.page_layout.as_str(),
            a.settings.start_page.as_str()
        ),
        ("", "tracks")
    );
    // Nothing left to reset: the button takes no click.
    assert!(click(&r, &a, centre(all(&r, &a, s::pages_reset())[0])).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
