// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Seeks in AAC-LC with noise substitution. The noise generator runs on through the stream, so
//! after a seek the noise bands hold other noise than a straight decode, and the energy of a
//! short stretch of it is a matter of chance: a bound on it does not tell a right seek from a
//! wrong one. Here the generator is set to where a straight decode has it at the packet the seek
//! starts from; then everything must be the same, bit for bit.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

use super::*;
use crate::tests::{adts_frame, noise_frame};

/// The generator's state before each packet of a straight decode.
fn noise_states<R: Read + Seek>(r: &mut AacReader<R>) -> Vec<u32> {
    let mut d = FrameDecoder::new();
    assert!(d.configure(&r.asc));
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut p = Vec::new();
    let mut states = Vec::new();
    for i in 0..r.usable {
        states.push(d.noise_seed);
        r.packet_payload(i, &mut p).unwrap();
        d.decode(&p, &mut pcm).unwrap();
    }
    states
}

/// Seeks to places all over the track, its last samples among them. Returns how many seeks were
/// compared, 0 for a stream with SBR or without noise substitution.
fn check<R: Read + Seek>(r: &mut AacReader<R>, what: &str) -> usize {
    let (mut straight, mut buf) = (Vec::new(), Vec::new());
    while r.read_block(&mut buf).unwrap().is_some() {
        straight.extend_from_slice(&buf);
    }
    if r.sbr() || !r.noise_substituted() {
        return 0;
    }
    let states = noise_states(r);
    let total = r.total_frames();
    let frame = r.frame_samples as u64;
    let mut positions = vec![0, 1, total - 1, total.saturating_sub(300)];
    positions.extend((0..40).map(|i| total * i / 40 + i * 131 % frame));
    let mut n = 0;
    for p in positions.into_iter().filter(|&p| p < total) {
        let packet = ((p + r.start_trim) / frame) as usize + r.lead;
        let first = packet.saturating_sub(r.warmup).max(r.lead);
        r.dec.noise_seed = states[first];
        assert_eq!(r.seek_frame(p).unwrap(), p, "{what}");
        assert_eq!(r.next, packet, "{what}: the packet of {p}");
        let mut at = p as usize * r.channels;
        // Half a second: noise and signal have long left the filterbank's memory.
        let end = (at + r.rate as usize / 2 * r.channels).min(straight.len());
        while at < end && r.read_block(&mut buf).unwrap().is_some() {
            assert!(
                buf[..] == straight[at..at + buf.len()],
                "{what}: seek to {p} differs from a straight decode at {}",
                at / r.channels
            );
            at += buf.len();
        }
        assert!(at >= end, "{what}: seek to {p} ends early");
        n += 1;
    }
    n
}

#[test]
fn a_seek_differs_from_a_straight_decode_by_the_noise_only() {
    let mut file = Vec::new();
    for i in 0..40 {
        // Another level in every frame, so that a frame too early or late is not the same.
        file.extend_from_slice(&adts_frame(&noise_frame(256 + 20 + i % 13), 1, false));
    }
    let mut r = crate::reader_from(Cursor::new(file)).unwrap();
    assert!(check(&mut r, "noise frames") > 40);
}

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see tests/make-fixtures.sh"]
fn every_file_with_noise_seeks_bit_for_bit_from_the_same_noise() {
    let dir = PathBuf::from(std::env::var_os("LJ_AAC_FIXTURES").expect("LJ_AAC_FIXTURES"));
    let (mut files, mut seeks) = (0, 0);
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let ours = [".m4a", ".mp4", ".mov", ".aac"]
            .iter()
            .any(|e| name.ends_with(e));
        if !ours
            || ["other_", "refused_", "long_"]
                .iter()
                .any(|p| name.starts_with(p))
        {
            continue;
        }
        let n = check(&mut crate::open_reader(&path).unwrap(), &name);
        files += (n > 0) as usize;
        seeks += n;
    }
    eprintln!("seek: {seeks} seeks in {files} files with noise substitution bit-identical");
    assert!(files > 0);
}
