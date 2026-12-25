// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The queue's keys pressed faster than the player answers, against the real player: every press
//! acts on the queue as the presses before it left it.

use std::path::Path;
use std::sync::{Arc, Mutex};

use lj_core::Track;
use lj_player::{Command, PlayerState};

use super::library_shots::{song, window};
use super::smart_shots::silent_wav;
use super::sound_shots::scratch;
use crate::app::keys::Action;
use crate::app::{Act, App, Message, Panel, QueueEvent};
use crate::test_wait::{wait_until, SLOW_MACHINE};

/// Half a minute of silence for each title.
fn songs(root: &Path, titles: &str) -> Vec<Track> {
    std::fs::create_dir_all(root.join("music")).unwrap();
    (titles.chars().zip(1..))
        .map(|(c, n)| {
            let path = root.join("music").join(format!("{c}.wav"));
            silent_wav(&path, 30.0);
            Track {
                id: lj_core::track_key(&path),
                path,
                duration_ms: 30_000,
                ..song("x", &c.to_string(), &["Ann"], "One", n, 2000)
            }
        })
        .collect()
}

fn letters(s: &PlayerState) -> String {
    s.queue.iter().filter_map(|t| t.title.clone()).collect()
}

fn in_hand(a: &App) -> Option<String> {
    a.queue_sel.and_then(|i| a.ps.queue[i].title.clone())
}

fn keys(a: &mut App, k: Action, times: usize) {
    for _ in 0..times {
        let _ = a.update(Message::MenuAction(k));
    }
}

/// Every state the player publishes, in its order; the window is given them by the test.
type Told = Arc<Mutex<Vec<PlayerState>>>;

/// The window with these songs queued, the first loaded and paused, and its queue open.
fn queued(root: &Path, titles: &str) -> (App, Told) {
    let mut a = window(root, songs(root, titles));
    a.panel = Some(Panel::Queue);
    let all = a.lib.songs.iter().map(|s| s.core).collect();
    let _ = a.update(Message::Act(Act::Play(all, 0)));
    a.send(Command::Pause);
    let player = a.deps.player.clone();
    wait_until("the queue, paused", SLOW_MACHINE, || {
        let s = player.state();
        letters(&s) == titles && !s.playing && s.track.is_some()
    });
    let _ = a.update(Message::Player(Box::new(player.state())));
    let told = Told::default();
    let to = told.clone();
    player.subscribe(Box::new(move |s| to.lock().unwrap().push(s.clone())));
    told.lock().unwrap().clear();
    (a, told)
}

/// Waits for the player's queue to read `want`, then gives the window all it told meanwhile, one
/// by one: the queue shown and the row in hand stay as the listener left them.
fn settles(a: &mut App, told: &Told, want: &str, hand: Option<&str>) {
    assert_eq!(letters(&a.ps), want, "shown at once");
    let player = a.deps.player.clone();
    wait_until(want, SLOW_MACHINE, || letters(&player.state()) == want);
    wait_until("told of it", SLOW_MACHINE, || {
        told.lock()
            .unwrap()
            .last()
            .is_some_and(|s| letters(s) == want)
    });
    for s in std::mem::take(&mut *told.lock().unwrap()) {
        let _ = a.update(Message::Player(Box::new(s)));
        assert_eq!(letters(&a.ps), want);
        assert_eq!(in_hand(a).as_deref(), hand);
        assert_eq!(a.ps.queue_index, player.state().queue_index);
    }
}

#[test]
fn alt_down_pressed_quickly_moves_one_song_that_many_rows() {
    let root = scratch("queue-moves");
    let (mut a, told) = queued(&root, "ABCDEFG");
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    keys(&mut a, Action::MoveItem(1), 3);
    settles(&mut a, &told, "ACDEBFG", Some("B"));
    // Down and up again, then over the playing row to the top; past it nothing moves.
    keys(&mut a, Action::MoveItem(1), 1);
    keys(&mut a, Action::MoveItem(-1), 1);
    settles(&mut a, &told, "ACDEBFG", Some("B"));
    keys(&mut a, Action::MoveItem(-1), 6);
    settles(&mut a, &told, "BACDEFG", Some("B"));
}

#[test]
fn a_press_between_two_answers_goes_on_from_the_row_shown() {
    let root = scratch("queue-between");
    let (mut a, told) = queued(&root, "ABCDEFG");
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    keys(&mut a, Action::MoveItem(1), 3);
    let player = a.deps.player.clone();
    wait_until("moved", SLOW_MACHINE, || {
        letters(&player.state()) == "ACDEBFG"
    });
    // Only the first answer has reached the window.
    let first = {
        // With whatever was told before it: a slow machine may still have been on that.
        let mut told = told.lock().unwrap();
        let at = told.iter().position(|s| letters(s) == "ACBDEFG");
        let at = at.expect("the first move's answer");
        let first = told[at].clone();
        told.drain(..=at);
        first
    };
    let _ = a.update(Message::Player(Box::new(first)));
    keys(&mut a, Action::MoveItem(1), 1);
    settles(&mut a, &told, "ACDEFBG", Some("B"));
}

#[test]
fn del_pressed_quickly_removes_the_row_and_the_one_after_it() {
    let root = scratch("queue-removals");
    let (mut a, told) = queued(&root, "ABCDEFG");
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    keys(&mut a, Action::Delete, 2);
    settles(&mut a, &told, "ADEFG", Some("D"));
    // Removed, then the next one moved, before a word of the player.
    keys(&mut a, Action::Delete, 1);
    keys(&mut a, Action::MoveItem(1), 1);
    settles(&mut a, &told, "AFEG", Some("E"));
    // The end of the queue: the last row left is in hand.
    let _ = a.update(Message::Queue(QueueEvent::Press(3)));
    keys(&mut a, Action::Delete, 2);
    settles(&mut a, &told, "AF", Some("F"));
}

/// Another queue comes while an edit of the old one is on its way: the new one is shown as it is.
#[test]
fn another_queue_is_shown_whole_whatever_was_on_its_way() {
    let root = scratch("queue-other");
    let (mut a, told) = queued(&root, "ABCD");
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    let all: Vec<usize> = (0..4).rev().collect();
    let ids = a.descriptors(&all);
    // From elsewhere (the media keys, another start): the window has not heard of it.
    a.send(Command::PlayTracks {
        tracks: ids,
        index: 0,
    });
    a.send(Command::Pause);
    keys(&mut a, Action::Delete, 2);
    let player = a.deps.player.clone();
    wait_until("the other queue", SLOW_MACHINE, || {
        letters(&player.state()) == "DCBA" && !player.state().playing
    });
    for s in std::mem::take(&mut *told.lock().unwrap()) {
        let _ = a.update(Message::Player(Box::new(s)));
    }
    let _ = a.update(Message::Player(Box::new(player.state())));
    assert_eq!(letters(&a.ps), "DCBA");
}
