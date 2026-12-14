// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: the writer against files made by an outside encoder, and its output read by
// outside tools (run as programs only). For each format, ffmpeg makes a short file with tags (and
// a cover where the format has one) under a fresh directory in the temp dir; the durable writer
// saves a full edit over the real file (std files, journal, verification, replace); then
//   - lj-tags reads every edited field back;
//   - ffprobe, and the format's own tool (metaflac, vorbiscomment + opusinfo, AtomicParsley,
//     eyeD3 + id3v2 + mid3v2), read the same fields;
//   - ffmpeg's md5 of the decoded PCM, and its decode warnings, are the same before and after;
//   - the audio bytes themselves (by the separate extractor in write_f_support) are the same.
// A second, title-only save follows, and the same checks run on it. Without ffmpeg on PATH the
// test reports SKIP. Nothing is played: ffmpeg only writes files and md5 sums.

#[path = "write_f_support/mod.rs"]
mod safety;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use lj_tags::tag_codec;
use lj_tags::tag_io::ByteArraySource;
use lj_tags::tag_model::{CoverEdit, TagEdits, TagSnapshot};
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory, WriteResult,
};

const TITLE: &str = "Проверка テスト";
const ALBUM: &str = "Альбом «три»";
const LYRICS: &str = "Первая строка\nSecond line\n三行目";

fn tool(name: &str) -> bool {
    Command::new(name).arg("-version").output().is_ok()
        || Command::new(name).arg("--version").output().is_ok()
}

fn run(program: &str, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("{program}: {e}"));
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(program: &str, args: &[&str]) -> String {
    let (success, stdout, stderr) = run(program, args);
    assert!(success, "{program} {args:?} failed:\n{stdout}\n{stderr}");
    stdout
}

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// ffmpeg's md5 of the decoded audio and whatever the decoder complained about.
fn pcm(path: &Path) -> (String, String) {
    let (success, stdout, stderr) = run(
        "ffmpeg",
        &[
            "-nostdin",
            "-v",
            "error",
            "-i",
            p(path),
            "-map",
            "0:a",
            "-f",
            "md5",
            "-",
        ],
    );
    assert!(success, "decode of {} failed: {stderr}", path.display());
    (stdout.trim().to_string(), stderr)
}

/// The tags ffprobe sees on the format and on the audio stream, keys upper-cased.
fn ffprobe_tags(path: &Path) -> Vec<(String, String)> {
    let out = ok(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "format_tags:stream_tags",
            "-of",
            "flat=s=_",
            p(path),
        ],
    );
    out.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            let key = key.rsplit("_tags_").next()?.to_uppercase();
            let value = value
                .trim_matches('"')
                .replace("\\n", "\n")
                .replace("\\\"", "\"");
            Some((key, value))
        })
        .collect()
}

fn tag<'a>(tags: &'a [(String, String)], key: &str) -> Option<&'a str> {
    tags.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn make_cover(dir: &Path) -> Vec<u8> {
    let path = dir.join("cover.jpg");
    ok(
        "ffmpeg",
        &[
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=96x96:rate=1",
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            p(&path),
        ],
    );
    fs::read(&path).unwrap()
}

/// A two-second tone in `name`, with ffmpeg's own tags, and the old cover attached where it can.
fn make_input(dir: &Path, name: &str, old_cover: &Path) -> PathBuf {
    let path = dir.join(name);
    let ext = name.rsplit('.').next().unwrap();
    let mut args: Vec<&str> = vec![
        "-nostdin",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=330:duration=2:sample_rate=44100",
    ];
    let cover = matches!(ext, "mp3" | "flac" | "m4a");
    if cover {
        args.extend([
            "-i",
            p(old_cover),
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]);
    }
    match ext {
        "mp3" if name.starts_with("v24") => {
            args.extend(["-c:a", "libmp3lame", "-b:a", "128k", "-id3v2_version", "4"])
        }
        "mp3" => args.extend([
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
            "-id3v2_version",
            "3",
            "-write_id3v1",
            "1",
        ]),
        // moov before mdat: growing the tags moves the audio, so every chunk offset must follow.
        "m4a" if name.starts_with("fast") => {
            args.extend(["-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart"])
        }
        "flac" => args.extend(["-c:a", "flac"]),
        "opus" => args.extend(["-c:a", "libopus", "-b:a", "64k"]),
        "ogg" => args.extend(["-c:a", "libvorbis", "-q:a", "2"]),
        "m4a" => args.extend(["-c:a", "aac", "-b:a", "96k"]),
        _ => unreachable!(),
    }
    args.extend([
        "-metadata",
        "title=Old title",
        "-metadata",
        "artist=Old artist",
        "-metadata",
        "album=Old album",
        "-metadata",
        "date=1999",
        "-metadata",
        "comment=kept comment",
        "-y",
        p(&path),
    ]);
    ok("ffmpeg", &args);
    path
}

