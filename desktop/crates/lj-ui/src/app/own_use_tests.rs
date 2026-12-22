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
use lj_player::{Command, Player, PlayerConfig, PlayerCore};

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
