// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Hundreds of songs queued or taken out at once: one change of the queue, not one per song,
//! while the song that plays goes on. No sound device is opened.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use common::*;
use lj_core::{Decoder, DecoderFactory, PcmFormat, Result};
use lj_player::{Command, QueueRow, TrackDescriptor};

/// The app's decoders, counting the files opened.
struct Counting(Arc<AtomicUsize>);

impl DecoderFactory for Counting {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        lj_audio::AppDecoders.open(path)
    }
}

fn songs(dir: &Path, n: usize) -> Vec<TrackDescriptor> {
    let sound = level(3277, 20.0, RATE);
    let path = dir.join("song.wav");
    write_wav(&path, RATE, &sound);
    // Rows of one file: only how often it is opened matters.
    (0..n)
        .map(|i| track(&path, &format!("s{i}"), 20_000))
        .collect()
}

fn ids(rig: &mut Rig) -> Vec<String> {
    let queue = rig.core.publish_now().queue.clone();
    queue.iter().map(|t| t.title.clone().unwrap()).collect()
}

fn names(rows: &[TrackDescriptor]) -> Vec<String> {
    rows.iter().map(|t| t.title.clone().unwrap()).collect()
}

#[test]
fn three_hundred_songs_are_queued_and_removed_in_one_go() {
    let dir = temp_dir("many-songs");
    let data = dir.join("data");
    let all = songs(&dir, 303);
    let (playing, many) = (&all[..3], &all[3..]);
    for next in [true, false] {
        let _ = std::fs::remove_dir_all(&data);
        let opened = Arc::new(AtomicUsize::new(0));
        let format = PcmFormat {
            sample_rate: RATE,
            channels: 2,
        };
        let factory = Arc::new(Counting(opened.clone()));
        let mut rig = Rig::with_factory(config(Some(data.clone())), format, factory);
        rig.send(Command::PlayTracks {
            tracks: playing.to_vec(),
            index: 0,
        });
        rig.run_ms(500);
        let before = opened.swap(0, Ordering::SeqCst);
        assert!(before > 0);
        rig.send(if next {
            Command::PlayNext(many.to_vec())
        } else {
            Command::AddToQueue(many.to_vec())
        });
        assert!(opened.swap(0, Ordering::SeqCst) <= 2, "next {next}");
        let expected = if next {
            [&playing[..1], many, &playing[1..]].concat()
        } else {
            all.clone()
        };
        assert_eq!(ids(&mut rig), names(&expected));
        rig.send(Command::RemoveTracks(
            many.iter().map(|t| t.id.clone()).collect(),
        ));
        assert!(opened.swap(0, Ordering::SeqCst) <= 2, "next {next}");
        assert_eq!(ids(&mut rig), names(playing));
        let heard = rig.run_ms(1_000);
        assert!(heard.iter().all(|s| *s != 0.0), "the song stopped");
    }
}

/// Commands that come one upon another, each opening a file, leave no time for a tick.
#[test]
fn the_song_plays_on_through_a_flood_of_commands() {
    let dir = temp_dir("many-commands");
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: songs(&dir, 4),
        index: 0,
    });
    rig.run_ms(500);
    for _ in 0..200 {
        rig.core.handle(Command::MoveQueueItem {
            from: QueueRow::now(1),
            to: 2,
        });
        // A fortieth of a second passes meanwhile.
        let mut period = vec![0f32; RATE as usize / 40 * 2];
        rig.device.callback.lock().unwrap().as_mut().unwrap()(&mut period);
        assert!(period.iter().all(|s| *s != 0.0), "the song stopped");
    }
}

/// Reads tags as slowly as a tired drive: a tenth of a second passes each time, in which the
/// device takes its sound.
struct SlowDrive {
    callback: Arc<std::sync::Mutex<Option<lj_core::RenderCallback>>>,
    silent: Arc<AtomicUsize>,
}

impl lj_core::TagReader for SlowDrive {
    fn read(&self, _: &Path) -> Result<lj_core::TagInfo> {
        let mut period = vec![0f32; RATE as usize / 10 * 2];
        self.callback.lock().unwrap().as_mut().unwrap()(&mut period);
        if period.contains(&0.0) {
            self.silent.fetch_add(1, Ordering::SeqCst);
        }
        Ok(lj_core::TagInfo::default())
    }
}

/// An album from outside the library is opened: what plays goes on while its files are read.
#[test]
fn the_song_plays_on_while_opened_files_are_read() {
    let dir = temp_dir("many-opened");
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: songs(&dir, 1),
        index: 0,
    });
    rig.run_ms(500);
    let silent = Arc::new(AtomicUsize::new(0));
    rig.core.set_tag_reader(Arc::new(SlowDrive {
        callback: rig.device.callback.clone(),
        silent: silent.clone(),
    }));
    let album: Vec<_> = (0..40)
        .map(|i| {
            let path = dir.join(format!("other {i}.wav"));
            write_wav(&path, RATE, &level(1000 + i, 1.0, RATE));
            path
        })
        .collect();
    rig.core.handle(Command::OpenFiles(album));
    assert_eq!(silent.load(Ordering::SeqCst), 0, "the song stopped");
    let queue = rig.core.publish_now().queue.clone();
    let ids: std::collections::HashSet<_> = queue.iter().map(|t| t.id.clone()).collect();
    assert_eq!((queue.len(), ids.len()), (40, 40), "each its own song");
}
