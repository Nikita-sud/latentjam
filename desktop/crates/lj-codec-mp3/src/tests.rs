// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whole-decoder tests that need no files: streams come from the test generator.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use lj_core::Decoder;

use crate::header::{FrameHeader, Layer};
use crate::testgen::{layer1_stream, layer3_stream, GenMode, GenOptions, Rng};
use crate::{is_not_our_format, sniff_reader, Mp3Decoder, Mp3Reader};

fn l3(rate: u32, mode: GenMode, crc: bool, frames: usize) -> GenOptions {
    GenOptions {
        layer: Layer::III,
        sample_rate: rate,
        mode,
        crc,
        frames,
        bitrate: (12, 14),
        reservoir: true,
        short_blocks: true,
        mixed_blocks: true,
        stuffing: false,
        same_blocks: true,
    }
}

fn l1(rate: u32, mode: GenMode, crc: bool, frames: usize) -> GenOptions {
    GenOptions {
        layer: Layer::I,
        bitrate: (8, 14),
        reservoir: false,
        short_blocks: false,
        mixed_blocks: false,
        ..l3(rate, mode, crc, frames)
    }
}

const JOINT: GenMode = GenMode::Joint { ext: 0b1111 };

/// Every raw frame of a stream: (frames, interleaved samples).
fn decode_raw(bytes: &[u8]) -> (Vec<crate::RawFrame>, Vec<f32>, u64) {
    let mut r = Mp3Reader::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut frames = Vec::new();
    let mut all = Vec::new();
    let mut buf = Vec::new();
    while let Some(f) = r.next_raw_frame(&mut buf).unwrap() {
        frames.push(f);
        all.extend_from_slice(&buf);
    }
    (frames, all, r.damaged_frames())
}

fn decode_out(bytes: &[u8]) -> Vec<f32> {
    let mut r = Mp3Reader::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut all = Vec::new();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).unwrap() > 0 {
        all.extend_from_slice(&buf);
    }
    all
}

#[test]
fn generated_streams_decode_cleanly_with_exact_positions() {
    for (opts, spf) in [
        (l3(44100, JOINT, true, 60), 1152),
        (l3(22050, JOINT, false, 60), 576),
        (l3(8000, GenMode::Mono, true, 60), 576),
        (l1(48000, JOINT, true, 100), 384),
        (l1(16000, GenMode::Mono, false, 100), 384),
    ] {
        let bytes = match opts.layer {
            Layer::I => layer1_stream(&opts, 7),
            _ => layer3_stream(&opts, 7),
        };
        let (frames, pcm, damaged) = decode_raw(&bytes);
        assert_eq!(damaged, 0, "{opts:?}");
        assert_eq!(frames.len(), opts.frames);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.index, i as u64);
            assert_eq!(f.first_sample, (i * spf) as u64);
            assert_eq!(f.samples, spf);
            assert!(!f.damaged);
        }
        let ch = if opts.mode == GenMode::Mono { 1 } else { 2 };
        assert_eq!(pcm.len(), opts.frames * spf * ch);
        assert!(pcm.iter().all(|v| v.is_finite()));
        assert!(pcm.iter().any(|&v| v != 0.0));
    }
}

#[test]
fn seeking_matches_straight_decoding() {
    for opts in [
        l3(44100, JOINT, false, 80),
        l3(24000, JOINT, true, 80),
        l1(44100, JOINT, false, 120),
    ] {
        let bytes = match opts.layer {
            Layer::I => layer1_stream(&opts, 99),
            _ => layer3_stream(&opts, 99),
        };
        let straight = decode_out(&bytes);
        let ch = if opts.mode == GenMode::Mono { 1 } else { 2 };
        let total = (straight.len() / ch) as u64;
        let mut r = Mp3Reader::new(Cursor::new(bytes.clone())).unwrap();
        let mut rng = Rng(5);
        let mut buf = Vec::new();
        for _ in 0..40 {
            let t = rng.below(total + 50);
            let landed = r.seek_sample(t).unwrap();
            assert_eq!(landed, t.min(total));
            let mut got = Vec::new();
            while got.len() < 2000 * ch {
                if r.read_block(&mut buf).unwrap() == 0 {
                    break;
                }
                got.extend_from_slice(&buf);
            }
            let s = landed as usize * ch;
            let e = (s + 2000 * ch).min(straight.len());
            got.truncate(e - s);
            assert!(got == straight[s..e], "{opts:?}: after seek to {t}");
        }
        // Through the Decoder trait in milliseconds.
        let mut d = Mp3Decoder::new(Mp3Reader::new(Cursor::new(bytes)).unwrap());
        let rate = opts.sample_rate as u64;
        let landed = d.seek(500).unwrap();
        assert!(landed.abs_diff(500.min(total * 1000 / rate)) <= 1);
        assert_eq!(d.format().sample_rate, opts.sample_rate);
        assert_eq!(d.duration_ms(), Some((total * 1000 + rate / 2) / rate));
    }
}

