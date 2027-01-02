// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temporary(bytes: &[u8]) -> File {
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "lj-codecs-{}-{}",
        std::process::id(),
        NUMBER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    fs::remove_file(path).unwrap();
    f.write_all(bytes).unwrap();
    f
}

fn budget() -> Budget {
    Budget {
        start: Instant::now(),
        window_start_ns: AtomicU64::new(0),
        cancelled: None,
        context: 0,
    }
}

#[test]
fn bounded_reads_and_seeks_do_not_touch_the_shared_cursor() {
    let mut f = temporary(b"xABCDEz");
    let guard = budget();
    let mut r = Region::new(f.try_clone().unwrap(), 1, 5, &guard).unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(r.read(&mut buf).unwrap(), 5);
    assert_eq!(&buf[..5], b"ABCDE");
    assert_eq!(r.read(&mut buf).unwrap(), 0);
    assert!(r.seek(SeekFrom::Start(6)).is_err());
    assert!(r.seek(SeekFrom::Current(-6)).is_err());
    assert_eq!(r.seek(SeekFrom::End(-2)).unwrap(), 3);
    assert_eq!(r.read(&mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"DE");
    assert_eq!(f.stream_position().unwrap(), 7);
}

#[test]
fn refuses_invalid_or_unbounded_ranges_and_nonregular_files() {
    let guard = budget();
    for (off, len) in [
        (0, -2),
        (1, -1),
        (-1, 1),
        (0, 0),
        (1, 2),
        (1, i64::MAX),
        (i64::MAX, 1),
    ] {
        assert!(Region::new(temporary(b"ab"), off, len, &guard).is_none());
    }
    assert!(Region::new(File::open("/dev/null").unwrap(), 0, -1, &guard).is_none());
    assert!(Region::new(temporary(b"x"), 0, -1, &guard).is_some());
}

#[test]
fn refuses_reads_after_deadline_or_truncation() {
    let f = temporary(b"abc");
    let mut guard = budget();
    guard.start -= DEADLINE;
    assert!(Region::new(f.try_clone().unwrap(), 0, -1, &guard).is_none());
    let guard = budget();
    let mut r = Region::new(f.try_clone().unwrap(), 0, -1, &guard).unwrap();
    f.set_len(0).unwrap();
    assert_eq!(
        r.read(&mut [0u8; 3]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[derive(Default)]
struct Probe {
    samples: Vec<Vec<f32>>,
    checks: usize,
    cancel_after: Option<usize>,
    stop_after: Option<usize>,
}

unsafe extern "C" fn cancelled(ctx: *mut c_void) -> i32 {
    let p = unsafe { &mut *(ctx as *mut Probe) };
    p.checks += 1;
    i32::from(p.cancel_after == Some(p.samples.len()))
}

unsafe extern "C" fn emit(ctx: *mut c_void, samples: *const f32) -> i32 {
    let p = unsafe { &mut *(ctx as *mut Probe) };
    p.samples
        .push(unsafe { std::slice::from_raw_parts(samples, OUTPUT) }.to_vec());
    i32::from(p.stop_after != Some(p.samples.len()))
}

fn batch(f: &File, off: i64, len: i64, starts: &[i64], kind: i32, mut p: Probe) -> Probe {
    unsafe {
        lj_analyze_windows_fd(
            f.as_raw_fd(),
            off,
            len,
            starts.as_ptr(),
            starts.len() as i32,
            kind,
            Some(cancelled),
            Some(emit),
            &mut p as *mut _ as *mut c_void,
        );
    }
    p
}

fn probe(f: &File, off: i64, len: i64, ms: i64, kind: i32, ok: bool) -> Vec<f32> {
    let mut p = batch(f, off, len, &[ms], kind, Probe::default());
    assert_eq!(
        p.samples.len(),
        usize::from(ok),
        "offset={off} length={len} ms={ms} kind={kind}"
    );
    if let Some(out) = p.samples.pop() {
        assert!(out.iter().all(|&x| x.is_finite() && x.abs() <= 1.0));
        assert!(out.iter().any(|&x| x != 0.0));
        out
    } else {
        Vec::new()
    }
}

#[test]
fn early_errors_and_cancellation_leave_output_untouched() {
    let f = temporary(&[0u8; 1024]);
    for (ms, kind) in [(1000, 1), (0, 2), (0, 3), (-1, 1), (i64::MAX, 1)] {
        probe(&f, 0, -1, ms, kind, false);
    }
    for starts in [&[][..], &[0, 0], &[1, 0], &[3, 2, 4], &[0, 1, 2, 3]] {
        let p = batch(&f, 0, -1, starts, 1, Probe::default());
        assert_eq!(p.checks, 0);
        assert!(p.samples.is_empty());
    }
    let p = batch(
        &f,
        0,
        -1,
        &[0],
        1,
        Probe {
            cancel_after: Some(0),
            ..Probe::default()
        },
    );
    assert_eq!(p.checks, 1);
    assert!(p.samples.is_empty());
}

#[test]
fn each_window_gets_fresh_read_and_time_limits() {
    let mut guard = budget();
    guard.start -= DEADLINE;
    assert!(guard.check().is_err());
    guard.next_window();
    let mut r = Region::new(temporary(b"abc"), 0, -1, &guard).unwrap();
    let mut byte = [0];
    r.read_exact(&mut byte).unwrap();
    r.remaining = 0;
    r.calls = 8192;
    assert!(r.read(&mut byte).is_err());
    guard.next_window();
    r.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [b'b']);
    assert_eq!(r.calls, 1);
    assert_eq!(r.remaining, MAX_READ - 1);
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn encoded_fixtures_on_small_stack() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            for (name, kind) in [
                ("stereo.mp3", 1),
                ("vbr.mp3", 1),
                ("mono.mp3", 1),
                ("low.mp3", 1),
                ("aac.m4a", 2),
                ("track.flac", 3),
                ("track.wav", 4),
                ("track.ogg", 5),
                ("track.opus", 6),
                ("alac.m4a", 7),
            ] {
                eprintln!("Checking {name}");
                let mut asset = File::open(dir.join(name)).unwrap();
                asset.seek(SeekFrom::Start(7)).unwrap();
                let mut wrapped = temporary(&[0xcc; 731]);
                let len = std::io::copy(&mut File::open(dir.join(name)).unwrap(), &mut wrapped)
                    .unwrap() as i64;
                wrapped.write_all(&[0xdd; 243]).unwrap();
                let starts = [0, 10000, 17851];
                let prefetched = batch(&wrapped, 731, len, &starts, kind, Probe::default());
                assert_eq!(prefetched.samples.len(), starts.len());
                for (ms, samples) in starts.into_iter().zip(prefetched.samples) {
                    let a = probe(&asset, 0, -1, ms, kind, true);
                    let b = probe(&wrapped, 731, len, ms, kind, true);
                    assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()));
                    assert!(
                        a.iter()
                            .zip(samples)
                            .all(|(x, y)| x.to_bits() == y.to_bits()),
                        "{name} at {ms}"
                    );
                }
                probe(&asset, 0, -1, 26000, kind, false);
                probe(&wrapped, 731, len / 4, 10000, kind, false);
                for other in 1..=7 {
                    if kind != other {
                        probe(&asset, 0, -1, 0, other, false);
                    }
                }
                assert_eq!(asset.stream_position().unwrap(), 7);
                assert_eq!(wrapped.stream_position().unwrap(), (731 + len + 243) as u64);
            }
            for name in ["stream.aac", "short.m4a"] {
                probe(&File::open(dir.join(name)).unwrap(), 0, -1, 0, 2, false);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn damaged_alac_packet_after_good_audio_is_not_concealed() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    let bytes = fs::read(dir.join("alac.m4a")).unwrap();
    let damaged = temporary(&bytes);
    let packet = lj_mp4::Mp4Demuxer::new(std::io::Cursor::new(bytes))
        .unwrap()
        .packet(3)
        .unwrap();
    // Forbidden CCE element and ID_END with no audio channels.
    for bad in [0x40, 0xe0] {
        damaged.write_all_at(&[bad], packet.offset).unwrap();
        let mut reader = lj_codec_alac::AlacReader::new_mp4(
            lj_mp4::Mp4Demuxer::new(damaged.try_clone().unwrap()).unwrap(),
        )
        .unwrap();
        let mut pcm = Vec::new();
        for _ in 0..3 {
            assert!(reader.read_i32(&mut pcm).unwrap().is_some());
        }
        assert!(reader.read_i32(&mut pcm).is_err());
        probe(&damaged, 0, -1, 0, 7, false);
    }
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn damaged_frames_and_chained_ogg_are_rejected() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    for (file, kind) in [("track.flac", 3), ("track.ogg", 5), ("track.opus", 6)] {
        let mut bytes = fs::read(dir.join(file)).unwrap();
        if matches!(kind, 5 | 6) {
            let chained = temporary(&[bytes.as_slice(), bytes.as_slice()].concat());
            probe(&chained, 0, -1, 0, kind, false);
        }
        // Flip a bit well inside the first ten seconds, without altering container size.
        let at = bytes.len() / 8;
        bytes[at] ^= 1;
        let damaged = temporary(&bytes);
        probe(&damaged, 0, -1, 0, kind, false);
    }
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn inconsistent_wav_block_alignment_is_rejected() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    let mut bytes = fs::read(dir.join("track.wav")).unwrap();
    let fmt = bytes.windows(4).position(|x| x == b"fmt ").unwrap() + 8;
    let align = &mut bytes[fmt + 12..fmt + 14];
    assert_eq!(align, 6u16.to_le_bytes());
    align.copy_from_slice(&8u16.to_le_bytes());
    probe(&temporary(&bytes), 0, -1, 0, 4, false);
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn incomplete_and_interrupted_batches_only_publish_completed_prefix() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    let f = File::open(dir.join("track.wav")).unwrap();
    let starts = [1000, 4250, 26000];
    for (n, options) in [
        (2, Probe::default()),
        (
            1,
            Probe {
                cancel_after: Some(1),
                ..Probe::default()
            },
        ),
        (
            1,
            Probe {
                stop_after: Some(1),
                ..Probe::default()
            },
        ),
    ] {
        let p = batch(&f, 0, -1, &starts, 4, options);
        assert_eq!(p.samples.len(), n);
        for (ms, samples) in starts.into_iter().zip(p.samples) {
            assert_eq!(samples, probe(&f, 0, -1, ms, 4, true));
        }
    }
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn aac_perceptual_noise_does_not_carry_across_analysis_windows() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    let f = File::open(dir.join("pns.m4a")).unwrap();
    let starts = [1000, 10000, 20000];
    let got = batch(&f, 0, -1, &starts, 2, Probe::default());
    assert_eq!(got.samples.len(), starts.len());

    // Positive control: verify this signal actually exercises AAC perceptual noise
    // substitution and that a playback decoder would keep its noise state on seek.
    let mp4 = lj_mp4::Mp4Demuxer::new(f.try_clone().unwrap()).unwrap();
    let mut playback = AacDecoder::new(AacReader::new_mp4(mp4).unwrap());
    let mut diverged = false;
    for (ms, samples) in starts.into_iter().zip(got.samples) {
        let expected = probe(&f, 0, -1, ms, 2, true);
        assert!(expected
            .iter()
            .zip(samples)
            .all(|(x, y)| x.to_bits() == y.to_bits()));
        let carried = window(&mut playback, &budget(), ms as u64, Samples::Rounded).unwrap();
        diverged |= expected != carried;
    }
    assert!(playback.reader().noise_substituted());
    assert!(diverged, "fixture no longer exposes AAC noise carry");
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn a_long_mp3_gets_the_same_windows_alone_and_in_a_batch() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    // With a frame count in its header and without one, which costs a walk when it is opened.
    for name in ["long.mp3", "bare.mp3"] {
        let f = File::open(dir.join(name)).unwrap();
        let len = f.metadata().unwrap().len();
        assert!((MAX_MP3 - (1 << 20)..=MAX_MP3).contains(&len), "{len}");
        let starts = [186_000, 465_000, 744_000];
        let together = batch(&f, 0, -1, &starts, 1, Probe::default());
        assert_eq!(together.samples.len(), starts.len());
        for (ms, samples) in starts.into_iter().zip(together.samples) {
            assert!(probe(&f, 0, -1, ms, 1, true) == samples, "{name} {ms}");
        }
    }
    // One past the limit is declined whichever way it is asked for.
    let mut f = File::open(dir.join("long.mp3")).unwrap();
    let mut longer = temporary(&[]);
    std::io::copy(&mut f, &mut longer).unwrap();
    longer.set_len(MAX_MP3 + 1).unwrap();
    probe(&longer, 0, -1, 0, 1, false);
}

#[test]
#[ignore = "run via bash test-signals.sh with FFmpeg"]
fn flac_whose_header_names_no_single_block_size_is_left_to_the_platform() {
    let dir = std::path::PathBuf::from(std::env::var_os("LJ_SIGNALS").unwrap());
    let mut bytes = fs::read(dir.join("track.flac")).unwrap();
    // STREAMINFO follows the marker and the block header: the smallest block, then the largest.
    assert_eq!(bytes[8..10], bytes[10..12]);
    for (smallest, largest) in [(16u16, 8192u16), (0, 0)] {
        bytes[8..10].copy_from_slice(&smallest.to_be_bytes());
        bytes[10..12].copy_from_slice(&largest.to_be_bytes());
        let wrong = temporary(&bytes);
        for ms in [0, 1003, 10_000] {
            probe(&wrong, 0, -1, ms, 3, false);
        }
    }
}
