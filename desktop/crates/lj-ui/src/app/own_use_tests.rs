// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! LatentJam's own reading of a song never stands in the way of saving its tags or of moving its
//! file away, so "another program is using the file" is never said of LatentJam itself. The
//! player does not let go of a file before either: it reads on, and on Windows that goes only
//! while every handle of ours shares the file for reading, writing and deletion. Here a song
//! plays into a silent output, and beside it every way the program opens a song's file is held
//! open. Temp folders and synthetic files only.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lj_core::{DecoderFactory, Track, TrackId};
use lj_player::{Command, Player, PlayerConfig, PlayerCore, TrackDescriptor};

use super::delete::{delete_files, Kept, Target, Trash};
use super::tagform::{self, Field, Saved, TagForm};

/// An ID3v2.3 title without room after it (a longer one rewrites the file), then `seconds` of
/// silent MPEG frames.
fn mp3(seconds: usize) -> Vec<u8> {
    let title = b"\0Old title";
    let mut out = b"ID3\x03\x00\x00\0\0\0".to_vec();
    out.push(10 + title.len() as u8);
    out.extend_from_slice(b"TIT2\0\0\0");
    out.push(title.len() as u8);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(title);
    for _ in 0..seconds * 44_100 / 1152 {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        out.extend_from_slice(&[0; 413]);
    }
    out
}

/// The file has a handle of ours open: Windows refuses one that shares it with nobody. (The
/// other systems do not tell.)
fn assert_held(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let alone = std::fs::File::options().read(true).share_mode(0).open(path);
        let e = alone.expect_err("the file is held open by the program");
        assert!(lj_platform::in_use::is(&e), "{e}");
    }
    #[cfg(not(windows))]
    let _ = path;
}

fn retitle(root: &Path, path: &Path, title: &str) {
    let mut form = TagForm::new(
        path.to_path_buf(),
        "song".into(),
        &tagform::read(path).expect("the tags read"),
    );
    form.set(Field::Title, title.into());
    assert_eq!(
        tagform::save(
            &root.join("tag-recovery"),
            path,
            "song",
            &form.edits(),
            &form.seen
        ),
        Saved::Done,
        "{title}"
    );
    assert_eq!(
        tagform::read(path).unwrap().title.as_deref(),
        Some(title),
        "saved"
    );
}

/// The delete of the window and of the duplicates' merge: into the real Recycle Bin on GitHub's
/// Windows machines (and out of it again), elsewhere a move to a folder, which is what the Linux
/// Trash does; nobody's own Trash is touched.
fn goes_to_the_trash(root: &Path, path: &Path) {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = cfg!(windows) && std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true");
    let went: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let place = went.clone();
    let trash: Trash = Arc::new(move |p: &Path| {
        let to = if real {
            lj_platform::trash::move_to_trash(p)?.expect("its place in the bin")
        } else {
            let to = bin.join(p.file_name().unwrap());
            std::fs::rename(p, &to)?;
            to
        };
        *place.lock().unwrap() = Some(to);
        Ok(())
    });
    let report = delete_files(
        &[Target {
            id: "song".into(),
            path: path.to_path_buf(),
        }],
        &[root.join("music")],
        &mut Kept::default(),
        &trash,
    );
    assert_eq!((report.deleted.len(), report.failed), (1, 0), "{report:?}");
    assert!(!path.exists());
    let went = went.lock().unwrap().take().unwrap();
    if real {
        // "$R…" is the file, "$I…" beside it the bin's note of where it came from.
        let name = went.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix("$R") {
            let _ = std::fs::remove_file(went.with_file_name(format!("$I{rest}")));
        }
        let _ = std::fs::remove_file(&went);
    }
}

fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("lj-own-use-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::test_wait::gone_after_test(&root);
    std::fs::create_dir_all(root.join("music")).unwrap();
    // The bin wants the path in full and in its plain form, without the "\\?\" this adds.
    #[cfg(windows)]
    let root = PathBuf::from(
        std::fs::canonicalize(&root)
            .unwrap()
            .to_string_lossy()
            .trim_start_matches(r"\\?\"),
    );
    let song = root.join("music").join("song.mp3");
    (root, song)
}

#[test]
fn the_playing_songs_tags_are_saved_and_its_file_goes_while_it_plays_on() {
    let (root, song) = scratch("playing");
    std::fs::write(&song, mp3(120)).unwrap();
    let player = Player::start(PlayerCore::new(
        PlayerConfig::default(),
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    ));
    let track = Track {
        id: TrackId("song".into()),
        path: song.clone(),
        title: "Old title".into(),
        artists: Vec::new(),
        credit: None,
        album: None,
        album_artist: None,
        track_number: None,
        disc_number: None,
        year: None,
        original_year: None,
        genre: None,
        duration_ms: 120_000,
        file_size: 0,
        mtime_ms: 0,
        added_ms: 0,
    };
    player.send(Command::PlayTracks {
        tracks: vec![(&track).into()],
        index: 0,
    });
    // Plays, and goes on doing so, from where it was when asked.
    let plays_on = |what: &str| {
        let from = player.state().position_ms;
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let now = player.state();
            assert!(now.last_error.is_none(), "{what}: {:?}", now.last_error);
            if now.playing && now.position_ms > from + 200 {
                break;
            }
            assert!(Instant::now() < until, "{what}: stands at {from} ms");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    plays_on("at the start");
    assert_held(&song);
    // The first rewrites the file; the second fits where the first is.
    retitle(&root, &song, "A title longer than the one before it");
    plays_on("after a save that rewrote the file");
    retitle(&root, &song, "A shorter title");
    plays_on("after a save in place");
    assert_held(&song);
    goes_to_the_trash(&root, &song);
    plays_on("after its file went");
    player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn no_other_reading_of_a_song_by_the_program_holds_up_a_save_or_a_delete() {
    // The player's and the analysis' decoders (the next song's too), what reads tags, covers and
    // lyrics, what looks at a file's bytes, and what saves tags.
    type Open = fn(&Path) -> Box<dyn std::any::Any>;
    let ways: [(&str, Open); 4] = [
        ("decoder", |p| {
            Box::new(lj_audio::AppDecoders.open(p).expect("decodes"))
        }),
        ("tags", |p| Box::new(lj_tags::FileSource::open(p).unwrap())),
        ("bytes", |p| Box::new(std::fs::File::open(p).unwrap())),
        ("tag writer", |p| {
            Box::new(lj_tags::write::FileTargetFile::open(p).unwrap())
        }),
    ];
    for (name, open) in ways {
        let (root, song) = scratch(name);
        std::fs::write(&song, mp3(5)).unwrap();
        let held = open(&song);
        assert_held(&song);
        retitle(&root, &song, "A title longer than the one before it");
        assert_held(&song);
        goes_to_the_trash(&root, &song);
        drop(held);
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A device the test turns by hand: a period, then the player's turn.
#[derive(Clone, Default)]
struct ByHand(Arc<Mutex<Option<lj_core::RenderCallback>>>);

const RATE: u32 = 48_000;

impl lj_core::AudioOutput for ByHand {
    fn open(&mut self, preferred: lj_core::PcmFormat) -> lj_core::Result<lj_core::PcmFormat> {
        self.device_format(preferred)
    }
    fn device_format(&mut self, _: lj_core::PcmFormat) -> lj_core::Result<lj_core::PcmFormat> {
        Ok(lj_core::PcmFormat {
            sample_rate: RATE,
            channels: 1,
        })
    }
    fn start(&mut self, render: lj_core::RenderCallback) -> lj_core::Result<()> {
        *self.0.lock().unwrap() = Some(render);
        Ok(())
    }
    fn set_paused(&mut self, _: bool) {}
    fn stop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
    fn poll_event(&mut self) -> Option<lj_core::OutputEvent> {
        None
    }
}

/// Plays `songs` to the end of the queue, a second and a half in saving tags into the song
/// `edited` that make its file 300 kB longer. What was heard.
fn heard_through_a_save(root: &Path, songs: &[PathBuf], edited: &Path) -> Vec<f32> {
    let device = ByHand::default();
    let config = PlayerConfig {
        equalizer: false,
        ..PlayerConfig::default()
    };
    let mut core = PlayerCore::new(
        config,
        Arc::new(lj_audio::AppDecoders),
        Box::new(device.clone()),
    );
    let tracks = songs.iter().enumerate().map(|(i, path)| {
        let id = TrackId(format!("song {i}"));
        TrackDescriptor {
            audio_uri: Some(path.to_string_lossy().into_owned()),
            ..TrackDescriptor::new(id)
        }
    });
    core.handle(Command::PlayTracks {
        tracks: tracks.collect(),
        index: 0,
    });
    let mut heard = Vec::new();
    let mut saved = false;
    while heard.len() < 120 * RATE as usize {
        if !saved && heard.len() > RATE as usize * 3 / 2 {
            saved = true;
            let seen = tagform::read(edited).expect("the tags read");
            let mut form = TagForm::new(edited.to_path_buf(), "song".into(), &seen);
            form.set(Field::Title, "A longer title ".repeat(20_000));
            let moved = std::cell::RefCell::new(Vec::new());
            let ended = tagform::save_and_tell(
                &root.join("tag-recovery"),
                edited,
                "song",
                &form.edits(),
                &form.seen,
                &|p| moved.borrow_mut().push(p.to_path_buf()),
            );
            assert_eq!(ended, Saved::Done);
            core.handle(Command::Reread(moved.into_inner()));
        }
        let mut period = [0f32; 480];
        if let Some(render) = device.0.lock().unwrap().as_mut() {
            render(&mut period);
        }
        heard.extend(period);
        core.tick();
        if !core.publish_now().playing {
            break;
        }
    }
    heard
}

/// An `.m4a` whose index comes before its sound, as a song from a shop has it: ALAC, its packets
/// stored as they are, second `n` at the level `(first + n) / 100`.
fn m4a(first: usize, seconds: usize) -> Vec<u8> {
    const FRAME: usize = 4_800;
    fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }
    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }
    let packets = seconds * RATE as usize / FRAME;
    let packet = |n: usize| {
        let level = ((first + n * FRAME / RATE as usize) as f32 / 100.0 * 32_768.0) as i16;
        // One channel, not compressed: 23 bits of header, the samples, the end's mark.
        let mut bits: Vec<bool> = vec![false; 22];
        bits.push(true);
        for _ in 0..FRAME {
            bits.extend((0..16).rev().map(|b| level >> b & 1 == 1));
        }
        bits.extend([true; 3]);
        let byte = |b: &[bool]| (0..8).fold(0, |v, i| v << 1 | u8::from(b.get(i) == Some(&true)));
        bits.chunks(8).map(byte).collect::<Vec<u8>>()
    };
    let sound: Vec<Vec<u8>> = (0..packets).map(packet).collect();
    let size = sound[0].len() as u32;
    let total = (packets * FRAME) as u32;
    let config = [
        words(&[0, FRAME as u32]),
        vec![0, 16, 40, 10, 14, 1, 0, 255],
        words(&[0, 0, RATE]),
    ]
    .concat();
    let mut entry = vec![
        0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0,
    ];
    entry.extend(words(&[RATE << 16]));
    let entry = boxed(b"alac", &[&entry, &boxed(b"alac", &[&config])]);
    let identity = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
    let moov = |at: u32| {
        let table = boxed(
            b"stbl",
            &[
                &boxed(b"stsd", &[&words(&[0, 1]), &entry]),
                &boxed(b"stts", &[&words(&[0, 1, packets as u32, FRAME as u32])]),
                &boxed(b"stsc", &[&words(&[0, 1, 1, packets as u32, 1])]),
                &boxed(b"stsz", &[&words(&[0, size, packets as u32])]),
                &boxed(b"stco", &[&words(&[0, 1, at])]),
            ],
        );
        let source = boxed(
            b"dref",
            &[&words(&[0, 1]), &boxed(b"url ", &[&words(&[1])])],
        );
        let info = boxed(
            b"minf",
            &[
                &boxed(b"smhd", &[&words(&[0, 0])]),
                &boxed(b"dinf", &[&source]),
                &table,
            ],
        );
        let media = boxed(
            b"mdia",
            &[
                &boxed(b"mdhd", &[&words(&[0, 0, 0, RATE, total, 0x55C4_0000])]),
                &boxed(b"hdlr", &[&words(&[0, 0]), b"soun", &[0; 13]]),
                &info,
            ],
        );
        let mut head = words(&[7, 0, 0, 1, 0, total, 0, 0, 0, 0x0100_0000]);
        head.extend(words(&identity));
        head.extend(words(&[0, 0]));
        let track = boxed(b"trak", &[&boxed(b"tkhd", &[&head]), &media]);
        let mut head = words(&[0, 0, 0, RATE, total, 0x1_0000, 0x0100_0000, 0, 0]);
        head.extend(words(&identity));
        head.extend(words(&[0, 0, 0, 0, 0, 0, 2]));
        boxed(b"moov", &[&boxed(b"mvhd", &[&head]), &track])
    };
    let kind = boxed(b"ftyp", &[b"M4A \0\0\0\0M4A mp42isom"]);
    let at = (kind.len() + moov(0).len() + 8) as u32;
    let sound = sound.concat();
    [kind, moov(at), boxed(b"mdat", &[&sound])].concat()
}

/// The levels heard for a tenth of a second or longer, in hundredths.
fn steady_levels(heard: &[f32]) -> Vec<i32> {
    let mut levels: Vec<i32> = Vec::new();
    for part in heard.chunks(RATE as usize / 10) {
        let level = (part[0] * 100.0).round() as i32;
        let steady = part.iter().all(|s| (s - part[0]).abs() < 1e-4);
        if steady && level != 0 && levels.last() != Some(&level) {
            levels.push(level);
        }
    }
    levels
}

/// A save that makes the file longer moves the sound in it: the song that plays goes on where it
/// was, and the one made ready after it begins at its beginning.
#[test]
fn a_song_whose_file_grows_under_a_save_plays_on_from_where_it_was() {
    let (root, _) = scratch("grows");
    let songs = [root.join("music/one.m4a"), root.join("music/two.m4a")];
    for edited in &songs {
        std::fs::write(&songs[0], m4a(1, 6)).unwrap();
        std::fs::write(&songs[1], m4a(7, 6)).unwrap();
        let heard = heard_through_a_save(&root, &songs, edited);
        let every: Vec<i32> = (1..=12).collect();
        assert_eq!(steady_levels(&heard), every, "{edited:?}");
    }
    // An MP3's decoder reads on at its old place: earlier in the song by what the tags grew.
    let song = root.join("music/three.mp3");
    std::fs::write(&song, mp3(8)).unwrap();
    let heard = heard_through_a_save(&root, std::slice::from_ref(&song), &song);
    let seconds = heard.len() as f32 / RATE as f32;
    assert!((7.5..8.5).contains(&seconds), "{seconds}");
    let _ = std::fs::remove_dir_all(&root);
}
