// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;

const UNIX: [System; 2] = [System::Mac, System::Linux];
const ALL: [System; 3] = [System::Mac, System::Linux, System::Windows];

/// `text` as the log has it, whole and however it is cut in pieces.
#[track_caller]
fn written(homes: &[&str], system: System, text: impl AsRef<[u8]>) -> String {
    let text = text.as_ref();
    let home = Arc::new(Home::new(homes, system));
    let whole = home.mask(text).into_owned();
    let pieces = |cuts: &mut dyn Iterator<Item = &[u8]>| {
        let mut masking = Masking::new(Arc::clone(&home));
        let mut out = Vec::new();
        for piece in cuts {
            out.extend_from_slice(masking.next(piece));
        }
        out.extend_from_slice(masking.end());
        out
    };
    for size in 1..=text.len() {
        assert_eq!(
            String::from_utf8_lossy(&pieces(&mut text.chunks(size))),
            String::from_utf8_lossy(&whole),
            "{system:?}, pieces of {size}"
        );
        let (a, b) = text.split_at(size);
        assert_eq!(pieces(&mut [a, b].into_iter()), whole, "cut at {size}");
    }
    String::from_utf8_lossy(&whole).into_owned()
}

#[track_caller]
fn check(homes: &[&str], systems: &[System], cases: &[(&str, &str)]) {
    for system in systems {
        for (text, expected) in cases {
            assert_eq!(
                written(homes, *system, text),
                *expected,
                "{system:?}: {text}"
            );
        }
    }
}

#[track_caller]
fn unchanged(homes: &[&str], systems: &[System], texts: &[&str]) {
    for text in texts {
        check(homes, systems, &[(text, text)]);
    }
}

#[test]
fn the_home_is_a_tilde_and_the_rest_of_the_path_stays() {
    check(
        &["/Users/ann"],
        &UNIX,
        &[
            ("/Users/ann", "~"),
            ("/Users/ann\n", "~\n"),
            (
                "/Users/ann/Music/Song – ann.mp3\n",
                "~/Music/Song – ann.mp3\n",
            ),
            (
                "[log] data /Users/ann/a | cache /Users/ann/b\n",
                "[log] data ~/a | cache ~/b\n",
            ),
            ("PATH=/Users/ann/bin:/Users/ann:/bin", "PATH=~/bin:~:/bin"),
            ("cannot read /Users/ann.", "cannot read ~."),
            ("“/Users/ann”, (/Users/ann)", "“~”, (~)"),
            ("'/Users/ann': gone", "'~': gone"),
            ("//Users//ann//Music", "/~//Music"),
            ("-I/Users/ann/x \u{1b}[0m/Users/ann/x", "-I~/x \u{1b}[0m~/x"),
        ],
    );
    // A home stated with a slash at its end, or two in it.
    check(&["/Users//ann/"], &UNIX, &[("/Users/ann/x", "~/x")]);
    check(
        &["/root"],
        &UNIX,
        &[("/root/x /mnt/root/x", "~/x /mnt/root/x")],
    );
}

#[test]
fn another_folder_with_a_name_like_it_stays() {
    unchanged(
        &["/Users/ann"],
        &UNIX,
        &[
            "/Users/anna/Music\n",
            "/Users/ann-marie/x",
            "/Users/ann.old/x",
            "/Users/ann_2 /Users/ann2 /Users/ann@work",
            "/Users/anné /Users/ann\u{301}/x",
            "/Users/an /Users/ /Users",
            "/Users/bob/Users",
            // The name, and even the whole path, inside another one.
            "/Volumes/ann's disk/a.mp3 ann",
            "/Volumes/Copy/Users/ann/a.mp3",
            "/Volumes/Copy//Users/ann/a.mp3",
        ],
    );
    unchanged(
        &[r"C:\Users\ann"],
        &[System::Windows],
        &[
            r"C:\Users\anna\Music",
            r"C:\Users\ann.WORK\Music",
            r"D:\Users\ann\Music",
            r"D:\ann\Music",
            r"C:Users\ann",
        ],
    );
}

/// The bytes that are not text around it, in it and after it.
#[test]
fn bytes_that_are_not_text_are_kept_and_hide_nothing() {
    let home = Home::new(&["/home/ann"], System::Linux);
    assert_eq!(
        *home.mask(b"\xff\xfe /home/ann/\xffx\xc3"),
        *b"\xff\xfe ~/\xffx\xc3"
    );
    assert_eq!(*home.mask(b"/home/ann\xff/x"), *b"/home/ann\xff/x");
    // A home that is not text: as its bytes, as `Path::display`, as `{:?}` and as a track's id.
    let home = Home::new(&[b"/home/\xffnn"], System::Linux);
    for text in [
        &b"at /home/\xffnn/x"[..],
        "at /home/\u{fffd}nn/x".as_bytes(),
        br"at /home/\xFFnn/x",
        b"at /home/%FFnn/x",
    ] {
        assert_eq!(*home.mask(text), *b"at ~/x", "{text:?}");
    }
}

