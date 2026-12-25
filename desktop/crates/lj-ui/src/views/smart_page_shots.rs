// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → SMART's status rows, "Rebuild SMART analysis" with its confirmation, and the log
//! export's text, in the real window over a synthetic library and an empty data folder, at the
//! pinned clock. Nothing plays.

use std::sync::Arc;

use iced::{Point, Size};

use super::sound_shots::{click, deps, press_switch, renderer, scratch, texts, tracks};
use crate::app::extra::{Dialog, Section, X};
use crate::app::library::Lib;
use crate::app::smart_page::Sp;
use crate::app::{App, Message, Page};
use crate::strings as s;

fn shown(r: &iced::Renderer, a: &App, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

/// The status rows read the SMART service when the section opens; Rebuild asks first, is off
/// while it runs and says so when it failed.
#[test]
fn the_smart_section_shows_the_engine_status_and_rebuild_asks_first() {
    let root = scratch("smart-page");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let songs = tracks();
    let n = songs.len();
    let core: Arc<[lj_core::Track]> = Arc::from(songs);
    // As a finished scan passes it on.
    a.deps
        .smart
        .set_library(Arc::clone(&core), Default::default(), true);
    let lib = Lib::build(core);
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.x.scanned_once = true;
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    assert!(shown(&r, &a, &s::smart_status().to_uppercase()));
    for words in [
        s::smart_engine(),
        s::smart_library(),
        s::smart_fingerprints(),
        s::smart_rebuild_body(),
    ] {
        assert!(shown(&r, &a, words), "{words:?} not shown");
    }
    assert!(shown(&r, &a, &s::tracks(n)));
    // Once the service has read the (empty) analysis: Ready, and none of the tracks has a
    // fingerprint. Read again on the service's word, not on a timer.
    crate::test_wait::wait_until(
        "SMART reading the library",
        crate::test_wait::SLOW_MACHINE,
        || {
            let _ = a.update(Message::X(X::Section(Section::Smart)));
            a.deps.smart.status().loaded
        },
    );
    let _ = a.update(Message::X(X::Smart(Sp::Status)));
    assert!(shown(&r, &a, s::smart_ready()));
    assert!(shown(&r, &a, &s::analysis_progress(0, n, None)));

    // The Rebuild button (the second text with its words) asks first.
    let button = texts(&r, &a)
        .into_iter()
        .rfind(|(t, _)| t == s::smart_rebuild())
        .expect("the Rebuild button")
        .1;
    let at = Point::new(button.center_x(), button.center_y());
    let messages = click(&r, &a, at);
    assert!(
        matches!(messages.as_slice(), [Message::X(X::Smart(Sp::AskRebuild))]),
        "{messages:?}"
    );
    for m in messages {
        let _ = a.update(m);
    }
    assert!(matches!(a.x.dialog, Some(Dialog::RebuildSmart)));
    assert!(shown(&r, &a, s::smart_rebuild_confirm()));
    // Confirmed: the dialog goes and the row is off until the rebuild is done.
    let _ = a.update(Message::X(X::Smart(Sp::Rebuild)));
    assert!(a.x.dialog.is_none() && a.x.smart.rebuilding);
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    let messages = click(&r, &a, at);
    assert!(messages.is_empty(), "{messages:?}");
    let _ = a.update(Message::X(X::Smart(Sp::Rebuilt(Err("disk".into())))));
    assert!(!a.x.smart.rebuilding);
    assert!(shown(&r, &a, s::manage_failed()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// No folder added yet: nothing is being read, and the rows do not say so.
#[test]
fn without_a_folder_the_smart_section_waits_for_nothing() {
    let root = scratch("smart-no-folder");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    a.x.analysis.state = lj_app_analysis::State::WaitingForLibrary;
    assert!(!shown(&r, &a, s::smart_library_loading()));
    assert!(!shown(&r, &a, s::analysis_waiting_library()));
    assert!(shown(&r, &a, s::analysis_no_tracks()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The export writes the phone's header and every line of the log, oldest first.
#[test]
fn the_log_export_is_the_header_and_every_line() {
    let root = scratch("smart-log-export");
    let data = root.join("data");
    assert_eq!(
        crate::app::smart_page::log_text(&data).unwrap(),
        lj_history::smart_recorder::EXPORT_HEADER
    );
    let log = lj_history::smart_recorder::SmartLogRecorder::in_directory(&data);
    log.favourites_changed(&["0123456789abcdef".into()], &[], 7);
    assert_eq!(
        crate::app::smart_page::log_text(&data).unwrap(),
        format!(
            "{}sf1|7|0123456789abcdef|1\n",
            lj_history::smart_recorder::EXPORT_HEADER
        )
    );
    assert_eq!(
        crate::app::smart_page::suggested_log_name(5),
        "latentjam-smart-log-5.txt"
    );
    // A log that cannot be read is not exported as an empty one.
    let file = data.join(lj_history::files::names::SMART_IMPRESSIONS);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(crate::app::smart_page::log_text(&data).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// "Include novelty mixes": off as on the phone; the switch turns it on, For You's next build
/// reads it, and a backup carries it.
#[test]
fn the_novelty_mixes_switch_reaches_for_you_and_the_backup() {
    let root = scratch("novelty");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    assert!(!a.settings.include_novelty_mixes);
    assert_eq!(a.foryou_reads_novelty(), (false, false));
    for on in [true, false, true] {
        let messages = press_switch(&r, &a, s::novelty_mixes(), s::novelty_mixes_body());
        assert!(
            matches!(messages.as_slice(), [Message::X(X::Smart(Sp::NoveltyMixes(v)))] if *v == on),
            "{messages:?}"
        );
        for m in messages {
            let _ = a.update(m);
        }
        assert_eq!(a.settings.include_novelty_mixes, on);
        assert_eq!(a.foryou_reads_novelty(), (on, on));
    }
    assert!(a.backup_settings().include_novelty_mixes);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