fn full_edit(cover: &[u8]) -> TagEdits {
    TagEdits {
        title: Some(TITLE.to_string()),
        artist: Some("Первый; Second".to_string()),
        album: Some(ALBUM.to_string()),
        genre: Some("Rock".to_string()),
        year: Some("2001-05-03".to_string()),
        album_artist: Some("Various Artists".to_string()),
        track_number: Some("7".to_string()),
        track_total: Some("12".to_string()),
        disc_number: Some("1".to_string()),
        disc_total: Some("2".to_string()),
        lyrics: Some(LYRICS.to_string()),
        cover: CoverEdit::Replace {
            bytes: cover.to_vec(),
            mime: "image/jpeg".to_string(),
        },
        ..TagEdits::default()
    }
}

fn read(path: &Path) -> TagSnapshot {
    let bytes = fs::read(path).unwrap();
    tag_codec::read(&ByteArraySource::new(&bytes))
        .unwrap()
        .expect("lj-tags cannot read the file")
}

fn save(dir: &Path, path: &Path, edits: &TagEdits) -> WriteResult {
    let store = FileRecoveryDirectory::new(dir.join("store"));
    let mut n = 0;
    let writer = DurableWriter::new(
        &store,
        move || {
            n += 1;
            format!("w{n}")
        },
        None,
    );
    let target = FileTargetFile::open(path).unwrap();
    let result = writer.write(p(path), &target, edits, None, Some(p(path)));
    drop(target);
    assert!(
        store.names().unwrap().is_empty(),
        "store not empty after {result:?}"
    );
    result
}

fn check_lj(path: &Path, cover: &[u8]) {
    let s = read(path);
    assert_eq!(s.title.as_deref(), Some(TITLE));
    assert_eq!(s.artist.as_deref(), Some("Первый; Second"));
    assert_eq!(s.album.as_deref(), Some(ALBUM));
    assert_eq!(s.genre.as_deref(), Some("Rock"));
    // TYER holds exactly four characters, so ID3v2.3 keeps the year only (Kotlin's normaliseYear).
    let year = if s.version == "ID3v2.3" {
        "2001"
    } else {
        "2001-05-03"
    };
    assert_eq!(s.year.as_deref(), Some(year));
    assert_eq!(s.album_artist.as_deref(), Some("Various Artists"));
    assert_eq!(
        (s.track_number, s.track_total, s.disc_number, s.disc_total),
        (Some(7), Some(12), Some(1), Some(2))
    );
    assert_eq!(s.lyrics.as_deref(), Some(LYRICS));
    let bytes = fs::read(path).unwrap();
    let picture = tag_codec::read_cover(&ByteArraySource::new(&bytes), i32::MAX)
        .unwrap()
        .expect("no cover");
    assert_eq!(picture.bytes, cover, "cover bytes differ");
}

