// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Seeks in HE-AAC and HE-AAC v2 with the player's warm-up, against a straight decode.
//!
//! The noise of the high band and of the core runs on through the stream, so after a seek it is
//! other noise, and its energy tells little (see `noise_seek_tests`). Three things more have a
//! memory longer than some warm-ups: the strength of the high band's predictor, sinusoids that
//! began before the header the seek starts from, and the decorrelator of parametric stereo. So
//! there are two comparisons:
//! * with all of these from the straight decode, everything is the same, bit for bit, from the
//!   first sample on: levels, high band, stereo image, filters. What a header says is never
//!   handed over, so a seek that misses one fails.
//! * with the noise alone, what the memory leaves is small and gone within [`SETTLED`] packets.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::sbr::Carried;
use crate::testenc;

/// Packets after a seek from which on nothing of its start is left. The slowest memory, the
/// predictor's, keeps a quarter a packet: 2^-24, an `f32`'s precision, after twelve; four more for
/// what follows it.
const SETTLED: usize = 16;

/// The most the memory may leave in a packet, against the packet's power: -20 dB, a tenth of the
/// amplitude, which moves the level by less than 1 dB however it falls. (Apple's files: up to
/// -22 dB.)
const LEFT: f64 = 0.01;

/// What a straight decode has before each packet.
#[derive(Clone)]
pub(super) struct Straight {
    states: Arc<Vec<(u32, Vec<Carried>)>>,
    all: bool,
}

impl<R: Read + Seek> AacReader<R> {
    /// Packet `i` is the next one decoded in a seek.
    pub(super) fn carry(&mut self, i: usize) {
        if let Some(c) = &self.carried {
            let (seed, sbr) = &c.states[i];
            self.dec.noise_seed = *seed;
            for (to, from) in self.dec.sbr.iter_mut().zip(sbr) {
                to.carry(from, c.all);
            }
        }
    }
}

fn states<R: Read + Seek>(r: &mut AacReader<R>) -> Vec<(u32, Vec<Carried>)> {
    let mut d = FrameDecoder::new();
    assert!(d.configure(&r.asc));
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut p = Vec::new();
    let mut states = Vec::new();
    for i in 0..r.usable {
        states.push((d.noise_seed, d.sbr.iter().map(|s| s.to_carry()).collect()));
        r.packet_payload(i, &mut p).unwrap();
        d.decode(&p, &mut pcm).unwrap();
    }
    states
}

struct Seeks {
    count: usize,
    /// Those that are the straight decode's bits with its noise alone.
    same: usize,
    /// The most that was left in a packet, against its power.
    left: f64,
}

/// Seeks into the packets `wanted` (`None`: all of them, and the ends). Opens `file` anew for every
/// seek, as the player does. `None` for a stream without SBR.
fn check(file: &[u8], what: &str, wanted: Option<&[u64]>) -> Option<Seeks> {
    let open = || {
        let mut r = crate::reader_from(Cursor::new(file)).unwrap();
        r.set_seek_warmup(SeekWarmup::Full);
        r
    };
    let mut r = open();
    if !r.sbr() {
        return None;
    }
    let (mut straight, mut buf) = (Vec::new(), Vec::new());
    while r.read_block(&mut buf).unwrap().is_some() {
        straight.extend_from_slice(&buf);
    }
    let states = Arc::new(states(&mut r));
    let (total, unit) = (r.total_frames(), r.frame_samples as u64);
    let mut seeks = Seeks {
        count: 0,
        same: 0,
        left: 0.0,
    };
    // Another place in every packet. What a seek finds depends on how far back the headers are.
    let mut positions: Vec<u64> = (0..r.usable as u64)
        .filter(|i| wanted.is_none_or(|w| w.contains(i)))
        .filter_map(|i| (i * unit + i * 977 % unit).checked_sub(r.start_trim))
        .collect();
    if wanted.is_none() {
        positions.extend([0, total - 1]);
    }
    for p in positions.into_iter().filter(|&p| p < total) {
        let mut same = true;
        for all in [true, false] {
            let mut r = open();
            r.carried = Some(Straight {
                states: states.clone(),
                all,
            });
            assert_eq!(r.seek_frame(p).unwrap(), p, "{what}");
            let mut at = p as usize * r.channels;
            for packet in 0..SETTLED + 4 {
                if r.read_block(&mut buf).unwrap().is_none() {
                    assert_eq!(at, straight.len(), "{what}: seek to {p} ends early");
                    break;
                }
                let want = &straight[at..at + buf.len()];
                at += buf.len();
                if buf[..] == *want {
                    continue;
                }
                assert!(
                    !all && packet < SETTLED,
                    "{what}: seek to {p}, packet {packet} after it differs by more than noise"
                );
                same = false;
                let power = |v: &mut dyn Iterator<Item = f32>| v.map(|x| x as f64 * x as f64).sum();
                let signal: f64 = power(&mut want.iter().copied());
                let error: f64 = power(&mut buf.iter().zip(want).map(|(a, b)| a - b));
                // Under a step of 16 bits it is nothing, whatever the signal.
                if error > 1e-9 * buf.len() as f64 {
                    seeks.left = seeks.left.max(error / signal);
                }
            }
        }
        seeks.count += 1;
        seeks.same += same as usize;
    }
    let decibels = 10.0 * seeks.left.log10();
    eprintln!(
        "seek: {what}: {} of {} the same bits from the same noise, the others within {decibels:.1} dB",
        seeks.same, seeks.count
    );
    assert!(seeks.left <= LEFT, "{what}: {decibels:.1} dB left");
    Some(seeks)
}

/// The SBR header comes as often as Apple's encoder sends it, in the packets 0, 21, 42 and 63. The
/// stereo header, every ten packets, is read only once an SBR header has come, so a seek may have to
/// go back past two of those. The seeks: right after an SBR header, where the warm-up is shortest
/// for what waits for it, up to right before the next.
#[test]
fn a_seek_in_he_aac_is_a_straight_decode_but_for_the_noise() {
    let packets = [3, 22, 23, 30, 37, 42, 43, 44, 52, 64, 65];
    for (what, stereo) in [("HE-AAC", None), ("HE-AAC v2", Some(10))] {
        let file = testenc::adts(&testenc::rich_stream(84, 21, stereo));
        let seeks = check(&file, what, Some(&packets)).unwrap();
        assert_eq!(seeks.count, packets.len());
        // The memory is at work in the stream, and gone where the header is far back.
        assert!(seeks.same > 0 && seeks.same < seeks.count, "{what}");
    }
}

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see tests/make-fixtures.sh"]
fn a_seek_in_every_he_aac_file_is_a_straight_decode_but_for_the_noise() {
    let dir = PathBuf::from(std::env::var_os("LJ_AAC_FIXTURES").expect("LJ_AAC_FIXTURES"));
    let mut seeks = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let ours = [".m4a", ".mp4", ".mov", ".aac"]
            .iter()
            .any(|e| name.ends_with(e));
        // The five-minute file is for the speed test.
        if !ours || !name.starts_with("applehe") || name.contains("_long") {
            continue;
        }
        seeks += check(&fs::read(&path).unwrap(), &name, None).map_or(0, |s| s.count);
    }
    assert!(seeks > 0);
}
