// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Privacy's recent searches in the real window: switching them off asks what happens
//! to the ones there are, and Clear forgets them.

use iced::Size;

use super::sound_shots::{deps, press_switch, renderer, scratch, texts};
use crate::app::extra::{Dialog, HistoryChoice, Section, X};
use crate::app::{App, Message, Page};
use crate::strings as s;

fn open(root: &std::path::Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    a.size = Size::new(1280.0, 1200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Privacy)));
    a
}

fn shows(r: &iced::Renderer, a: &App, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

fn on_disk(root: &std::path::Path) -> usize {
    crate::app::data::Stores::open(&root.join("data")).recent_total
}

#[test]
fn recent_searches_switched_off_are_kept_or_deleted_as_the_listener_says() {
    let root = scratch("searches");
    let r = renderer();
    let mut a = open(&root);
    // None there: off at once, and nothing to clear.
    let press = |a: &App| press_switch(&r, a, s::remember_searches(), s::remember_searches_body());
    let m = press(&a);
    assert!(
        matches!(m.as_slice(), [Message::X(X::RememberSearches(false))]),
        "{m:?}"
    );
    let _ = a.update(m[0].clone());
    assert!(!a.settings.remember_searches && a.x.dialog.is_none());
    assert!(press_switch(&r, &a, s::clear_searches(), s::clear_searches_body()).is_empty());
    let _ = a.update(Message::X(X::RememberSearches(true)));

    for i in 0..9 {
        a.x.stores.record_search(&format!("query {i}"));
    }
    assert!(
        shows(&r, &a, "9"),
        "how many there are, past the eight shown too"
    );
    // Off asks first; Cancel leaves the switch on.
    let _ = a.update(press(&a)[0].clone());
    assert!(matches!(a.x.dialog, Some(Dialog::SearchesOff)));
    for words in [
        s::searches_off_body(),
        s::keep_existing(),
        s::delete_existing(),
    ] {
        assert!(shows(&r, &a, words), "{words}");
    }
    let _ = a.update(Message::X(X::Cancel));
    assert!(a.settings.remember_searches);
    // Keep: off, and they stay.
    let _ = a.update(Message::X(X::RememberSearches(false)));
    let _ = a.update(Message::X(X::SearchesChoice(HistoryChoice::Keep)));
    assert!(!a.settings.remember_searches && a.x.dialog.is_none());
    assert_eq!(on_disk(&root), 9);
    // Delete: off, and gone from the disk.
    let _ = a.update(Message::X(X::RememberSearches(true)));
    let _ = a.update(Message::X(X::RememberSearches(false)));
    let _ = a.update(Message::X(X::SearchesChoice(HistoryChoice::Delete)));
    assert!(!a.settings.remember_searches);
    assert_eq!((a.x.stores.recent_total, on_disk(&root)), (0, 0));

    // Clear asks, too, and works with the switch off.
    a.x.stores.record_search("again");
    let m = press_switch(&r, &a, s::clear_searches(), s::clear_searches_body());
    assert!(
        matches!(m.as_slice(), [Message::X(X::AskClearSearches)]),
        "{m:?}"
    );
    let _ = a.update(m[0].clone());
    assert!(shows(&r, &a, s::clear_searches_confirm()));
    assert_eq!(on_disk(&root), 1);
    let _ = a.update(Message::X(X::Submit));
    assert_eq!(on_disk(&root), 0);
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
