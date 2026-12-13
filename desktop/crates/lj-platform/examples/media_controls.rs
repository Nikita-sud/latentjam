// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Publishes a made-up track to the system media controls and prints the buttons that arrive.
//! Plays no sound. For checking the "Now Playing" panel and the media keys by hand:
//! `cargo run -p lj-platform --example media_controls`.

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

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("this example is for macOS");
}
