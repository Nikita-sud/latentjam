// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::collections::VecDeque;

/// A transport that answers from a script: each `claim` and `connect` takes the next answer.
#[derive(Default)]
struct Script {
    claims: VecDeque<io::Result<Option<&'static str>>>,
    connects: VecDeque<io::Result<&'static str>>,
    log: Vec<&'static str>,
}

impl Transport for Script {
    type Server = &'static str;
    type Client = &'static str;
    fn claim(&mut self) -> io::Result<Option<&'static str>> {
        self.log.push("claim");
        self.claims.pop_front().expect("no more claims scripted")
    }
    fn connect(&mut self) -> io::Result<&'static str> {
        self.log.push("connect");
        self.connects
            .pop_front()
            .expect("no more connects scripted")
    }
}

fn refused() -> io::Error {
    io::ErrorKind::ConnectionRefused.into()
}

fn name(d: Decision<&str, &str>) -> String {
    match d {
        Decision::First(s) => format!("first {s}"),
        Decision::Second(c) => format!("second {c}"),
        Decision::Alone => "alone".into(),
    }
}

#[test]
fn the_start_that_takes_the_place_is_first() {
    let mut t = Script {
        claims: [Ok(Some("server"))].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, true, 5, |_| {})), "first server");
    assert_eq!(t.log, ["claim"]);
}

#[test]
fn a_start_that_finds_the_place_taken_reaches_the_first() {
    let mut t = Script {
        claims: [Ok(None)].into(),
        connects: [Ok("client")].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, true, 5, |_| {})), "second client");
    assert_eq!(t.log, ["claim", "connect"]);
}

/// The first copy took the place but listens a moment later; or it ended in between and the
/// place is free again.
#[test]
fn a_first_that_is_not_listening_yet_is_waited_for() {
    let mut t = Script {
        claims: [Ok(None), Ok(None), Ok(None)].into(),
        connects: [Err(refused()), Err(refused()), Ok("client")].into(),
        ..Default::default()
    };
    let mut pauses = Vec::new();
    assert_eq!(
        name(decide(&mut t, true, 5, |r| pauses.push(r))),
        "second client"
    );
    assert_eq!(pauses, [0, 1]);

    let mut t = Script {
        claims: [Ok(None), Ok(Some("server"))].into(),
        connects: [Err(refused())].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, true, 5, |_| {})), "first server");
}

#[test]
fn a_first_that_never_answers_leaves_this_start_alone() {
    let mut t = Script {
        claims: (0..3).map(|_| Ok(None)).collect(),
        connects: (0..3).map(|_| Err(refused())).collect(),
        ..Default::default()
    };
    let mut pauses = 0;
    assert_eq!(name(decide(&mut t, true, 3, |_| pauses += 1)), "alone");
    assert_eq!(pauses, 2, "no pause after the last try");
}

/// The place cannot be made (no folder, a socket path too long, a system error): the program
/// starts as it did before, without listening.
#[test]
fn an_error_leaves_this_start_alone() {
    let mut t = Script {
        claims: [Err(io::ErrorKind::PermissionDenied.into())].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, true, 5, |_| {})), "alone");
    assert_eq!(t.log, ["claim"]);
}

#[test]
fn a_start_that_never_hands_over_listens_or_runs_alone() {
    let mut t = Script {
        claims: [Ok(Some("server"))].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, false, 5, |_| {})), "first server");
    let mut t = Script {
        claims: [Ok(None)].into(),
        ..Default::default()
    };
    assert_eq!(name(decide(&mut t, false, 5, |_| {})), "alone");
    assert_eq!(t.log, ["claim"], "it does not connect");
}

/// The copy that got the data folder takes the place once the other lets go of it, and never
/// hands anything over.
#[test]
fn the_place_is_taken_late_when_it_becomes_free() {
    let mut t = Script {
        claims: [Ok(None), Ok(None), Ok(Some("server"))].into(),
        ..Default::default()
    };
    let mut pauses = Vec::new();
    let got = claim_late(&mut t, 5, |r| pauses.push(r));
    assert_eq!((got, pauses), (Some("server"), vec![0, 1]));
    assert_eq!(t.log, ["claim"; 3]);

    let mut t = Script {
        claims: (0..3).map(|_| Ok(None)).collect(),
        ..Default::default()
    };
    let mut pauses = 0;
    assert_eq!(claim_late(&mut t, 3, |_| pauses += 1), None);
    assert_eq!(pauses, 2, "no pause after the last try");

    let mut t = Script {
        claims: [Err(io::ErrorKind::PermissionDenied.into())].into(),
        ..Default::default()
    };
    assert_eq!(claim_late(&mut t, 3, |_| {}), None);
    assert_eq!(t.log, ["claim"], "an error is not tried again");
}

