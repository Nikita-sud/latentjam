// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The analysis that stopped, and the files it could not analyse, driven without a screen.

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::extra::{Dialog, Section, X};
use crate::app::{App, Message, Page};
use crate::strings as s;
use iced::{Point, Size};
use lj_app_analysis::{Failure, FailureReason, State, Status, StopReason};

/// What a click on the `n`th text saying `words` sends; `None`: there is no such text.
fn press(r: &iced::Renderer, a: &App, words: &str, n: usize) -> Option<Vec<Message>> {
    let at = texts(r, a)
        .into_iter()
        .filter(|(t, _)| t == words)
        .nth(n)?
        .1;
    Some(click(r, a, Point::new(at.center_x(), at.center_y())))
}

fn status(state: State, failures: &[(&str, FailureReason)]) -> Status {
    Status {
        state,
        done: 1,
        total: 9,
        eta_minutes: None,
        slower: None,
        failures: failures
            .iter()
            .map(|(id, reason)| Failure {
                id: (*id).into(),
                path: (*id).into(),
                reason: *reason,
            })
            .collect(),
    }
}

#[test]
fn a_stopped_analysis_is_tried_again_where_that_can_help() {
    let root = scratch("analysis-again");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    a.size = Size::new(1280.0, 3200.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Smart)));
    for why in [
        StopReason::Models,
        StopReason::NotStarted,
        StopReason::Crashes,
        StopReason::NoAnswer,
        StopReason::NotSaved,
        StopReason::Updated,
    ] {
        a.x.analysis = status(State::Stopped(why), &[]);
        assert!(press(&r, &a, s::analysis_stop_reason(why), 0).is_some());
        match press(&r, &a, s::retry(), 0) {
            Some(m) => assert!(
                why.can_retry() && matches!(m.as_slice(), [Message::X(X::AnalysisAgain)]),
                "{why:?} {m:?}"
            ),
            None => assert_eq!(why, StopReason::Updated),
        }
    }
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failed_files_are_tried_again_or_removed_from_the_list() {
    let root = scratch("analysis-failures");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    a.size = Size::new(1280.0, 900.0);
    let id = tracks()[1].id.0.clone();
    let failures = [
        ("/m/gone.mp3", FailureReason::Unreadable),
        (id.as_str(), FailureReason::TooLong),
    ];
    a.x.analysis = status(State::Done, &failures);
    let _ = a.update(Message::X(X::AnalysisFailures));
    let one = |m: Option<Vec<Message>>| match m.as_deref() {
        Some([Message::X(x)]) => format!("{x:?}"),
        other => panic!("{other:?}"),
    };
    assert!(press(&r, &a, s::analysis_file_too_long(), 0).is_some());
    assert_eq!(
        one(press(&r, &a, s::retry(), 1)),
        format!("{:?}", X::AnalysisRetry(Some(id.clone())))
    );
    assert_eq!(
        one(press(&r, &a, s::analysis_retry_all(), 0)),
        format!("{:?}", X::AnalysisRetry(None))
    );

    // Under the listener's pause it asks whether to go on, and comes back to the list.
    a.x.analysis.state = State::Paused;
    let _ = a.update(Message::X(X::AnalysisRetry(None)));
    assert!(matches!(a.x.dialog, Some(Dialog::AnalysisRetry(None))));
    let m = press(&r, &a, s::analysis_retry_continue_no(), 0).unwrap();
    assert!(
        matches!(
            m.as_slice(),
            [Message::X(X::AnalysisRetryPaused {
                id: None,
                go_on: false
            })]
        ),
        "{m:?}"
    );
    let _ = a.update(m[0].clone());
    assert!(matches!(a.x.dialog, Some(Dialog::AnalysisFailures)));

    // Removed: hidden, as from any other list, with the way back.
    let m = press(&r, &a, s::remove_from_app(), 1).unwrap();
    let _ = a.update(m[0].clone());
    assert!(a.x.stores.hidden_set.contains(&id));
    assert_eq!(a.x.snack.as_ref().unwrap().text, s::hidden(1));
    let _ = a.update(Message::X(X::SnackAction));
    assert!(!a.x.stores.hidden_set.contains(&id));

    // A long list shows its first files and how many more there are.
    let ids: Vec<String> = (0..1500).map(|i| format!("/m/{i}.mp3")).collect();
    let many: Vec<_> = ids
        .iter()
        .map(|i| (i.as_str(), FailureReason::Unreadable))
        .collect();
    a.x.analysis = status(State::Done, &many);
    assert!(texts(&r, &a).iter().any(|(t, _)| t.starts_with("+ 1")));
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
