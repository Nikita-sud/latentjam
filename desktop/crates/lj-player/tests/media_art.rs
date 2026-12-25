// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system media controls get the playing track's cover as the file stores it, once a track.
//! No sound device is opened.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use common::*;
use lj_core::{
    Artwork, MediaButton, MediaControls, MediaDetails, MediaRepeat, NowPlaying, TrackId,
};
use lj_player::{Command, RepeatMode, ShuffleMode};

/// A tiny "JPEG": the magic and some bytes; the panel gets it untouched.
const PICTURE: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 5, 3, 4, 5, 0xFF, 0xD9];

/// A FLAC file with a PICTURE block holding [`PICTURE`].
fn flac_with_cover(rate: u32, frames: &[[i16; 2]]) -> Vec<u8> {
    flac_with_picture(rate, frames, PICTURE, b"image/jpeg")
}

/// A FLAC file with a PICTURE block holding `picture`, said to be `mime`.
fn flac_with_picture(rate: u32, frames: &[[i16; 2]], picture: &[u8], mime: &[u8]) -> Vec<u8> {
    let mut b = flac_bytes(rate, frames);
    // STREAMINFO is no longer the last metadata block.
    b[4] &= 0x7F;
    let mut body = Vec::new();
    body.extend_from_slice(&3u32.to_be_bytes()); // front cover
    body.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    body.extend_from_slice(mime);
    body.extend_from_slice(&0u32.to_be_bytes()); // no description
    for v in [1u32, 1, 24, 0] {
        body.extend_from_slice(&v.to_be_bytes());
    }
    body.extend_from_slice(&(picture.len() as u32).to_be_bytes());
    body.extend_from_slice(picture);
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

/// A 2 × 1 BMP, 24-bit, bottom-up: a red pixel and a blue one, the row padded to 8 bytes.
fn bmp() -> Vec<u8> {
    let mut bmp = b"BM".to_vec();
    bmp.extend_from_slice(&(14u32 + 40 + 8).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&(14u32 + 40).to_le_bytes());
    let mut info = [0u8; 40];
    info[0] = 40;
    info[4] = 2;
    info[8] = 1;
    info[12] = 1;
    info[14] = 24;
    bmp.extend_from_slice(&info);
    bmp.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
    bmp
}

#[test]
fn a_cover_the_panels_may_not_read_reaches_them_as_a_png() {
    // MPRIS clients take a file of a kind they know; a BMP cover goes out as a PNG of its pixels.
    let dir = temp_dir("media-art-bmp");
    let path = dir.join("bmp.flac");
    std::fs::write(
        &path,
        flac_with_picture(RATE, &level(300, 1.0, RATE), &bmp(), b"image/bmp"),
    )
    .unwrap();
    let art = lj_player::read_artwork(&path).expect("a cover");
    assert_eq!(art.mime, "image/png");
    assert!(art.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    // IHDR: two by one.
    assert_eq!(&art.bytes[16..24], &[0, 0, 0, 2, 0, 0, 0, 1]);
    assert!(!lj_platform::pictures::whole::cut_short(&art.bytes));
}

#[test]
fn a_track_without_a_cover_gives_the_panels_its_folders() {
    let dir = temp_dir("media-art-beside");
    let with = dir.join("with.flac");
    let without = dir.join("without.flac");
    std::fs::write(&with, flac_with_cover(RATE, &level(300, 1.0, RATE))).unwrap();
    write_flac(&without, RATE, &level(300, 1.0, RATE));
    assert_eq!(lj_player::read_artwork(&without), None);
    std::fs::write(dir.join("Folder.bmp"), bmp()).unwrap();
    assert_eq!(lj_player::read_artwork(&without), None);
    // A picture's kind is told by its bytes, not by its name.
    std::fs::write(dir.join("Cover.jpg"), bmp()).unwrap();
    let art = lj_player::read_artwork(&without).expect("the folder's cover");
    assert_eq!(art.mime, "image/png");
    assert_eq!(
        lj_player::read_artwork(&with).map(|a| a.bytes.to_vec()),
        Some(PICTURE.to_vec())
    );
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

/// The playing song's cover edited: the panel gets the new one, playing or paused; an edit of
/// another file sends nothing.
#[test]
fn a_cover_edited_while_its_song_plays_reaches_the_media_panel() {
    let dir = temp_dir("media-art-edited");
    let path = dir.join("song.flac");
    let other = dir.join("other.flac");
    let frames = level(3000, 10.0, RATE);
    std::fs::write(&path, flac_with_cover(RATE, &frames)).unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut rig = Rig::new(config(None));
    rig.core.set_media_controls(Box::new(Panel(seen.clone())));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "song", 10_000)],
        index: 0,
    });
    // A cover is read on a thread of its own, however long that takes here; the music stands
    // still meanwhile, but for the half second to the next state.
    let covers = |rig: &mut Rig, n: usize| -> Vec<u8> {
        rig.run_ms(600);
        let start = std::time::Instant::now();
        while seen.lock().unwrap().artwork.len() < n {
            assert!(start.elapsed().as_secs() < 60, "no cover {n}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            rig.core.tick();
        }
        let s = seen.lock().unwrap();
        assert_eq!(s.artwork.len(), n);
        s.artwork[n - 1].as_ref().expect("a cover").bytes.to_vec()
    };
    assert_eq!(covers(&mut rig, 1), PICTURE);

    let second = [&PICTURE[..6], &[9, 9, 9], &PICTURE[9..]].concat();
    std::fs::write(
        &path,
        flac_with_picture(RATE, &frames, &second, b"image/jpeg"),
    )
    .unwrap();
    rig.send(Command::Reread(vec![path.clone()]));
    assert_eq!(covers(&mut rig, 2), second);

    rig.send(Command::Pause);
    rig.run_ms(2_000);
    std::fs::write(&path, flac_with_cover(RATE, &frames)).unwrap();
    rig.send(Command::Reread(vec![path]));
    assert_eq!(covers(&mut rig, 3), PICTURE);

    rig.send(Command::Reread(vec![other]));
    assert_eq!(covers(&mut rig, 3), PICTURE);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Waits until the panel was told `n` covers, and gives them.
fn told(rig: &mut Rig, seen: &Mutex<Seen>, n: usize) -> Vec<Option<Vec<u8>>> {
    let start = std::time::Instant::now();
    while seen.lock().unwrap().artwork.len() < n {
        assert!(start.elapsed().as_secs() < 60, "no cover {n}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        rig.core.tick();
    }
    let seen = seen.lock().unwrap();
    (seen.artwork.iter())
        .map(|a| a.as_ref().map(|a| a.bytes.to_vec()))
        .collect()
}

/// A picture put beside the playing song reaches the panel once the library was read again.
#[test]
fn a_picture_put_beside_the_playing_song_reaches_the_media_panel() {
    let dir = temp_dir("media-art-put");
    let path = dir.join("bare.flac");
    write_flac(&path, RATE, &level(3000, 10.0, RATE));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut rig = Rig::new(config(None));
    rig.core.set_media_controls(Box::new(Panel(seen.clone())));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "bare", 10_000)],
        index: 0,
    });
    assert_eq!(told(&mut rig, &seen, 1), [None]);
    std::fs::write(dir.join("Cover.jpg"), PICTURE).unwrap();
    rig.send(Command::SetLibrary(Default::default()));
    rig.run_ms(600);
    assert_eq!(told(&mut rig, &seen, 2), [None, Some(PICTURE.to_vec())]);
    // The same one is not sent again; another in its place is, and that it is gone.
    rig.send(Command::SetLibrary(Default::default()));
    std::thread::sleep(std::time::Duration::from_millis(200));
    rig.run_ms(600);
    let second = [&PICTURE[..6], &[9, 9, 9], &PICTURE[9..]].concat();
    // Whole at once: the reading asked for last may still be going on.
    std::fs::write(dir.join("new"), &second).unwrap();
    std::fs::rename(dir.join("new"), dir.join("Cover.jpg")).unwrap();
    rig.send(Command::SetLibrary(Default::default()));
    rig.run_ms(600);
    assert_eq!(told(&mut rig, &seen, 3)[2..], [Some(second)]);
    std::fs::remove_file(dir.join("Cover.jpg")).unwrap();
    rig.send(Command::SetLibrary(Default::default()));
    rig.run_ms(600);
    assert_eq!(told(&mut rig, &seen, 4)[3..], [None]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A start with the drive of the saved song away: the panel has its cover once the drive is back
/// and Play is pressed.
#[test]
fn a_song_whose_drive_comes_back_has_its_cover_on_the_media_panel() {
    let dir = temp_dir("media-art-away");
    let (data, drive, away) = (dir.join("data"), dir.join("drive"), dir.join("away"));
    std::fs::create_dir_all(&drive).unwrap();
    let path = drive.join("song.flac");
    std::fs::write(&path, flac_with_cover(RATE, &level(3000, 10.0, RATE))).unwrap();
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "song", 10_000)],
        index: 0,
    });
    rig.run_ms(1_000);
    rig.send(Command::Pause);
    rig.run_ms(500);
    rig.send(Command::Shutdown);
    drop(rig);

    std::fs::rename(&drive, &away).unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut rig = Rig::new(config(Some(data)));
    rig.core.set_media_controls(Box::new(Panel(seen.clone())));
    rig.core.publish_now();
    assert_eq!(told(&mut rig, &seen, 1), [None]);
    std::fs::rename(&away, &drive).unwrap();
    rig.send(Command::Play);
    rig.run_ms(500);
    assert_eq!(told(&mut rig, &seen, 2), [None, Some(PICTURE.to_vec())]);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The positions the panel was told.