/// A CRC failure costs exactly that frame: it decodes as silence of the right length and the
/// counter says why.
#[test]
fn a_crc_failure_is_one_damaged_frame() {
    let bytes = layer3_stream(&l3(44100, GenMode::Stereo, true, 40), 3);
    let (frames, clean, _) = decode_raw(&bytes);
    let victim = 20;
    let off = frames[victim].offset.unwrap() as usize;
    let mut bad = bytes.clone();
    bad[off + 10] ^= 0x10; // inside the side information
    let mut r = Mp3Reader::new(Cursor::new(bad)).unwrap();
    let mut got = Vec::new();
    let mut buf = Vec::new();
    let mut flagged = Vec::new();
    while let Some(f) = r.next_raw_frame(&mut buf).unwrap() {
        if f.damaged {
            flagged.push(f.index);
        }
        got.extend_from_slice(&buf);
    }
    assert_eq!(flagged, vec![victim as u64]);
    assert_eq!(r.last_damage(), Some("CRC mismatch"));
    assert_eq!(got.len(), clean.len());
    // Frames before the damage are untouched.
    let before = frames[victim].first_sample as usize * 2;
    assert!(got[..before] == clean[..before]);
}

/// Starting in the middle of a stream (a cut file) loses only the frames whose main data lie
/// before the cut, and that is not counted as damage.
#[test]
fn a_cut_stream_starts_without_damage() {
    let bytes = layer3_stream(&l3(44100, JOINT, false, 50), 4);
    let (frames, _, _) = decode_raw(&bytes);
    let cut = frames[10].offset.unwrap() as usize + 7;
    let (frames2, pcm, damaged) = decode_raw(&bytes[cut..]);
    assert_eq!(damaged, 0);
    assert_eq!(frames2.len(), 39);
    assert!(pcm.iter().all(|v| v.is_finite()));
}

