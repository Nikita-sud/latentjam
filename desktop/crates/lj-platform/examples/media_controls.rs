// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Publishes a made-up track to the system media controls and prints the buttons that arrive.
//! Plays no sound. For checking the "Now Playing" panel and the media keys by hand:
//! `cargo run -p lj-platform --example media_controls`.
//!
//! On Linux it serves MPRIS on the session bus and acts like a player without sound: play and
//! pause, seeks, next and previous, repeat, shuffle and volume change what it publishes, so a
//! client (`playerctl`, `gdbus`, a desktop's media panel) sees its requests take effect.

#[cfg(target_os = "macos")]
fn main() {
    use lj_core::{MediaControls, NowPlaying};

    let mut controls = lj_platform::SystemMediaControls::new();
    controls.set_button_handler(Box::new(|button| println!("button {button:?}")));
    controls.set_now_playing(Some(&NowPlaying {
        title: "Проверка — media controls".into(),
        artist: "LatentJam".into(),
        album: "Desktop".into(),
        duration_ms: 240_000,
        position_ms: 30_000,
        playing: true,
    }));
    println!("published; waiting for buttons");
    // The system delivers the buttons on the main thread's run loop.
    objc2_foundation::NSRunLoop::mainRunLoop().run();
}

#[cfg(target_os = "linux")]
fn main() {
    use std::sync::mpsc;
    use std::time::Instant;

    use lj_core::{
        Artwork, MediaButton, MediaCommand, MediaControls, MediaDetails, MediaRepeat, NowPlaying,
    };

    enum Event {
        Button(MediaButton),
        Command(MediaCommand),
    }

    let mut controls = match lj_platform::SystemMediaControls::connect() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("no session bus: {e}");
            std::process::exit(1);
        }
    };
    println!("serving MPRIS as {}", controls.bus_name());
    let (tx, rx) = mpsc::channel();
    let commands = tx.clone();
    controls.set_button_handler(Box::new(move |b| {
        let _ = tx.send(Event::Button(b));
    }));
    controls.set_command_handler(Box::new(move |c| {
        let _ = commands.send(Event::Command(c));
    }));

    let tracks = [("one", "Проверка — media controls"), ("two", "Second")];
    let mut index = 0;
    let mut now = NowPlaying {
        title: tracks[0].1.into(),
        artist: "LatentJam, Desktop".into(),
        album: "Desktop".into(),
        duration_ms: 240_000,
        position_ms: 30_000,
        playing: true,
    };
    let mut details = MediaDetails {
        track_id: tracks[0].0.into(),
        path: Some("/tmp/Music/Проверка 1.flac".into()),
        artists: vec!["LatentJam".into(), "Desktop".into()],
        album_artists: vec!["LatentJam".into()],
        genres: MediaDetails::split_joined("Electronic; Ambient"),
        track_number: Some(1),
        disc_number: Some(1),
        repeat: MediaRepeat::Off,
        ..MediaDetails::default()
    };
    // A picture's first bytes are enough for a client to get a file to read.
    controls.set_artwork(Some(Artwork {
        bytes: std::sync::Arc::from(&b"\x89PNG\r\n\x1a\nnot a real picture"[..]),
        mime: "image/png".into(),
    }));
    controls.set_details(Some(&details));
    controls.set_now_playing(Some(&now));
    let mut since = Instant::now();
    println!("published; waiting for requests");

    for event in rx {
        // The position runs on while playing, as a player's would.
        if now.playing {
            let ran = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
            now.position_ms = now.position_ms.saturating_add(ran).min(now.duration_ms);
        }
        since = Instant::now();
        match event {
            Event::Button(b) => {
                println!("button {b:?}");
                match b {
                    MediaButton::Play => now.playing = true,
                    MediaButton::Pause => now.playing = false,
                    MediaButton::Toggle => now.playing = !now.playing,
                    MediaButton::Stop => {
                        now.playing = false;
                        now.position_ms = 0;
                    }
                    MediaButton::SeekTo(ms) => now.position_ms = ms.min(now.duration_ms),
                    MediaButton::Next | MediaButton::Previous => {
                        index = 1 - index;
                        now.title = tracks[index].1.into();
                        now.position_ms = 0;
                        details.track_id = tracks[index].0.into();
                        details.track_number = Some(index as u32 + 1);
                    }
                }
            }
            Event::Command(c) => {
                println!("command {c:?}");
                match c {
                    MediaCommand::SetRepeat(r) => details.repeat = r,
                    MediaCommand::SetShuffle(s) => details.shuffle = s,
                    MediaCommand::SetVolume(v) => details.volume = v.min(1.0),
                    MediaCommand::Quit => break,
                    MediaCommand::OpenFile(_) | MediaCommand::Raise => {}
                }
            }
        }
        controls.set_details(Some(&details));
        controls.set_now_playing(Some(&now));
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("this example is for macOS and Linux");
}
