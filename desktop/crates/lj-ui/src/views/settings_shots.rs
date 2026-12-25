// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings' hidden tracks, the equalizer's graph and About's links, driven without a screen.

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::extra::{Dialog, Section, HIDDEN_STEP, X};
use crate::app::{App, Message, Page};
use crate::strings as s;
use iced::{Point, Size};
use std::path::Path;
use std::sync::Arc;

fn open(root: &Path, section: Section) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    a.size = Size::new(1280.0, 9000.0);
    a.x.scanned = Arc::from(tracks());
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(section)));
    a
}

/// What a click on the first text saying `words` sends; `None`: there is no such text.
fn press(r: &iced::Renderer, a: &App, words: &str) -> Option<Vec<Message>> {
    let at = texts(r, a).into_iter().find(|(t, _)| t == words)?.1;
    Some(click(r, a, Point::new(at.center_x(), at.center_y())))
}

#[test]
fn hidden_tracks_come_back_one_by_one_or_all_after_a_question() {
    let root = scratch("hidden-list");
    let r = renderer();
    let mut a = open(&root, Section::Library);
    assert!(
        press(&r, &a, s::restore_all()).is_none(),
        "nothing is hidden"
    );
    let mut ids: Vec<String> = (0..HIDDEN_STEP)
        .map(|i| format!("/m/z{i:03}.mp3"))
        .collect();
    ids.push("s01".into());
    a.x.stores.hide(&ids).unwrap();
    let _ = a.rebuild_library();
    // By title: a track of the library by its tags, a file that is away by its name.
    assert_eq!(a.x.hidden_rows.len(), HIDDEN_STEP + 1);
    assert_eq!(a.x.hidden_rows[0].title, "Sound check 2");
    assert_eq!(a.x.hidden_rows[0].artist, "Artist 1");
    assert_eq!(a.x.hidden_rows[1].title, "z000.mp3");
    // The first of a long list, and the rest on demand.
    let more = press(&r, &a, "+ 1").expect("more to show");
    let _ = a.update(more[0].clone());
    assert!(press(&r, &a, "+ 1").is_none());
    let one = press(&r, &a, s::restore()).unwrap();
    assert!(
        matches!(one.as_slice(), [Message::X(X::RestoreTrack(id))] if id == "s01"),
        "{one:?}"
    );
    let _ = a.update(one[0].clone());
    assert!(!a.x.stores.hidden_set.contains("s01"));
    assert_eq!(a.x.hidden_rows.len(), HIDDEN_STEP);
    // All of them only after the question.
    let all = press(&r, &a, s::restore_all()).unwrap();
    let _ = a.update(all[0].clone());
    assert!(matches!(a.x.dialog, Some(Dialog::RestoreHidden)));
    let _ = a.update(Message::X(X::Cancel));
    assert_eq!(a.x.stores.hidden_set.len(), HIDDEN_STEP);
    let _ = a.update(Message::X(X::RestoreHidden));
    assert!(a.x.stores.hidden_set.is_empty() && a.x.dialog.is_none());
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_equalizer_graph_grows_with_the_curve_and_keeps_to_the_stream() {
    let root = scratch("eq-scale");
    let mut r = renderer();
    let mut a = open(&root, Section::Sound);
    let shown = |a: &App, words: &str| texts(&r, a).iter().any(|(t, _)| t == words);
    assert!(shown(&a, "+12") && shown(&a, "\u{2212}12"));
    assert!(shown(&a, &s::eq_rate(None, 48_000)));
    a.ps.equalizer.enabled = true;
    a.ps.equalizer.levels = [1500; 10];
    a.ps.equalizer.bass = 1000;
    assert!(!shown(&a, "+12"));
    let grown = a.x.eq_scale.get();
    assert!(grown > 15.0 && grown % 6.0 == 0.0, "{grown}");
    // It does not shrink under the pointer; the page opened again starts over.
    a.ps.equalizer.levels = [100; 10];
    a.ps.equalizer.bass = 0;
    assert!(shown(&a, &format!("+{grown}")));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    assert!(shown(&a, "+12"));
    // A 32 kHz stream ends before 16 kHz: that band is off, and the graph ends there too.
    let band = |a: &App| {
        let at = texts(&r, a)
            .into_iter()
            .find(|(t, _)| t == "16k")
            .unwrap()
            .1;
        click(&r, a, Point::new(at.center_x(), at.y - 80.0))
    };
    let sent = band(&a);
    assert!(
        matches!(sent.as_slice(), [Message::X(X::EqBand(9, _)), ..]),
        "{sent:?}"
    );
    a.ps.stream_rate = Some(32_000);
    let sent = band(&a);
    assert!(
        sent.iter().all(|m| matches!(m, Message::Nothing)),
        "{sent:?}"
    );
    assert!(shown(&a, "32 kHz") && shown(&a, "15.7 kHz"));
    a.size = Size::new(1280.0, 1400.0);
    super::smart_shots::draw(&mut r, &a, "eq");
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn about_opens_the_source_and_the_problem_page() {
    let root = scratch("about-links");
    let r = renderer();
    let mut a = open(&root, Section::About);
    for (words, page) in [
        (s::source_code(), s::SOURCE_PAGE),
        (s::report_problem(), s::ISSUES_PAGE),
    ] {
        let m = press(&r, &a, words).unwrap();
        assert!(
            matches!(m.as_slice(), [Message::X(X::OpenWeb(p))] if *p == page),
            "{m:?}"
        );
    }
    // No browser: the address, to be typed in.
    let _ = a.update(Message::X(X::WebFailed(s::ISSUES_PAGE)));
    assert!(a.x.snack.as_ref().unwrap().text.contains(s::ISSUES_PAGE));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// The list of what SMART leaves out names a song that is hidden too, by its title, and goes only
/// after a question.
#[test]
fn exclusions_are_named_and_cleared_after_a_question() {
    let root = scratch("exclusions-list");
    let r = renderer();
    let mut a = open(&root, Section::Smart);
    let lib = crate::app::library::Lib::build(a.x.scanned.clone());
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    let hidden = (a.lib.core.iter()).position(|t| t.id.0 == "s01").unwrap();
    let _ = a.update(Message::X(X::ExcludeTrack(hidden)));
    // Hidden since: the library shows it no more.
    a.lib = Default::default();
    let said = |a: &App, words: &str| texts(&r, a).iter().any(|(t, _)| t.starts_with(words));
    assert!(said(&a, "Sound check 2") && !said(&a, "s01"));

    let sent = press(&r, &a, s::exclusions_clear()).unwrap();
    for m in sent {
        let _ = a.update(m);
    }
    assert!(matches!(a.x.dialog, Some(Dialog::ClearExclusions)));
    assert!(a.x.stores.track_excluded("s01"));
    let _ = a.update(Message::X(X::ClearExclusions));
    assert!(a.x.dialog.is_none() && !a.x.stores.track_excluded("s01"));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
