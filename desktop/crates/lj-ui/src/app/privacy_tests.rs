// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The privacy switches over a data folder that takes no writes: the listener hears that the
//! choice was not saved, as the next start would bring the old one back.

#![cfg(unix)]

use std::path::Path;

use super::delete_tests::{finish, scratch, window};
use super::extra::{HistoryChoice, X};
use super::{App, Message};
use crate::settings::Settings;
use crate::strings as s;

/// The data folder's settings and recent searches cannot be written: a folder is in the place of
/// each file.
fn in_the_way(root: &Path) {
    for name in ["ui-settings.json", "recent_searches.txt"] {
        let p = root.join("data").join(name);
        let _ = std::fs::remove_file(&p);
        std::fs::create_dir_all(p.join("x")).unwrap();
    }
}

/// Gives the window `m` and what its threads answer; the words it then shows. The snackbar's own
/// timer is not run.
fn told(a: &mut App, m: X) -> Option<String> {
    a.x.snack = None;
    let task = a.update(Message::X(m));
    if a.x.snack.is_none() {
        for m in finish(task) {
            let _ = a.update(m);
        }
    }
    a.x.snack.take().map(|s| s.text)
}

#[test]
fn a_privacy_switch_that_was_not_saved_says_so() {
    let root = scratch("privacy");
    let (mut a, _) = window(&root, &[], &[]);
    let quiet = [
        X::HistoryChoice(HistoryChoice::Keep),
        X::SearchesChoice(HistoryChoice::Keep),
    ];
    for m in quiet {
        assert_eq!(told(&mut a, m), None);
    }
    a.x.stores.record_search("weeknd");
    assert!(Settings::wait_saved(&root.join("data")));
    in_the_way(&root);
    assert_eq!(
        told(&mut a, X::RecentForget("weeknd".into())).as_deref(),
        Some(s::privacy_clear_failed())
    );
    for m in [
        X::HistoryChoice(HistoryChoice::Keep),
        X::SearchesChoice(HistoryChoice::Keep),
        X::RememberSearches(true),
    ] {
        assert_eq!(told(&mut a, m).as_deref(), Some(s::manage_failed()));
    }
}