#[test]
fn windows_separators_mix_and_letter_case_does_not_count() {
    check(
        &[r"C:\Users\Ann Lee"],
        &[System::Windows],
        &[
            (r"C:\Users\Ann Lee\Music\a.mp3", r"~\Music\a.mp3"),
            (r"C:/Users/Ann Lee/Music/a.mp3", r"~/Music/a.mp3"),
            (r"C:\Users/Ann Lee\Music/a.mp3", r"~\Music/a.mp3"),
            (r"c:\users\ANN LEE\Music", r"~\Music"),
            (r"\\?\C:\Users\Ann Lee\Music", r"~\Music"),
            (r"\\.\c:\Users\Ann Lee\Music", r"~\Music"),
            (r"//?/C:/Users/Ann Lee/Music", r"~/Music"),
            // `{:?}` and JSON double each `\`.
            (r#""C:\\Users\\Ann Lee\\Music""#, r#""~\\Music""#),
            (r#""\\\\?\\C:\\Users\\Ann Lee""#, r#""~""#),
            (r#"a line\nC:\\Users\\Ann Lee\\x"#, r"a line\n~\\x"),
            (
                "file:///C:/Users/Ann%20Lee/Music%20x",
                "file:///~/Music%20x",
            ),
            ("file:///c%3A/users/ann%20lee", "file:///~"),
        ],
    );
    // As `std::fs::canonicalize` gives it.
    check(
        &[r"\\?\C:\Users\Ann"],
        &[System::Windows],
        &[(r"C:\Users\Ann\x \\?\C:\Users\Ann\x", r"~\x ~\x")],
    );
    check(
        &[r"C:\Users\ОЛЯ"],
        &[System::Windows],
        &[(r"c:\users\оля\x C:\Users\Оляна", r"~\x C:\Users\Оляна")],
    );
    for home in [r"\\server\people\ann", r"\\?\UNC\server\people\ann"] {
        check(
            &[home],
            &[System::Windows],
            &[
                (r"\\server\people\ann\x", r"~\x"),
                (r"\\SERVER/people\ann\x", r"~\x"),
                (r"\\?\UNC\server\people\ann\x", r"~\x"),
                (r#""\\\\server\\people\\ann\\x""#, r#""~\\x""#),
                (r"\\server\people\anna\x", r"\\server\people\anna\x"),
            ],
        );
    }
    // The short name `TEMP` has is one more spelling of the folder.
    check(
        &[r"C:\Users\Ann Lee", r"C:\Users\ANNLEE~1"],
        &[System::Windows],
        &[(
            r"C:\Users\ANNLEE~1\AppData\Local\Temp",
            r"~\AppData\Local\Temp",
        )],
    );
}

#[test]
fn letter_case_counts_on_linux_only() {
    check(&["/home/Ann"], &[System::Mac], &[("/HOME/ann/x", "~/x")]);
    unchanged(&["/home/Ann"], &[System::Linux], &["/home/ann/x"]);
}

#[test]
fn urls_spell_it_with_percents() {
    check(
        &["/Users/ann lee"],
        &UNIX,
        &[
            ("file:///Users/ann%20lee/My%20Music", "file://~/My%20Music"),
            ("file://localhost/Users/ann%20lee", "file://localhost~"),
            ("?path=%2FUsers%2Fann%20lee%2Fx", "?path=~%2Fx"),
            ("/Users/ann lee/100%/x", "~/100%/x"),
        ],
    );
    check(
        &["/Users/Оля"],
        &UNIX,
        &[("file:///Users/%D0%9E%D0%BB%D1%8F/x", "file://~/x")],
    );
    unchanged(
        &["/Users/ann"],
        &UNIX,
        &["file:///Users/ann%20lee/x", "/Users/ann%20lee/x"],
    );
    // A name with a percent sign, as it is, in a URL and in a track's id.
    check(
        &["/Users/a%20b"],
        &UNIX,
        &[("/Users/a%20b/x /Users/a%2520b/x", "~/x ~/x")],
    );
}

/// An accented letter as one character and as a letter with its accent: the system layer gives
/// both spellings, whichever the folder has (see `os::spellings`).
#[test]
fn both_forms_of_accented_letters_are_found() {
    let (one, two) = ("/Users/Jos\u{e9}", "/Users/Jose\u{301}");
    check(
        &[one, two],
        &UNIX,
        &[
            ("/Users/Jos\u{e9}/x", "~/x"),
            ("/Users/Jose\u{301}/x", "~/x"),
            // As `{:?}` prints the second.
            (r#""/Users/Jose\u{301}/x""#, r#""~/x""#),
            ("file:///Users/Jose%CC%81/x", "file://~/x"),
            ("/Users/Jose/x", "/Users/Jose/x"),
        ],
    );
    unchanged(&["/Users/Jose"], &UNIX, &[two, r"/Users/Jose\u{301}/x"]);
}

#[test]
fn the_other_names_macos_has_for_a_folder_are_found() {
    check(
        &["/Users/ann"],
        &[System::Mac],
        &[
            ("/private/Users/ann/x", "~/x"),
            ("/System/Volumes/Data/Users/ann/x", "~/x"),
        ],
    );
    for home in ["/var/people/ann", "/private/var/people/ann"] {
        check(
            &[home],
            &[System::Mac],
            &[("/var/people/ann/x /private/var/people/ann/x", "~/x ~/x")],
        );
    }
}

#[test]
fn a_home_that_is_a_link_is_found_by_both_paths() {
    check(
        &["/home/ann", "/data/people/ann.lee"],
        &UNIX,
        &[("/home/ann/x /data/people/ann.lee/x", "~/x ~/x")],
    );
}

#[test]
fn a_home_that_is_no_persons_is_never_looked_for() {
    let text = "/ /a /ab/x C:\\ C:\\ab\\x . .. a/b //x \\\\ %2F";
    for system in ALL {
        for home in [
            "", "/", "//", "/ab", "/a/b", ".", "home/ann", "C:", "C:\\", "C:\\ab", "\\\\", "\\",
            "\\\\?\\",
        ] {
            assert_eq!(written(&[home], system, text), text, "{system:?} {home:?}");
            assert!(Home::new(&[home], system).spellings.is_empty(), "{home:?}");
        }
    }
}

/// Text without the home goes through as it is: the same bytes, not a copy, and nothing kept.
#[test]
fn a_line_without_the_home_is_not_copied() {
    let line = "[player] /Volumes/Disk/Song.flac: C:\\Music\\Song.flac 100 % \u{e9}\n".as_bytes();
    for (home, system) in [
        ("/Users/ann", System::Mac),
        ("/home/ann", System::Linux),
        ("C:\\Users\\ann", System::Windows),
    ] {
        let home = Arc::new(Home::new(&[home], system));
        assert!(matches!(home.mask(line), Cow::Borrowed(_)));
        let mut masking = Masking::new(home);
        for _ in 0..3 {
            assert_eq!(masking.next(line).as_ptr(), line.as_ptr(), "{system:?}");
        }
        assert_eq!((masking.out.capacity(), masking.held.capacity()), (0, 0));
    }
}

/// Whatever comes, nothing panics, little is held back, and the pieces give what the whole gives.
#[test]
fn any_text_in_any_pieces_is_safe() {
    let bits: [&[u8]; 24] = [
        b"/",
        b"\\",
        b"//",
        b"%",
        b"%2",
        b"%2F",
        b"%5C",
        b"\\u{",
        b"\\u{301}",
        b"\\x",
        b"\\xff",
        b"Users",
        b"users",
        b"ann",
        b"C:",
        b"?",
        b".",
        b" ",
        b"\n",
        b"\xff",
        b"\xc3",
        b"\xa9",
        b"/Users/ann",
        b"C:\\Users\\ann",
    ];
    let mut seed = 7_u64;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % below
    };
    for round in 0..6_000 {
        let system = ALL[round % 3];
        let home = Arc::new(Home::new(&["/Users/ann", "C:\\Users\\ann"], system));
        let mut text = Vec::new();
        for _ in 0..random(16) {
            text.extend_from_slice(bits[random(bits.len())]);
        }
        let mut masking = Masking::new(Arc::clone(&home));
        let (mut out, mut rest) = (Vec::new(), text.as_slice());
        while !rest.is_empty() {
            let (piece, later) = rest.split_at(1 + random(rest.len()));
            out.extend_from_slice(masking.next(piece));
            assert!(masking.held.len() < 256);
            rest = later;
        }
        out.extend_from_slice(masking.end());
        assert_eq!(
            out,
            *home.mask(&text),
            "{system:?} {:?}",
            text.escape_ascii()
        );
    }
}

#[test]
fn this_users_home_is_found_as_this_system_prints_it() {
    let Some(home) = std::env::home_dir().filter(|h| h.components().count() > 2) else {
        return;
    };
    let path = home.join("Music").join("a.mp3");
    let rest = format!("~{0}Music{0}a.mp3", std::path::MAIN_SEPARATOR);
    let masked = |text: String| {
        String::from_utf8(Home::of_this_user().mask(text.as_bytes()).into_owned()).unwrap()
    };
    assert_eq!(masked(path.display().to_string()), rest);
    assert_eq!(masked(format!("{path:?}")), format!("{rest:?}"));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_gives_both_forms_of_accented_letters() {
    for name in ["Jos\u{e9}", "Jose\u{301}"] {
        let mut out = Vec::new();
        let home = std::path::Path::new("/Users").join(name);
        crate::log::os::spellings(&home, &mut out);
        for form in ["/Users/Jos\u{e9}", "/Users/Jose\u{301}"] {
            assert!(out.contains(&form.as_bytes().to_vec()), "{name:?} {form:?}");
        }
    }
}
