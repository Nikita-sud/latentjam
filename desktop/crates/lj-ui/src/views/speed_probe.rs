// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long the window's thread is busy with what a listener does in a large library: 100,000
//! songs, 500 playlists, one of them of 50,000 songs. It prints times and checks none of them (a
//! busy machine is slow); what must not be done on that thread is checked by the tests beside the
//! code, which count work.
//!
//! Not run by default:
//! `cargo test --profile ci-release -p lj-ui --lib speed_probe -- --ignored --nocapture`.

use std::path::Path;
use std::time::Instant;

use iced::Point;
use lj_core::Track;
use lj_library::playlist::PlaylistSerializer;
use lj_library::Playlist;

use super::library_shots::{song, window};
use super::sound_shots::{renderer, scratch, texts};
use crate::app::extra::{PlRef, X};
use crate::app::{App, Message, Page, RowEvent};

const SONGS: usize = 100_000;

fn library() -> Vec<Track> {
    (0..SONGS)
        .map(|i| {
            let album = i / 10;
            let folder = format!("Artist number {:04}/Album number {album:05}", album % 4_000);
            let artist = format!("Artist number {:04}", album % 4_000);
            song(
                &folder,
                &format!("{:02} A song of the library {i:06}", i % 10),
                &[&artist],
                &format!("Album number {album:05}"),
                (i % 10) as u32 + 1,
                1970 + (album % 50) as i32,
            )
        })
        .collect()
}

fn write_playlists(data: &Path, songs: &[Track]) {
    let list = |n: usize, from: usize, count: usize| {
        let ids = (0..count)
            .map(|k| songs[(from + k * 7) % SONGS].id.0.clone())
            .collect();
        PlaylistSerializer::serialize(&Playlist::new(
            format!("pl-{n}"),
            format!("List {n:03}"),
            ids,
        ))
    };
    let mut lines = vec![list(0, 0, 50_000)];
    lines.extend((1..500).map(|n| list(n, n * 131, 100)));
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(data.join("playlists.txt"), lines.join("\n")).unwrap();
}

/// The middle of five runs of `f`, after `ready`, in milliseconds.
fn times(name: &str, a: &mut App, mut ready: impl FnMut(&mut App), mut f: impl FnMut(&mut App)) {
    let mut all: Vec<f64> = (0..5)
        .map(|_| {
            ready(a);
            let began = Instant::now();
            f(a);
            began.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    all.sort_by(f64::total_cmp);
    println!("{name:<44} {:>9.2} ms (most {:.2})", all[2], all[4]);
}

#[test]
#[ignore = "prints times; run by hand"]
fn the_window_thread_in_a_large_library() {
    let root = scratch("speed-probe");
    let songs = library();
    write_playlists(&root.join("data"), &songs);
    let r = renderer();
    let mut a = window(&root, songs);
    let big = PlRef::User("pl-0".into());
    let rest = |_: &mut App| std::thread::sleep(std::time::Duration::from_millis(1500));

    let _ = a.update(Message::Go(Page::Playlists));
    times("Playlists: view", &mut a, |_| {}, |a| drop(a.view()));
    times(
        "Playlists: view and layout",
        &mut a,
        |_| {},
        |a| {
            drop(texts(&r, a));
        },
    );
    times(
        "Playlists: page laid out",
        &mut a,
        |_| {},
        |a| a.rebuild_now(),
    );
    let mut n = 0;
    times("Playlists: one song added", &mut a, rest, |a| {
        n += 1;
        let _ = a.update(Message::X(X::AddTo("pl-1".into(), [n].into())));
    });
    times("Playlists: a playlist moved", &mut a, rest, |a| {
        let _ = a.update(Message::X(X::MovePlaylist("pl-1".into(), 3)));
        let _ = a.update(Message::X(X::MovePlaylist("pl-1".into(), 1)));
    });

    let _ = a.update(Message::Go(Page::Playlist(big)));
    times("50,000 rows: view", &mut a, |_| {}, |a| drop(a.view()));
    times(
        "50,000 rows: page laid out",
        &mut a,
        |_| {},
        |a| a.rebuild_now(),
    );
    times("50,000 rows: a row taken off", &mut a, rest, |a| {
        let _ = a.update(Message::X(X::RemoveFromPlaylist([n].into())));
        n += 7;
    });

    times(
        "Tracks: opened",
        &mut a,
        |_| {},
        |a| {
            let _ = a.update(Message::Go(Page::Tracks));
        },
    );
    times(
        "Albums: opened",
        &mut a,
        |_| {},
        |a| {
            let _ = a.update(Message::Go(Page::Albums));
        },
    );
    times(
        "Folders: opened",
        &mut a,
        |_| {},
        |a| {
            let _ = a.update(Message::Go(Page::Folders));
        },
    );
    a.settings.folders_as_list = true;
    times(
        "Folders as a list: opened",
        &mut a,
        |_| {},
        |a| {
            let _ = a.update(Message::Go(Page::Folders));
        },
    );
    let _ = a.update(Message::Go(Page::Tracks));
    times(
        "Tracks: a row's menu opened",
        &mut a,
        |_| {},
        |a| {
            let at = Point::new(500.0, 300.0);
            let _ = a.update(Message::Row(RowEvent::Context(1, at)));
        },
    );
    a.menu = None;
    times("Shuffle all", &mut a, rest, |a| {
        let _ = a.update(Message::ShuffleAll);
    });
    times(
        "Search: opened",
        &mut a,
        |a| {
            let _ = a.update(Message::Go(Page::Tracks));
        },
        |a| {
            let _ = a.update(Message::Go(Page::Search));
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}
