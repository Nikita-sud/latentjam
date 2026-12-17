// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A walk through the window's pages on a timer, for measuring what each page costs (memory,
//! frames) from outside the process: `LATENTJAM_TOUR=<seconds per step>`. Each step is written
//! to standard error as `[tour] <n> <step> <ms since the Unix epoch>` when it is taken, so a
//! sampler started beside the app can name its samples. The steps are ordinary messages: the
//! pages, the Map zoomed and moved, Page Down on the long lists (covers come in as rows pass),
//! album pages, the queue, a track played (into whatever output the app was given), the big
//! player while the window's size changes (the size is only reported to the page, the window
//! keeps its own), and the rest after.
//!
//! Debug builds only (`debug_assertions`): a shipped build never reads the variable. To measure
//! an optimised build, build the release profile with its debug assertions turned on
//! (`CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build --release --target-dir <elsewhere>`).

use std::time::Duration;

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use iced::Task;

use super::map::lens::MapLens;
use super::map::Mp;
use super::{Message, Page, Panel};

/// The steps: a name for the log and the message it sends (none: only a mark).
fn steps() -> Vec<(&'static str, Option<Message>)> {
    let key = |k: Named| Some(Message::Key(Key::Named(k), Modifiers::empty()));
    let mut s: Vec<(&'static str, Option<Message>)> = vec![("start", None)];
    s.push(("for-you", Some(Message::Go(Page::ForYou))));
    s.push(("map", Some(Message::Go(Page::Map))));
    // Zoomed in and moved about: each view a new picture of the dots, larger than the canvas.
    let map = |m: Mp| Some(Message::Map(m));
    for _ in 0..3 {
        s.push(("map-zoom-in", map(Mp::ZoomBy(1.6))));
    }
    for (dx, dy) in [(240.0, 0.0), (0.0, 180.0), (-320.0, -60.0)] {
        s.push(("map-pan", map(Mp::Pan(dx, dy))));
        s.push(("map-settle", map(Mp::Settle)));
    }
    s.push(("map-lens", map(Mp::Lens(MapLens::NeverPlayed))));
    s.push(("map-lens-back", map(Mp::Lens(MapLens::Worlds))));
    s.push(("map-reset", map(Mp::Reset)));
    s.push(("playlists", Some(Message::Go(Page::Playlists))));
    s.push(("tracks", Some(Message::Go(Page::Tracks))));
    for _ in 0..8 {
        s.push(("tracks-page-down", key(Named::PageDown)));
    }
    s.push(("tracks-end", key(Named::End)));
    s.push(("albums", Some(Message::Go(Page::Albums))));
    for _ in 0..6 {
        s.push(("albums-page-down", key(Named::PageDown)));
    }
    s.push(("albums-end", key(Named::End)));
    // Album pages spread over the library (each with its own cover), then the grid again.
    for n in [0, 37, 74, 111, 148, 185] {
        s.push(("album", Some(Message::GoAlbumAt(n))));
    }
    s.push(("albums-again", Some(Message::Go(Page::Albums))));
    s.push(("artists", Some(Message::Go(Page::Artists))));
    s.push(("genres", Some(Message::Go(Page::Genres))));
    s.push(("folders", Some(Message::Go(Page::Folders))));
    s.push(("statistics", Some(Message::Go(Page::Statistics))));
    s.push(("settings", Some(Message::Go(Page::Settings))));
    s.push(("tracks-again", Some(Message::Go(Page::Tracks))));
    s.push(("queue", Some(Message::TogglePanel(Panel::Queue))));
    s.push(("queue-closed", Some(Message::ClosePanel)));
    s.push(("first-row", key(Named::Home)));
    s.push(("play", key(Named::Enter)));
    s.push(("playing", None));
    s.push(("big-player", Some(Message::BigPlayer(true))));
    // The window's size as a drag would report it: the big player's cover follows it.
    for (w, h) in [
        (1180.0, 780.0),
        (1100.0, 740.0),
        (1020.0, 700.0),
        (960.0, 660.0),
        (1060.0, 720.0),
        (1160.0, 770.0),
        (1240.0, 810.0),
        (1280.0, 832.0),
    ] {
        s.push((
            "big-player-resize",
            Some(Message::Resized(iced::Size::new(w, h))),
        ));
    }
    s.push(("big-player-closed", Some(Message::BigPlayer(false))));
    s.push(("playing-for-you", Some(Message::Go(Page::ForYou))));
    s.push((
        "stop",
        Some(Message::Key(Key::Character(" ".into()), Modifiers::empty())),
    ));
    for _ in 0..3 {
        s.push(("rest", None));
    }
    s.push(("end", None));
    s
}

/// The walk, when `LATENTJAM_TOUR` asks for one; nothing otherwise.
pub fn start() -> Task<Message> {
    if !cfg!(debug_assertions) {
        return Task::none();
    }
    let Some(seconds) = std::env::var("LATENTJAM_TOUR")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|s| *s > 0.0)
    else {
        return Task::none();
    };
    let (mut tx, rx) = iced::futures::channel::mpsc::channel(1);
    let spawned = std::thread::Builder::new()
        .name("lj-ui-tour".into())
        .spawn(move || {
            let dwell = Duration::from_secs_f64(seconds);
            for (n, (name, message)) in steps().into_iter().enumerate() {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                eprintln!("[tour] {n} {name} {ms}");
                if let Some(m) = message {
                    if iced::futures::executor::block_on(iced::futures::SinkExt::send(&mut tx, m))
                        .is_err()
                    {
                        return;
                    }
                }
                std::thread::sleep(dwell);
            }
        });
    if spawned.is_err() {
        return Task::none();
    }
    Task::run(rx, |m| m)
}