/// The cover the outside tools extract, by ffmpeg (mp3, flac, m4a) and the format's own tool.
fn check_cover_outside(dir: &Path, path: &Path, ext: &str, cover: &[u8]) -> Vec<String> {
    let mut seen = Vec::new();
    if ext != "opus" && ext != "ogg" {
        let out = dir.join(format!("x-{ext}.jpg"));
        ok(
            "ffmpeg",
            &[
                "-nostdin",
                "-v",
                "error",
                "-i",
                p(path),
                "-map",
                "0:v",
                "-c",
                "copy",
                "-f",
                "mjpeg",
                "-y",
                p(&out),
            ],
        );
        assert_eq!(fs::read(&out).unwrap(), cover, "ffmpeg's cover differs");
        seen.push("ffmpeg".to_string());
    }
    match ext {
        "flac" => {
            let out = dir.join("x-metaflac.jpg");
            ok(
                "metaflac",
                &[&format!("--export-picture-to={}", p(&out)), p(path)],
            );
            assert_eq!(fs::read(&out).unwrap(), cover, "metaflac's cover differs");
            seen.push("metaflac".to_string());
        }
        "m4a" => {
            let base = dir.join("x-ap");
            let listing = ok(
                "AtomicParsley",
                &[p(path), "-E", "--extractPixToPath", p(&base)],
            );
            let file = listing
                .lines()
                .find_map(|l| l.split("extracted to: ").nth(1))
                .map(str::trim);
            let file = file
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(format!("{}_artwork_1.jpg", p(&base))));
            assert_eq!(
                fs::read(&file).unwrap(),
                cover,
                "AtomicParsley's cover differs"
            );
            seen.push("AtomicParsley".to_string());
        }
        _ => {}
    }
    seen
}