struct Positions(Arc<Mutex<Vec<i64>>>);

impl MediaControls for Positions {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>) {
        let position = now.map_or(-1, |n| n.position_ms as i64);
        self.0.lock().unwrap().push(position);
    }
    fn set_button_handler(&mut self, _: Box<dyn Fn(MediaButton) + Send>) {}
}

/// The panel moves its position on by itself: a jump is told to it at once, the last of many
/// quick ones for sure, and nothing wakes the player after that.
#[test]
fn a_seek_reaches_the_media_panel_at_once() {
    let dir = temp_dir("media-seek");
    let path = dir.join("long.wav");
    write_wav(&path, RATE, &level(3000, 30.0, RATE));
    let told = Arc::new(Mutex::new(Vec::new()));
    let take = || std::mem::take(&mut *told.lock().unwrap());
    let mut rig = Rig::new(config(None));
    rig.core
        .set_media_controls(Box::new(Positions(told.clone())));
    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "long", 30_000)],
        index: 0,
    });
    rig.run_ms(1_000);
    rig.send(Command::Pause);
    rig.run_ms(2_000);
    assert!(rig.core.idle());
    assert_eq!(rig.core.idle_wait_ms(), None);
    // Where the fade of the pause ended, not where it began.
    assert_eq!(take().last(), Some(&rig.core.publish_now().position_ms));
    take();

    // At rest, also a small step.
    rig.clock.fetch_add(200, Ordering::SeqCst);
    rig.send(Command::SeekTo(5_000));
    assert_eq!(take(), [5_000]);
    rig.clock.fetch_add(200, Ordering::SeqCst);
    rig.send(Command::SeekTo(5_300));
    assert_eq!(take(), [5_300]);
    assert_eq!(rig.core.idle_wait_ms(), None);

    // A dragged scrubber: a hundred places a second.
    for i in 1..=25 {
        rig.clock.fetch_add(10, Ordering::SeqCst);
        rig.send(Command::SeekTo(6_000 + i * 100));
    }
    assert_eq!(take(), [7_000, 8_000]);
    let wait = rig.core.idle_wait_ms().expect("the last place is owed");
    assert!((1..=100).contains(&wait), "{wait}");
    rig.clock.fetch_add(wait, Ordering::SeqCst);
    rig.core.tick();
    assert_eq!(take(), [8_500]);
    assert_eq!(rig.core.idle_wait_ms(), None, "a timer is left");

    // Playing along, the panel is told about once a second.
    rig.send(Command::Play);
    rig.run_ms(1_000);
    take();
    rig.run_ms(5_000);
    let steady = take();
    assert!((3..=6).contains(&steady.len()), "{steady:?}");
    // A seek between two of those does not wait for the next.
    while told.lock().unwrap().is_empty() {
        rig.render_block();
    }
    rig.run_ms(300);
    take();
    rig.send(Command::SeekTo(20_000));
    let jump = take();
    assert_eq!(jump.len(), 1, "{jump:?}");
    assert!((20_000..=20_100).contains(&jump[0]), "{jump:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the panel was told, in order: details ("D") and titles ("N").
type Told = Arc<Mutex<Vec<(char, Option<MediaDetails>)>>>;

struct Recorder(Told);

impl MediaControls for Recorder {
    fn set_now_playing(&mut self, _: Option<&NowPlaying>) {
        self.0.lock().unwrap().push(('N', None));
    }
    fn set_button_handler(&mut self, _: Box<dyn Fn(MediaButton) + Send>) {}
    fn set_details(&mut self, details: Option<&MediaDetails>) {
        self.0.lock().unwrap().push(('D', details.cloned()));
    }
}

/// MPRIS needs every artist as its own entry, the details before the title they go with, and
/// nothing sent again while only the position moves.
#[test]
fn the_media_panel_gets_the_artists_as_a_list_and_details_only_on_change() {
    let dir = temp_dir("media-details");
    let path = dir.join("duet.flac");
    write_flac(&path, RATE, &level(3000, 2.0, RATE));
    let song = lj_core::Track {
        id: TrackId("duet".into()),
        path: path.clone(),
        title: "Duet".into(),
        artists: vec!["Ada Lumen".into(), "Kai, Jr.".into()],
        credit: None,
        album: Some("Album".into()),
        album_artist: Some("Ada Lumen; Kai, Jr.".into()),
        track_number: Some(4),
        disc_number: None,
        year: None,
        original_year: None,
        genre: Some("Rock; Pop".into()),
        duration_ms: 2000,
        file_size: 1,
        mtime_ms: 0,
        added_ms: 0,
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut rig = Rig::new(config(None));
    rig.core
        .set_media_controls(Box::new(Recorder(seen.clone())));
    rig.send(Command::SetLibrary(Arc::from(vec![song.clone()])));
    rig.send(Command::PlayTracks {
        tracks: vec![lj_player::TrackDescriptor::from(&song)],
        index: 0,
    });
    rig.run_ms(100);
    let details = |s: &[(char, Option<MediaDetails>)]| -> Vec<Option<MediaDetails>> {
        s.iter()
            .filter(|(k, _)| *k == 'D')
            .map(|(_, d)| d.clone())
            .collect()
    };
    {
        let s = seen.lock().unwrap();
        let d = details(&s);
        assert_eq!(d.len(), 1, "one set of details for the track: {d:?}");
        let d = d[0].as_ref().expect("a track plays");
        // The library's list, not the joined credit ("Ada Lumen, Kai, Jr." splits wrongly).
        assert_eq!(d.artists, ["Ada Lumen", "Kai, Jr."]);
        assert_eq!(d.album_artists, ["Ada Lumen", "Kai, Jr."]);
        assert_eq!(d.genres, ["Rock", "Pop"]);
        assert_eq!(d.track_number, Some(4));
        assert_eq!(d.track_id, "duet");
        assert_eq!(d.path.as_deref(), Some(path.as_path()));
        assert_eq!(d.repeat, MediaRepeat::Off);
        // The details come right before a title.
        let at = s.iter().position(|(k, _)| *k == 'D').unwrap();
        assert_eq!(s.get(at + 1).map(|x| x.0), Some('N'));
    }
    // The position runs on: no new details.
    rig.run_ms(600);
    assert_eq!(details(&seen.lock().unwrap()).len(), 1);
    // Repeat, shuffle and volume are new details, each sent once.
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.send(Command::SetVolume(0.5));
    rig.run_ms(100);
    let d = details(&seen.lock().unwrap());
    assert_eq!(d.len(), 3, "{d:?}");
    let last = d.last().unwrap().as_ref().unwrap();
    assert_eq!(last.repeat, MediaRepeat::All);
    assert_eq!(last.volume, 0.5);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The system controls' shuffle switch: on turns shuffle on and leaves it on; off ends it.
#[test]
fn the_media_shuffle_switch_turns_shuffle_on_and_off() {
    let dir = temp_dir("media-shuffle");
    let tracks: Vec<_> = (0..4)
        .map(|i| {
            let p = dir.join(format!("{i}.flac"));
            write_flac(&p, RATE, &level(3000, 0.5, RATE));
            track(&p, &format!("t{i}"), 500)
        })
        .collect();
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.send(Command::SetShuffled(true));
    assert_eq!(rig.core.state().shuffle_mode, ShuffleMode::On);
    let order: Vec<_> = rig
        .core
        .state()
        .queue
        .iter()
        .map(|t| t.id.clone())
        .collect();
    rig.send(Command::SetShuffled(true));
    let again: Vec<_> = rig
        .core
        .state()
        .queue
        .iter()
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(order, again, "on again does not shuffle again");
    rig.send(Command::SetShuffled(false));
    assert_eq!(rig.core.state().shuffle_mode, ShuffleMode::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A FLAC file whose Vorbis comments are `entries`.
fn flac_with_comments(rate: u32, frames: &[[i16; 2]], entries: &[&str]) -> Vec<u8> {
    let mut b = flac_bytes(rate, frames);
    b[4] &= 0x7F;
    let vendor = b"test";
    let mut body = Vec::new();
    body.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    body.extend_from_slice(vendor);
    body.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        body.extend_from_slice(&(e.len() as u32).to_le_bytes());
        body.extend_from_slice(e.as_bytes());
    }
    let mut block = vec![0x80 | 4];
    block.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    block.extend_from_slice(&body);
    b.splice(42..42, block);
    b
}

/// A file opened from outside the library keeps its own list of artists for the panel.
#[test]
fn an_opened_file_gives_the_media_panel_its_own_artists() {
    let dir = temp_dir("media-opened");
    let path = dir.join("opened.flac");
    std::fs::write(
        &path,
        flac_with_comments(
            RATE,
            &level(3000, 1.0, RATE),
            &[
                "TITLE=Opened",
                "ARTIST=Ada Lumen & Kai, Jr.",
                "ARTISTS=Ada Lumen",
                "ARTISTS=Kai, Jr.",
            ],
        ),
    )
    .unwrap();
    let seen: Told = Arc::new(Mutex::new(Vec::new()));
    let mut rig = Rig::new(config(None));
    rig.core
        .set_media_controls(Box::new(Recorder(seen.clone())));
    // Played once with no tag reader (no artists), as a queue saved before can bring the same
    // track back: opening it again must still give its list.
    rig.send(Command::OpenFiles(vec![path.clone()]));
    rig.run_ms(50);
    rig.core.set_tag_reader(Arc::new(lj_audio::OwnTagReader));
    rig.send(Command::OpenFiles(vec![path]));
    rig.run_ms(100);
    let s = seen.lock().unwrap();
    let d = s
        .iter()
        .rev()
        .find_map(|(k, d)| (*k == 'D').then_some(d.clone()))
        .flatten()
        .expect("details for the opened file");
    assert_eq!(d.artists, ["Ada Lumen", "Kai, Jr."]);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With nothing loaded the panel still hears the volume and the repeat; and Next is offered only
/// where it leads somewhere.
#[test]
fn the_media_panel_gets_the_players_settings_and_no_dead_next() {
    let dir = temp_dir("media-settings");
    let path = dir.join("one.wav");
    write_wav(&path, RATE, &level(3000, 5.0, RATE));
    let seen: Told = Arc::default();
    let mut rig = Rig::new(config(None));
    rig.core
        .set_media_controls(Box::new(Recorder(seen.clone())));
    let last = |rig: &mut Rig| {
        rig.run_ms(100);
        let s = seen.lock().unwrap();
        let details = s.iter().rev().find(|(k, _)| *k == 'D');
        details.and_then(|(_, d)| d.clone()).expect("details")
    };
    rig.send(Command::SetVolume(0.2));
    rig.send(Command::SetRepeat(RepeatMode::One));
    let d = last(&mut rig);
    assert_eq!((d.volume, d.repeat), (0.2, MediaRepeat::One));
    assert_eq!(d.track_id, "");

    rig.send(Command::PlayTracks {
        tracks: vec![track(&path, "one", 5_000)],
        index: 0,
    });
    let d = last(&mut rig);
    assert_eq!((d.volume, d.can_go_next), (0.2, false));
    rig.send(Command::SetRepeat(RepeatMode::All));
    assert!(last(&mut rig).can_go_next);
    let _ = std::fs::remove_dir_all(&dir);
}
