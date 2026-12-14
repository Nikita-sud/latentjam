// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system media controls get the playing track's cover as the file stores it, once a track.
//! No sound device is opened.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use lj_core::{Artwork, MediaButton, MediaControls, NowPlaying};
use lj_player::Command;

/// A tiny "JPEG": the magic and some bytes; the panel gets it untouched.
const PICTURE: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4, 5, 0xFF, 0xD9];

/// A FLAC file with a PICTURE block holding [`PICTURE`].
fn flac_with_cover(rate: u32, frames: &[[i16; 2]]) -> Vec<u8> {
    let mut b = flac_bytes(rate, frames);
    // STREAMINFO is no longer the last metadata block.
    b[4] &= 0x7F;
    let mime = b"image/jpeg";
    let mut body = Vec::new();
    body.extend_from_slice(&3u32.to_be_bytes()); // front cover
    body.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    body.extend_from_slice(mime);
    body.extend_from_slice(&0u32.to_be_bytes()); // no description
    for v in [1u32, 1, 24, 0] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    body.extend_from_slice(&(PICTURE.len() as u32).to_be_bytes());
    body.extend_from_slice(PICTURE);
    let mut block = vec![0x80 | 6];
    block.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    block.extend_from_slice(&body);
    b.splice(42..42, block);
    b
}

#[derive(Default)]
struct Seen {
    artwork: Vec<Option<Artwork>>,
    titles: Vec<String>,
}

struct Panel(Arc<Mutex<Seen>>);

impl MediaControls for Panel {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>) {
        let title = now.map(|n| n.title.clone()).unwrap_or_default();
        let mut s = self.0.lock().unwrap();
        if s.titles.last() != Some(&title) {
            s.titles.push(title);
        }
    }

    fn set_button_handler(&mut self, _: Box<dyn Fn(MediaButton) + Send>) {}

    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        self.0.lock().unwrap().artwork.push(artwork);
    }
}

#[test]
fn the_cover_goes_to_the_media_panel_once_per_track() {
    let dir = temp_dir("media-art");
    let with = dir.join("with.flac");
    let without = dir.join("without.flac");
    std::fs::write(&with, flac_with_cover(RATE, &level(3000, 1.0, RATE))).unwrap();
    write_flac(&without, RATE, &level(3000, 1.0, RATE));
    assert_eq!(
        lj_player::read_artwork(&with).map(|a| a.bytes.to_vec()),
        Some(PICTURE.to_vec())
    );
    assert_eq!(lj_player::read_artwork(&without), None);

    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut rig = Rig::new(config(None));
    rig.core.set_media_controls(Box::new(Panel(seen.clone())));
    let tracks = vec![track(&with, "with", 1000), track(&without, "without", 1000)];
    rig.send(Command::PlayTracks { tracks, index: 0 });
    // The cover is read on a thread; let it answer while the first track plays.
    for _ in 0..40 {
        rig.run_ms(20);
        std::thread::sleep(std::time::Duration::from_millis(5));
        if !seen.lock().unwrap().artwork.is_empty() {
            break;
        }
    }
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.artwork.len(), 1, "one cover for the first track");
        let art = s.artwork[0].as_ref().expect("the first track has a cover");
        assert_eq!(&*art.bytes, PICTURE);
        assert_eq!(art.mime, "image/jpeg");
    }
    rig.send(Command::Next);
    for _ in 0..40 {
        rig.run_ms(20);
        std::thread::sleep(std::time::Duration::from_millis(5));
        if seen.lock().unwrap().artwork.len() > 1 {
            break;
        }
    }
    rig.run_ms(200);
    let s = seen.lock().unwrap();
    assert_eq!(s.artwork.len(), 2, "one answer a track, not one a tick");
    assert_eq!(s.artwork[1], None, "a file without a cover clears it");
    let _ = std::fs::remove_dir_all(&dir);
}