/// Field checks by the outside tools. Returns what each tool said, for the report.
fn check_outside(path: &Path, ext: &str) -> Vec<String> {
    let mut said = Vec::new();
    let probe = ffprobe_tags(path);
    let ff_year = tag(&probe, "DATE")
        .or(tag(&probe, "YEAR"))
        .or(tag(&probe, "TDRC"));
    assert_eq!(
        tag(&probe, "TITLE"),
        Some(TITLE),
        "ffprobe title: {probe:?}"
    );
    assert_eq!(
        tag(&probe, "ALBUM"),
        Some(ALBUM),
        "ffprobe album: {probe:?}"
    );
    assert_eq!(
        tag(&probe, "GENRE"),
        Some("Rock"),
        "ffprobe genre: {probe:?}"
    );
    assert!(
        ff_year.is_some_and(|y| y.starts_with("2001")),
        "ffprobe year: {probe:?}"
    );
    assert!(
        tag(&probe, "ARTIST").is_some_and(|a| a.contains("Первый") && a.contains("Second")),
        "ffprobe artist: {probe:?}"
    );
    assert!(
        tag(&probe, "TRACK")
            .or(tag(&probe, "TRACKNUMBER"))
            .is_some_and(|t| t.starts_with('7')),
        "ffprobe track: {probe:?}"
    );
    said.push(format!("ffprobe {probe:?}"));
    match ext {
        "flac" => {
            let t = ok("metaflac", &["--export-tags-to=-", p(path)]);
            for line in [
                "TITLE=Проверка テスト",
                "ARTIST=Первый; Second",
                "GENRE=Rock",
                "DATE=2001-05-03",
                "ALBUMARTIST=Various Artists",
                "TRACKNUMBER=7",
                "TRACKTOTAL=12",
                "DISCNUMBER=1",
                "DISCTOTAL=2",
            ] {
                assert!(t.lines().any(|l| l == line), "metaflac lacks {line}:\n{t}");
            }
            assert!(
                t.contains("LYRICS=Первая строка\nSecond line\n三行目"),
                "metaflac lyrics:\n{t}"
            );
            ok("flac", &["-t", "-s", p(path)]);
            said.push(format!("metaflac {t:?}; flac -t ok"));
        }
        "opus" | "ogg" => {
            // vorbis-tools' vorbiscomment reads Vorbis only; opusinfo lists an Opus stream's comments.
            let t = if ext == "ogg" {
                ok("vorbiscomment", &["-l", "-e", p(path)]).replace("\\n", "\n")
            } else {
                let (success, out, err) = run("opusinfo", &[p(path)]);
                assert!(success, "opusinfo failed: {out}{err}");
                assert!(
                    !out.contains("WARNING") && !out.contains("ERROR") && !err.contains("WARNING"),
                    "opusinfo:\n{out}{err}"
                );
                said.push("opusinfo clean".to_string());
                let start = out
                    .find("User comments section follows...")
                    .expect("no comment section")
                    + 33;
                let end = out.find("Opus stream 1:").unwrap_or(out.len());
                out[start..end]
                    .lines()
                    .map(|l| l.strip_prefix('\t').unwrap_or(l))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            for line in [
                "TITLE=Проверка テスト",
                "ARTIST=Первый; Second",
                "GENRE=Rock",
                "DATE=2001-05-03",
                "TRACKNUMBER=7",
                "TRACKTOTAL=12",
                "DISCNUMBER=1",
                "DISCTOTAL=2",
            ] {
                assert!(
                    t.lines().any(|l| l == line),
                    "{ext} comments lack {line}:\n{t}"
                );
            }
            assert!(
                t.contains("LYRICS=Первая строка\nSecond line\n三行目"),
                "{ext} lyrics:\n{t}"
            );
            if ext == "ogg" {
                let (success, out, err) = run("ogginfo", &[p(path)]);
                if success || !err.contains("not found") {
                    assert!(
                        !out.contains("WARNING") && !out.contains("ERROR"),
                        "ogginfo:\n{out}{err}"
                    );
                    said.push("ogginfo clean".to_string());
                }
            }
            said.push(format!("comments {t:?}"));
        }
        "m4a" => {
            let t = ok("AtomicParsley", &[p(path), "-t"]);
            for needle in [
                "\"©nam\" contains: Проверка テスト",
                "\"©alb\" contains: Альбом «три»",
                "\"©gen\" contains: Rock",
                "\"aART\" contains: Various Artists",
                "\"trkn\" contains: 7 of 12",
                "\"disk\" contains: 1 of 2",
                "\"covr\" contains: 1 piece",
            ] {
                assert!(t.contains(needle), "AtomicParsley lacks {needle}:\n{t}");
            }
            assert!(
                t.contains("\"©day\" contains: 2001"),
                "AtomicParsley year:\n{t}"
            );
            said.push(format!("AtomicParsley {t:?}"));
        }
        "mp3" => {
            let t = ok("mid3v2", &["-l", p(path)]);
            for line in [
                "TIT2=Проверка テスト",
                "TALB=Альбом «три»",
                "TCON=Rock",
                "TPE2=Various Artists",
                "TRCK=7/12",
                "TPOS=1/2",
            ] {
                assert!(t.lines().any(|l| l == line), "mid3v2 lacks {line}:\n{t}");
            }
            assert!(
                t.lines().any(|l| l.starts_with("TPE1=Первый")),
                "mid3v2 artist:\n{t}"
            );
            assert!(t.contains("APIC="), "mid3v2 cover:\n{t}");
            assert!(t.contains("USLT="), "mid3v2 lyrics:\n{t}");
            let (_, eye, eye_err) = run("eyeD3", &["--no-color", p(path)]);
            assert!(
                eye.contains("title: Проверка テスト"),
                "eyeD3:\n{eye}{eye_err}"
            );
            assert!(eye.contains("track: 7/12"), "eyeD3:\n{eye}{eye_err}");
            assert!(
                !eye_err.to_lowercase().contains("error"),
                "eyeD3 complained:\n{eye_err}"
            );
            // id3v2 is built on id3lib, which reads ID3v2.3 and older only.
            let v24 = fs::read(path).unwrap().get(3) == Some(&4);
            let id3 = if v24 {
                String::from("(id3lib cannot read v2.4)")
            } else {
                ok("id3v2", &["-l", p(path)])
            };
            assert!(
                v24 || (id3.contains("TCON") && id3.contains("TRCK") && id3.contains("APIC")),
                "id3v2:\n{id3}"
            );
            assert!(
                !id3.contains("id3v1 tag info"),
                "an ID3v1 trailer survived:\n{id3}"
            );
            assert!(!mp3_has_v1(path), "an ID3v1 trailer survived");
            said.push(format!("mid3v2 {t:?}; eyeD3 {eye:?}; id3v2 {id3:?}"));
        }
        _ => unreachable!(),
    }
    said
}

fn mp3_has_v1(path: &Path) -> bool {
    let bytes = fs::read(path).unwrap();
    bytes.len() >= 128 && bytes[bytes.len() - 128..].starts_with(b"TAG")
}

/// The first chunk offset of the audio track, by ffprobe's packet positions: where the decoder
/// actually reads the first packet.
fn first_packet_pos(path: &Path) -> String {
    ok(
        "ffprobe",
        &[
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "packet=pos",
            "-read_intervals",
            "%+#1",
            "-of",
            "csv=p=0",
            p(path),
        ],
    )
    .trim()
    .to_string()
}

#[test]
fn files_from_an_outside_encoder_round_trip_through_outside_tools() {
    for t in [
        "ffmpeg",
        "ffprobe",
        "metaflac",
        "flac",
        "vorbiscomment",
        "opusinfo",
        "AtomicParsley",
        "eyeD3",
        "id3v2",
        "mid3v2",
    ] {
        if !tool(t) {
            println!("SKIP: {t} is not on PATH");
            return;
        }
    }
    let dir = std::env::temp_dir().join(format!("lj-tags-roundtrip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let old_cover = dir.join("old.jpg");
    let cover = make_cover(&dir);
    fs::rename(dir.join("cover.jpg"), &old_cover).unwrap();
    let cover_new = {
        let path = dir.join("new.jpg");
        ok(
            "ffmpeg",
            &[
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=200x200:rate=1",
                "-frames:v",
                "1",
                "-c:v",
                "mjpeg",
                p(&path),
            ],
        );
        fs::read(&path).unwrap()
    };
    assert_ne!(cover, cover_new);
    for name in [
        "in.flac", "in.opus", "in.ogg", "in.m4a", "fast.m4a", "in.mp3", "v24.mp3",
    ] {
        let ext = name.rsplit('.').next().unwrap();
        let path = make_input(&dir, name, &old_cover);
        let original = fs::read(&path).unwrap();
        let (md5_before, warn_before) = pcm(&path);
        let audio_before = safety::audio_bytes(&original).expect("extractor cannot walk the input");

        let pos_before = first_packet_pos(&path);
        let result = save(&dir, &path, &full_edit(&cover_new));
        let pos_after = first_packet_pos(&path);
        assert!(
            matches!(result, WriteResult::Saved { .. }),
            "{name}: {result:?}"
        );
        let edited = fs::read(&path).unwrap();
        check_lj(&path, &cover_new);
        let said = check_outside(&path, ext);
        let covers = if ext == "opus" || ext == "ogg" {
            Vec::new()
        } else {
            check_cover_outside(&dir, &path, ext, &cover_new)
        };
        let (md5_after, warn_after) = pcm(&path);
        assert_eq!(md5_before, md5_after, "{name}: decoded PCM changed");
        assert_eq!(warn_before, warn_after, "{name}: decoder warnings changed");
        let audio_after = safety::audio_bytes(&edited).expect("extractor cannot walk the output");
        assert!(audio_before == audio_after, "{name}: audio bytes changed");
        // The comment ffmpeg wrote and the edit did not name survives where the codec keeps it.
        let kept = ffprobe_tags(&path).iter().any(|(_, v)| v == "kept comment");

        // A second save over the edited file: title only.
        let second = TagEdits {
            title: Some("Second".to_string()),
            ..TagEdits::default()
        };
        let result2 = save(&dir, &path, &second);
        assert!(
            matches!(result2, WriteResult::Saved { .. }),
            "{name} second: {result2:?}"
        );
        assert_eq!(read(&path).title.as_deref(), Some("Second"));
        assert_eq!(
            tag(&ffprobe_tags(&path), "TITLE"),
            Some("Second"),
            "{name}: ffprobe after second save"
        );
        assert_eq!(
            pcm(&path).0,
            md5_before,
            "{name}: PCM changed by the second save"
        );
        assert!(
            safety::audio_bytes(&fs::read(&path).unwrap()).unwrap() == audio_before,
            "{name}: audio bytes changed by the second save"
        );
        println!(
            "ROUNDTRIP {name}: {} -> {} -> {} bytes, first {result:?}, second {result2:?}, pcm md5 {md5_before}, audio bytes {} equal, \
             first packet at {pos_before} -> {pos_after}, comment kept: {kept}, cover checked by lj-tags + {covers:?}, tools: {}",
            original.len(),
            edited.len(),
            fs::metadata(&path).unwrap().len(),
            audio_before.len(),
            said.len()
        );
        if std::env::var("LJ_ROUNDTRIP_VERBOSE").is_ok() {
            said.iter().for_each(|s| println!("    {s}"));
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}