/// Asked for by the person: a copy of its own listens to nobody.
#[test]
fn a_copy_on_its_own_does_not_listen_late() {
    let nowhere = Path::new("");
    assert!(listen_late(nowhere, nowhere, Part::None).is_none());
}

#[test]
fn the_part_comes_from_the_environment() {
    let os = |s: &'static str| Some(OsStr::new(s));
    assert_eq!(part(None, None), Part::Full);
    assert_eq!(part(os(""), None), Part::Full);
    assert_eq!(part(os("0"), None), Part::Full);
    assert_eq!(part(os("1"), None), Part::None);
    assert_eq!(part(os("yes"), os(MACOS_BUNDLE_ID)), Part::None);
    // Started by Launch Services as the bundle (Finder, the Dock, `open`, `open -n`).
    assert_eq!(part(None, os(MACOS_BUNDLE_ID)), Part::ListenOnly);
    // Started from a terminal, which passes on its own bundle's id.
    assert_eq!(part(None, os("com.apple.Terminal")), Part::Full);
}

#[test]
fn the_key_is_fnv1a_64() {
    // The published FNV-1a 64 test values.
    assert_eq!(key_of(b""), "cbf29ce484222325");
    assert_eq!(key_of(b"a"), "af63dc4c8601ec8c");
    assert_eq!(key_of(b"foobar"), "85944171f73967e8");
}

#[test]
fn one_data_folder_has_one_key_however_it_is_written() {
    let base = std::env::temp_dir().join(format!("lj-instance-key-{}", std::process::id()));
    let data = base.join("data");
    let k = identity(&data).unwrap();
    assert!(data.is_dir(), "made when missing");
    assert_eq!(
        identity(&base.join("other").join("..").join("data")).unwrap(),
        k
    );
    assert_ne!(identity(&base.join("data2")).unwrap(), k);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn only_existing_absolute_paths_are_opened() {
    let dir = std::env::temp_dir().join(format!("lj-instance-paths-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let song = dir.join("song.flac");
    std::fs::write(&song, b"x").unwrap();
    let sent = native_paths(&[song.clone(), dir.clone(), dir.join("missing.flac")]);
    assert_eq!(sent.len(), 3, "the sender does not filter");
    let mut garbage = sent.clone();
    garbage.push(Vec::new());
    garbage.push(native_bytes(Path::new("relative.flac")));
    garbage.push(vec![1]); // odd length on Windows; a relative name on Unix
    assert_eq!(usable_paths(garbage), [song, dir.clone()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_relative_path_is_sent_from_the_working_folder() {
    let sent = native_paths(&[PathBuf::from("x.flac")]);
    let back = path_from_native(sent[0].clone()).unwrap();
    assert_eq!(back, std::env::current_dir().unwrap().join("x.flac"));
}

#[test]
fn what_is_handed_over_always_fits_in_one_message() {
    let many: Vec<PathBuf> = (0..wire::MAX_PATHS + 10)
        .map(|i| std::env::temp_dir().join(format!("{i}.flac")))
        .collect();
    let sent = native_paths(&many);
    assert_eq!(sent.len(), wire::MAX_PATHS);
    assert!(wire::encode(&sent).is_some());
    let long = std::env::temp_dir().join("x".repeat(wire::MAX_PATH_BYTES + 1));
    let short = std::env::temp_dir().join("a.flac");
    assert_eq!(native_paths(&[long, short.clone()]), [native_bytes(&short)]);
}

#[cfg(unix)]
#[test]
fn a_unix_path_that_is_not_utf8_survives() {
    use std::os::unix::ffi::OsStrExt;
    let p = PathBuf::from(OsStr::from_bytes(b"/m/caf\xe9.flac"));
    assert_eq!(path_from_native(native_bytes(&p)).unwrap(), p);
    assert_eq!(path_from_native(b"/a\0b".to_vec()), None);
}

#[cfg(windows)]
#[test]
fn a_windows_path_that_is_not_utf16_text_survives() {
    use std::os::windows::ffi::OsStringExt;
    let p = PathBuf::from(std::ffi::OsString::from_wide(&[
        0x43, 0x3a, 0x5c, 0xd800, 0x2e, 0x66,
    ]));
    assert_eq!(path_from_native(native_bytes(&p)).unwrap(), p);
    assert_eq!(path_from_native(vec![0x41, 0, 0, 0]), None);
}