/// Containers around the frames: ID3v2 tags, junk, trailing ID3v1 and APE tags, RIFF/WAVE.
#[test]
fn tags_junk_and_riff_are_skipped() {
    let stream = layer3_stream(&l3(44100, JOINT, false, 30), 8);
    let clean = decode_out(&stream);
    let mut id3 = b"ID3\x04\x00\x10\x00\x00\x01\x00".to_vec(); // v2.4, footer, 128 bytes
    id3.extend(std::iter::repeat_n(0u8, 128));
    id3.extend_from_slice(b"3DI\x04\x00\x10\x00\x00\x01\x00");
    let mut junk = vec![0x55u8; 1000];
    junk[500] = 0xFF; // a lone sync byte in the junk
    let mut ape = b"APETAGEX".to_vec();
    ape.extend_from_slice(&2000u32.to_le_bytes());
    ape.extend_from_slice(&32u32.to_le_bytes());
    ape.extend_from_slice(&0u32.to_le_bytes());
    ape.extend_from_slice(&0u32.to_le_bytes());
    ape.extend_from_slice(&[0u8; 8]);
    let mut v1 = b"TAG".to_vec();
    v1.extend(std::iter::repeat_n(b' ', 125));
    let mut file = id3.clone();
    file.extend_from_slice(&id3);
    file.extend_from_slice(&junk);
    file.extend_from_slice(&stream);
    file.extend_from_slice(&ape);
    file.extend_from_slice(&v1);
    assert!(decode_out(&file) == clean);
    // RIFF/WAVE with format tag 0x55.
    let mut riff = b"RIFF".to_vec();
    let fmt: [u8; 16] = [0x55, 0, 2, 0, 0x44, 0xAC, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
    let body_len = 4 + 8 + 16 + 8 + stream.len();
    riff.extend_from_slice(&(body_len as u32).to_le_bytes());
    riff.extend_from_slice(b"WAVEfmt ");
    riff.extend_from_slice(&16u32.to_le_bytes());
    riff.extend_from_slice(&fmt);
    riff.extend_from_slice(b"data");
    riff.extend_from_slice(&(stream.len() as u32).to_le_bytes());
    riff.extend_from_slice(&stream);
    assert!(decode_out(&riff) == clean);
}

/// An Info frame with a LAME tag in front: it is not played, and the delay and padding it
/// gives are trimmed.
#[test]
fn info_frame_gives_gapless_output() {
    let stream = layer3_stream(&l3(44100, GenMode::Stereo, false, 40), 9);
    let raw = decode_out(&stream);
    let first = FrameHeader::parse(&stream).unwrap();
    // A 128 kbit/s frame with the same version, rate and mode.
    let hdr = [0xFF, 0xFB, 0x90, first.raw[3] & 0xC0];
    let h = FrameHeader::parse(&hdr).unwrap();
    let mut info = vec![0u8; h.frame_len().unwrap()];
    info[..4].copy_from_slice(&hdr);
    let at = 4 + h.side_info_len();
    info[at..at + 4].copy_from_slice(b"Info");
    info[at + 4..at + 8].copy_from_slice(&1u32.to_be_bytes());
    info[at + 8..at + 12].copy_from_slice(&40u32.to_be_bytes());
    let lame = at + 12;
    info[lame..lame + 9].copy_from_slice(b"LAME3.100");
    let (delay, padding) = (576u32, 1000u32);
    info[lame + 21] = (delay >> 4) as u8;
    info[lame + 22] = ((delay & 15) << 4) as u8 | (padding >> 8) as u8;
    info[lame + 23] = padding as u8;
    let mut file = info;
    file.extend_from_slice(&stream);
    let r = Mp3Reader::new(Cursor::new(file.clone())).unwrap();
    assert_eq!(r.info().gapless, Some((delay, padding)));
    assert_eq!(r.info().tag.as_ref().unwrap().frames, Some(40));
    let out = decode_out(&file);
    let skip = (delay + 529) as usize * 2;
    let n = (40 * 1152 - delay - padding) as usize * 2;
    assert_eq!(out.len(), n);
    assert!(out[..] == raw[skip..skip + n]);
    let d = Mp3Decoder::new(r);
    let exact = (40 * 1152 - delay - padding) as u64;
    assert_eq!(d.duration_ms(), Some((exact * 1000 + 22050) / 44100));
}

/// `stream` as an encoder writes it: in front a 128 kbit/s Info frame with a LAME tag, for 44.1 kHz
/// stereo, that counts `frames` frames and `bytes` bytes.
fn tagged(stream: &[u8], frames: u32, bytes: usize) -> Vec<u8> {
    let mut f = vec![0u8; 417];
    f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    let t = &mut f[36..];
    t[..8].copy_from_slice(b"Info\0\0\0\x03");
    t[8..12].copy_from_slice(&frames.to_be_bytes());
    t[12..16].copy_from_slice(&(bytes as u32).to_be_bytes());
    t[16..25].copy_from_slice(b"LAME3.100");
    // Delay 576, padding 1000.
    t[37..40].copy_from_slice(&[0x24, 0x03, 0xE8]);
    f.extend_from_slice(stream);
    f
}

/// Files joined byte to byte play to the end of the last one, although the first one's Info frame
/// counts only its own frames; what stands between them is not heard.
#[test]
fn joined_files_play_to_the_end() {
    let a = layer3_stream(&l3(44100, GenMode::Stereo, false, 40), 9);
    let mut other = l3(44100, GenMode::Stereo, false, 200);
    other.bitrate = (9, 11);
    let b = layer3_stream(&other, 10);
    let (alone_a, alone_b) = (decode_out(&a), decode_out(&b));
    let mut v1 = b"TAG".to_vec();
    v1.resize(128, b' ');
    let mut ape = b"APETAGEX".to_vec();
    for n in [2000u32, 72, 1, 0xA000_0000, 0, 0] {
        ape.extend_from_slice(&n.to_le_bytes());
    }
    ape.resize(104, 1);
    let mut id3 = b"ID3\x03\x00\x00\x00\x00\x4E\x10".to_vec(); // 10,000 bytes
    id3.resize(10 + 10_000, 0);
    let short_id3 = b"ID3\x03\x00\x00\x00\x00\x00\x05title".to_vec();
    for between in [
        Vec::new(),
        v1.clone(),
        id3.clone(),
        short_id3,
        [ape, v1.clone(), id3].concat(),
    ] {
        let first = tagged(&a, 40, 417 + a.len());
        let last = tagged(&b, 200, 417 + b.len());
        let file = [first, between, last, v1.clone()].concat();
        let (_, _, damaged) = decode_raw(&file);
        assert_eq!(damaged, 0);
        let out = decode_out(&file);
        // The second Info frame is one frame with nothing in it.
        let second = (40 + 1) * 1152 * 2;
        assert_eq!(out.len(), second + 200 * 1152 * 2);
        assert!(out[..alone_a.len()] == alone_a[..]);
        assert!(out[second - 128..second].iter().all(|v| v.abs() < 1e-6));
        assert!(out[second..] == alone_b[..]);

        let mut r = Mp3Reader::new(Cursor::new(file)).unwrap();
        assert_eq!(r.info().gapless, None);
        assert_eq!(r.total_samples(), Some(241 * 1152));
        for at in [30_000u64, 46_500, 47_300, 200_000] {
            assert_eq!(r.seek_sample(at).unwrap(), at);
            let mut buf = Vec::new();
            let n = r.read_block(&mut buf).unwrap() * 2;
            let from = at as usize * 2;
            assert!(
                n > 0 && buf[..] == out[from..from + n],
                "after a seek to {at}"
            );
        }
    }
}

/// Bytes the tag frame does not count are no second part when there are no more frames than it
/// counts.
#[test]
fn a_wrong_byte_count_does_not_undo_the_tag() {
    let stream = layer3_stream(&l3(44100, GenMode::Stereo, false, 120), 9);
    let right = tagged(&stream, 120, 417 + stream.len());
    let want = decode_out(&right);
    assert_eq!(want.len(), (120 * 1152 - 576 - 1000) * 2);
    let junk = [right, vec![0x55; 200_000]].concat();
    assert!(decode_out(&junk) == want);
    assert!(decode_out(&tagged(&stream, 120, 1000)) == want);
}

#[test]
fn sniffing_accepts_mpeg_and_rejects_the_rest() {
    let stream = layer3_stream(&l3(44100, JOINT, false, 10), 1);
    assert!(sniff_reader(Cursor::new(stream.clone())).is_ok());
    let l1s = layer1_stream(&l1(44100, JOINT, false, 30), 1);
    assert!(sniff_reader(Cursor::new(l1s)).is_ok());
    for head in [
        &b"fLaC\0\0\0\x22"[..],
        b"OggS\0\x02",
        b"RIFF\0\0\0\0WAVEfmt ",
        b"\0\0\0\x20ftypM4A ",
    ] {
        let mut v = head.to_vec();
        v.resize(4096, 0);
        let e = sniff_reader(Cursor::new(v)).unwrap_err();
        assert!(is_not_our_format(&e), "{head:?}: {e}");
    }
    // FLAC behind an ID3v2 tag.
    let mut v = b"ID3\x03\x00\x00\x00\x00\x00\x0A".to_vec();
    v.extend_from_slice(&[0; 10]);
    v.extend_from_slice(b"fLaC");
    v.resize(4096, 0);
    assert!(is_not_our_format(
        &sniff_reader(Cursor::new(v)).unwrap_err()
    ));
    // Noise and silence are not MPEG audio.
    let mut rng = Rng(77);
    let noise: Vec<u8> = (0..100_000).map(|_| rng.next() as u8).collect();
    assert!(is_not_our_format(
        &sniff_reader(Cursor::new(noise)).unwrap_err()
    ));
    assert!(is_not_our_format(
        &sniff_reader(Cursor::new(vec![0u8; 10_000])).unwrap_err()
    ));
    assert!(is_not_our_format(
        &sniff_reader(Cursor::new(Vec::new())).unwrap_err()
    ));
}

/// Truncations and bit flips of generated streams: never a panic, never a non-finite or
/// runaway output.
#[test]
fn damaged_generated_streams_never_panic() {
    let streams = [
        layer3_stream(&l3(44100, JOINT, true, 30), 21),
        layer3_stream(&l3(22050, JOINT, false, 30), 22),
        layer3_stream(&l3(8000, GenMode::Mono, false, 30), 23),
        layer1_stream(&l1(32000, JOINT, true, 60), 24),
    ];
    let mut rng = Rng(0xBAD);
    for s in &streams {
        for k in 0..150 {
            let mut b = s.clone();
            if k % 2 == 0 {
                b.truncate(rng.below(b.len() as u64) as usize);
            } else {
                for _ in 0..1 + rng.below(10) {
                    let i = rng.below(b.len() as u64) as usize;
                    b[i] ^= 1 << rng.below(8);
                }
            }
            let res = catch_unwind(AssertUnwindSafe(|| {
                let Ok(mut r) = Mp3Reader::new(Cursor::new(b)) else {
                    return;
                };
                let mut buf = Vec::new();
                let mut n = 0;
                while let Ok(k) = r.read_block(&mut buf) {
                    if k == 0 {
                        break;
                    }
                    assert!(buf.iter().all(|v| v.is_finite() && v.abs() < 1e4));
                    n += k;
                    assert!(n < 10_000_000);
                }
                let _ = r.seek_sample(1000);
            }));
            assert!(res.is_ok(), "variant {k} panicked");
        }
    }
}

/// Frames handed over one by one decode as the stream reader decodes them.
#[test]
fn frame_decoder_matches_the_stream_reader() {
    for opts in [
        l3(44100, JOINT, true, 40),
        l3(22050, GenMode::Mono, false, 30),
        l1(48000, GenMode::Stereo, false, 20),
    ] {
        let bytes = if opts.layer == Layer::I {
            layer1_stream(&opts, 4)
        } else {
            layer3_stream(&opts, 4)
        };
        let (frames, want, damaged) = decode_raw(&bytes);
        assert_eq!(damaged, 0);
        let mut d = crate::FrameDecoder::new();
        let mut got = Vec::new();
        let mut out = Vec::new();
        for (i, f) in frames.iter().enumerate() {
            let start = f.offset.unwrap() as usize;
            let end = frames
                .get(i + 1)
                .and_then(|n| n.offset)
                .map_or(bytes.len(), |o| o as usize);
            let (h, _) = d.decode(&bytes[start..end], &mut out).expect("header");
            assert_eq!(h.samples_per_frame(), f.samples);
            got.extend_from_slice(&out);
        }
        assert_eq!(got, want);
        assert!(d.decode(&[0, 1, 2, 3], &mut out).is_none());
    }
}

/// A tag frame that says "0 frames" (a writer that never came back to fill it in) says nothing:
/// the track is played whole and has a length.
#[test]
fn a_tag_frame_with_no_frames_counted_does_not_end_the_track() {
    let stream = layer3_stream(&l3(44100, GenMode::Stereo, false, 40), 9);
    let want = decode_out(&stream);
    let head = [0xFF, 0xFB, 0x90, 0x00];
    let len = FrameHeader::parse(&head).unwrap().frame_len().unwrap();
    let tag = |fill: &dyn Fn(&mut [u8])| {
        let mut f = vec![0u8; len];
        f[..4].copy_from_slice(&head);
        fill(&mut f[36..]);
        f
    };
    let info = tag(&|t| {
        t[..8].copy_from_slice(b"Info\0\0\0\x01");
        t[12..21].copy_from_slice(b"LAME3.100");
    });
    let vbri = tag(&|t| t[..4].copy_from_slice(b"VBRI"));
    for tag in [info, vbri] {
        let file = [tag, stream.clone()].concat();
        assert!(decode_out(&file) == want);
        let d = Mp3Decoder::new(Mp3Reader::new(Cursor::new(file)).unwrap());
        assert!(d.duration_ms().unwrap() > 500, "{:?}", d.duration_ms());
    }
}

/// A source that counts how often it is read.
struct Counted(Cursor<Vec<u8>>, std::rc::Rc<std::cell::Cell<usize>>);

impl std::io::Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1.set(self.1.get() + 1);
        self.0.read(buf)
    }
}

impl std::io::Seek for Counted {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

/// Junk full of bytes that could start a frame, before the first frame and between two, is
/// searched from memory, not with a read for every byte.
#[test]
fn long_runs_of_sync_bytes_are_searched_from_memory() {
    let stream = layer3_stream(&l3(44100, JOINT, false, 20), 3);
    let run = vec![0xFF; 1 << 20];
    let file = [&run[..], &stream, &run, &stream].concat();
    let len = file.len();
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut r = Mp3Reader::new(Counted(Cursor::new(file), reads.clone())).unwrap();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).unwrap() > 0 {}
    assert!(r.damaged_frames() > 0);
    assert!(reads.get() < len / 10_000, "{} reads", reads.get());
}
