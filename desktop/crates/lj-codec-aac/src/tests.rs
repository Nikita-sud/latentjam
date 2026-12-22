// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Unit tests: the bit reader, every Huffman code, the syntax readers, the tools (noise
//! substitution, mid/side, intensity, TNS), the filterbank with every window shape and sequence
//! transition, the inverse MDCT against its definition, the SBR QMF bank, ADTS, and damaged
//! input. The first five tests port the phone repo's tests/lj_aac_test.cpp case by case.

use std::f64::consts::PI;
use std::io::Cursor;

use lj_core::SeekWarmup;

use crate::adts::{id3v2_len, AdtsHeader, AdtsIndex};
use crate::bits::BitReader;
use crate::core::{
    apply_stereo, apply_tns, next_noise, read_ics_info, read_scalefactors, read_sections,
    read_spectrum, read_tns, synthesise, tables, Channel, FrameDecoder, FrameError, Ics,
    EIGHT_SHORT, FRAME, LONG_START, LONG_STOP, MAX_OUTPUT, MAX_SFB, ONLY_LONG, SHORT,
};
use crate::huffman::HuffTable;
use crate::imdct::Imdct;
use crate::reader::HEADER_REACH;
use crate::sbr::{analyse_slots, synthesise_slots, Row, SynthesisHistory, ANALYSIS_TAPS};
use crate::tables::*;
use crate::testenc;

// ------------------------------------------------------------------------------- helpers

#[derive(Default)]
pub(crate) struct BitWriter {
    pub(crate) bytes: Vec<u8>,
    used: usize,
}

impl BitWriter {
    pub(crate) fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }

    pub(crate) fn code(&mut self, row: &HuffRow) {
        self.put(row.code, row.length as u32);
    }

    /// Bits written so far.
    pub(crate) fn bits(&self) -> usize {
        self.used
    }

    /// Zero bits up to the next byte boundary.
    pub(crate) fn align(&mut self) {
        while !self.used.is_multiple_of(8) {
            self.put(0, 1);
        }
    }
}

const MONO44: [u8; 2] = [0x12, 0x08];
const STEREO44: [u8; 2] = [0x12, 0x10];

/// A long-window channel whose first `bands` scalefactor bands are all noise of one level.
pub(crate) fn noise_channel(
    w: &mut BitWriter,
    global_gain: u32,
    noise_start: u32,
    bands: u32,
    ics_info: bool,
) {
    w.put(global_gain, 8);
    if ics_info {
        w.put(0, 1);
        w.put(0, 2);
        w.put(0, 1);
        w.put(bands, 6);
        w.put(0, 1);
    }
    w.put(13, 4);
    w.put(bands, 5);
    w.put(noise_start, 9);
    for _ in 1..bands {
        w.put(0, 1);
    }
    w.put(0, 1);
    w.put(0, 1);
    w.put(0, 1);
}

pub(crate) fn noise_frame(level: u32) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 3);
    w.put(0, 4);
    noise_channel(&mut w, 120, level, 30, true);
    w.put(7, 3);
    w.bytes
}

fn rms(samples: &[f32], count: usize, stride: usize, offset: usize) -> f64 {
    let sum: f64 = (0..count)
        .map(|i| {
            let v = samples[i * stride + offset] as f64;
            v * v
        })
        .sum();
    (sum / count as f64).sqrt()
}

fn configured(config: &[u8]) -> FrameDecoder {
    let mut d = FrameDecoder::new();
    assert!(d.configure(config), "configuration refused");
    d
}

pub(crate) fn sf_row(delta: i32) -> &'static HuffRow {
    HCB_SF
        .iter()
        .find(|r| r.value[0] as i32 == delta + 60)
        .expect("scalefactor delta")
}

fn long_ics(max_sfb: u32) -> Ics {
    let mut w = BitWriter::default();
    w.put(0, 1);
    w.put(ONLY_LONG as u32, 2);
    w.put(0, 1);
    w.put(max_sfb, 6);
    w.put(0, 1);
    let mut ics = Ics::default();
    assert!(read_ics_info(&mut BitReader::new(&w.bytes), &mut ics, 4));
    ics
}

const SPECTRAL: [&[HuffRow]; 11] = [
    &HCB1, &HCB2, &HCB3, &HCB4, &HCB5, &HCB6, &HCB7, &HCB8, &HCB9, &HCB10, &HCB11,
];

// ------------------------------------------------- ports of the phone's lj_aac_test.cpp

#[test]
fn noise_substitution_follows_its_level() {
    let mut level = [0.0f64; 2];
    for step in 0..2u32 {
        let frame = noise_frame(256 + 30 + 8 * step);
        let mut d = configured(&MONO44);
        let mut pcm = vec![0.0f32; MAX_OUTPUT];
        let mut samples = Ok(0);
        for _ in 0..6 {
            samples = d.decode(&frame, &mut pcm);
        }
        assert_eq!(samples, Ok(1024));
        level[step as usize] = rms(&pcm, 1024, 1, 0);
    }
    assert!(
        level[0] > 1e-6 && level[0] < 1.0,
        "noise level {}",
        level[0]
    );
    // Eight steps of the level are 2^(8/4) in amplitude.
    assert!(
        (level[1] / level[0] - 4.0).abs() < 0.2,
        "ratio {}",
        level[1] / level[0]
    );
}

#[test]
fn intensity_stereo_copies_the_left_channel_scaled() {
    let mut ratio = [0.0f64; 2];
    for step in 0..2 {
        let mut w = BitWriter::default();
        w.put(1, 3);
        w.put(0, 4);
        w.put(1, 1);
        w.put(0, 1);
        w.put(0, 2);
        w.put(0, 1);
        w.put(30, 6);
        w.put(0, 1);
        w.put(0, 2);
        noise_channel(&mut w, 120, 256 + 30, 30, false);
        w.put(120, 8);
        w.put(15, 4);
        w.put(30, 5);
        for i in 0..30 {
            if step == 1 && i < 4 {
                w.put(10, 4);
            } else {
                w.put(0, 1);
            }
        }
        w.put(0, 1);
        w.put(0, 1);
        w.put(0, 1);
        w.put(7, 3);
        let mut d = configured(&STEREO44);
        let mut pcm = vec![0.0f32; MAX_OUTPUT];
        let mut samples = Ok(0);
        for _ in 0..6 {
            samples = d.decode(&w.bytes, &mut pcm);
        }
        assert_eq!(samples, Ok(1024));
        if step == 0 {
            let difference: f64 = (0..1024)
                .map(|i| (pcm[2 * i] - pcm[2 * i + 1]).abs() as f64)
                .sum();
            assert!(difference < 1e-4, "position 0 is not a copy: {difference}");
        }
        ratio[step] = rms(&pcm, 1024, 2, 1) / rms(&pcm, 1024, 2, 0);
    }
    assert!((ratio[0] - 1.0).abs() < 1e-3, "ratio {}", ratio[0]);
    assert!(ratio[1] > 0.45 && ratio[1] < 0.75, "ratio {}", ratio[1]);
}

#[test]
fn a_frame_that_overflows_is_silence_and_leaves_nothing_behind() {
    let mut w = BitWriter::default();
    w.put(0, 3);
    w.put(0, 4);
    w.put(255, 8);
    w.put(0, 1);
    w.put(0, 2);
    w.put(0, 1);
    w.put(30, 6);
    w.put(0, 1);
    w.put(11, 4);
    w.put(30, 5);
    for _ in 0..30 {
        w.put(0, 1);
    }
    w.put(0, 1);
    w.put(1, 1);
    w.put(1, 2);
    w.put(1, 1);
    w.put(30, 6);
    w.put(12, 5);
    w.put(0, 1);
    w.put(0, 1);
    for _ in 0..12 {
        w.put(8, 4);
    }
    w.put(0, 1);
    for _ in 0..352 / 2 {
        w.put(4, 5);
        w.put(0, 2);
        for _ in 0..2 {
            w.put(0x1fe, 9);
            w.put(4095, 12);
        }
    }
    w.put(7, 3);
    let quiet = noise_frame(256 + 30);
    let mut d = configured(&MONO44);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    for _ in 0..4 {
        d.decode(&quiet, &mut pcm).unwrap();
    }
    let before = rms(&pcm, 1024, 1, 0);
    assert_eq!(d.decode(&w.bytes, &mut pcm), Err(FrameError::Damaged));
    assert!(
        pcm[..1024].iter().all(|&v| v == 0.0),
        "the overflowing frame is not silence"
    );
    for _ in 0..4 {
        d.decode(&quiet, &mut pcm).unwrap();
    }
    let after = rms(&pcm, 1024, 1, 0);
    assert!(
        after.is_finite() && (after / before - 1.0).abs() < 0.2,
        "before {before}, after {after}"
    );
}

#[test]
fn streams_outside_the_decoder_are_refused() {
    let mut d = FrameDecoder::new();
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    assert_eq!(d.decode(&MONO44, &mut pcm), Err(FrameError::NotConfigured));
    assert!(d.configure(&MONO44) && d.channels() == 1 && d.sample_rate() == 44100);
    assert!(d.configure(&STEREO44) && d.channels() == 2 && d.frame_samples() == 1024);
    for (config, what) in [
        (&[0x12u8, 0x40][..], "channel configuration 8"),
        (&[0x0a, 0x10][..], "AAC Main"),
        (&[0x12, 0x14][..], "960-sample frames"),
        (&[0x16, 0x90][..], "reserved sample rate"),
        (&[0x12][..], "truncated"),
        (&[][..], "empty"),
    ] {
        let mut fresh = FrameDecoder::new();
        assert!(!fresh.configure(config), "{what} was taken");
        assert!(
            crate::config::refusal(config).is_some(),
            "{what} has no reason"
        );
    }
    assert!(crate::config::refusal(&MONO44).is_none());
    assert!(crate::config::refusal(&[0x0a, 0x10])
        .unwrap()
        .contains("Main"));
}

#[test]
fn damaged_input_is_silence_not_a_crash() {
    let mut seed: u32 = 47;
    let mut next = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    let configs: [[u8; 2]; 6] = [
        [0x12, 0x08],
        [0x12, 0x10],
        [0x13, 0x10],
        [0x11, 0x90],
        [0x15, 0x88],
        [0x14, 0x08],
    ];
    let rounds = if cfg!(debug_assertions) { 4000 } else { 20000 };
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut frame = Vec::new();
    for config in &configs {
        let mut d = FrameDecoder::new();
        if !d.configure(config) {
            continue;
        }
        for _ in 0..rounds {
            frame.resize(1 + (next() % 600) as usize, 0);
            let kind = next() % 4;
            for b in frame.iter_mut() {
                *b = match kind {
                    0 => 0xff,
                    1 => 0x00,
                    _ => next() as u8,
                };
            }
            if kind == 3 {
                frame[0] = (if next() % 2 != 0 { 0x20 } else { 0x00 }) | (frame[0] & 0x1f);
            }
            let r = d.decode(&frame, &mut pcm);
            let count = d.frame_samples() * d.channels();
            match r {
                Err(_) => assert!(
                    pcm[..count].iter().all(|&v| v == 0.0),
                    "damaged frame not silent"
                ),
                Ok(_) => assert!(pcm[..count].iter().all(|v| v.is_finite()), "not a number"),
            }
            if next() % 97 == 0 {
                d.reset();
            }
        }
    }
}

// --------------------------------------------------------------------------- bit reader

#[test]
fn bit_reader_reads_msb_first_and_marks_overrun() {
    let data = [0b1010_1100u8, 0xff, 0x01];
    let mut b = BitReader::new(&data);
    assert_eq!(b.read(1), 1);
    assert_eq!(b.read(3), 0b010);
    assert_eq!(b.read(8), 0b1100_1111);
    assert_eq!(b.position(), 12);
    assert_eq!(b.left(), 12);
    b.align();
    assert_eq!(b.position(), 16);
    assert_eq!(b.read(8), 1);
    assert!(!b.overrun());
    assert_eq!(b.read(5), 0, "past the end reads zeros");
    assert!(b.overrun());
    assert_eq!(b.position(), 29, "the position keeps counting");
    let mut c = BitReader::new(&data);
    assert_eq!(c.read(24), 0xacff01);
    let mut s = BitReader::new(&data);
    s.skip(24);
    assert!(!s.overrun());
    s.skip(1);
    assert!(s.overrun());
    let mut big = BitReader::new(&data);
    big.skip(usize::MAX);
    assert!(big.overrun());
    assert_eq!(BitReader::new(&[0xff; 4]).read(32), u32::MAX);
}

// ------------------------------------------------------------------------- Huffman codes

#[test]
fn every_codeword_of_every_code_decodes_to_its_row() {
    let codes: [&'static [HuffRow]; 32] = [
        &HCB1,
        &HCB2,
        &HCB3,
        &HCB4,
        &HCB5,
        &HCB6,
        &HCB7,
        &HCB8,
        &HCB9,
        &HCB10,
        &HCB11,
        &HCB_SF,
        &SBR_T_HUFFMAN_ENV_1_5DB,
        &SBR_F_HUFFMAN_ENV_1_5DB,
        &SBR_T_HUFFMAN_ENV_BAL_1_5DB,
        &SBR_F_HUFFMAN_ENV_BAL_1_5DB,
        &SBR_T_HUFFMAN_ENV_3_0DB,
        &SBR_F_HUFFMAN_ENV_3_0DB,
        &SBR_T_HUFFMAN_ENV_BAL_3_0DB,
        &SBR_F_HUFFMAN_ENV_BAL_3_0DB,
        &SBR_T_HUFFMAN_NOISE_3_0DB,
        &SBR_T_HUFFMAN_NOISE_BAL_3_0DB,
        &PS_F_HUFF_IID_DEF,
        &PS_T_HUFF_IID_DEF,
        &PS_F_HUFF_IID_FINE,
        &PS_T_HUFF_IID_FINE,
        &PS_F_HUFF_ICC,
        &PS_T_HUFF_ICC,
        &PS_F_HUFF_IPD,
        &PS_T_HUFF_IPD,
        &PS_F_HUFF_OPD,
        &PS_T_HUFF_OPD,
    ];
    for (c, rows) in codes.iter().enumerate() {
        let table = HuffTable::new(rows);
        // All codewords back to back; each must come out in turn.
        let mut w = BitWriter::default();
        for r in rows.iter() {
            w.code(r);
        }
        let mut b = BitReader::new(&w.bytes);
        for (i, r) in rows.iter().enumerate() {
            let v = table
                .decode(&mut b)
                .unwrap_or_else(|| panic!("code {c} row {i}"));
            assert_eq!(*v, r.value, "code {c} row {i}");
        }
        assert_eq!(b.position(), w.used, "code {c}");
        // Past the end the reader gives zeros and flags the overrun; callers check the flag.
        let mut empty = BitReader::new(&[]);
        let _ = table.decode(&mut empty);
        assert!(empty.overrun());
        // Kraft sum of a complete prefix code is exactly one.
        let kraft: f64 = rows.iter().map(|r| 0.5f64.powi(r.length as i32)).sum();
        assert!((kraft - 1.0).abs() < 1e-12, "code {c}: Kraft sum {kraft}");
    }
}

/// Writes one codeword of spectral book `book` for `values` (2 or 4 of them) with its sign bits
/// and escapes.
pub(crate) fn put_spectral(w: &mut BitWriter, book: usize, values: &[i32]) {
    let unsigned = book == 3 || book == 4 || book >= 7;
    let key: Vec<i32> = values
        .iter()
        .map(|&v| {
            let m = if unsigned { v.abs() } else { v };
            if book == 11 && m >= 16 {
                16
            } else {
                m
            }
        })
        .collect();
    let row = SPECTRAL[book - 1]
        .iter()
        .find(|r| {
            r.value[..key.len()]
                .iter()
                .map(|&x| x as i32)
                .eq(key.iter().copied())
        })
        .expect("row");
    w.code(row);
    if unsigned {
        for &v in values {
            if v != 0 {
                w.put((v < 0) as u32, 1);
            }
        }
    }
    if book == 11 {
        for &v in values {
            let m = v.unsigned_abs();
            if m < 16 {
                continue;
            }
            let n = 31 - m.leading_zeros() - 4;
            for _ in 0..n {
                w.put(1, 1);
            }
            w.put(0, 1);
            w.put(m - (1 << (n + 4)), n + 4);
        }
    }
}

#[test]
fn spectral_books_read_values_signs_and_escapes() {
    let ics0 = long_ics(1); // band 0 at 44.1 kHz: four coefficients
    let escapes = [16, 17, 31, 32, 100, 1000, 8191];
    let mut quantised = [0i32; FRAME];
    let mut checked = 0;
    for book in 1..=11usize {
        let mut ics = ics0;
        ics.book[0][0] = book as u8;
        let unsigned = book == 3 || book == 4 || book >= 7;
        let dims = if book < 5 { 4 } else { 2 };
        for (i, row) in SPECTRAL[book - 1].iter().enumerate() {
            // The row's values, negative in turn where the book is unsigned, escapes widened.
            let mut values: Vec<i32> = row.value[..dims].iter().map(|&x| x as i32).collect();
            for (j, v) in values.iter_mut().enumerate() {
                if book == 11 && *v == 16 {
                    *v = escapes[(i + j) % escapes.len()];
                }
                if unsigned && (i + j) % 2 == 1 {
                    *v = -*v;
                }
            }
            let mut w = BitWriter::default();
            let mut want = [0i32; 4];
            if dims == 4 {
                put_spectral(&mut w, book, &values);
                want.copy_from_slice(&values);
            } else {
                // Two pairs fill the band: the row, then (for unsigned books) its negation.
                let other: Vec<i32> = if unsigned {
                    values.iter().map(|v| -v).collect()
                } else {
                    values.clone()
                };
                put_spectral(&mut w, book, &values);
                put_spectral(&mut w, book, &other);
                want[..2].copy_from_slice(&values);
                want[2..].copy_from_slice(&other);
            }
            let mut b = BitReader::new(&w.bytes);
            assert!(
                read_spectrum(&mut b, &ics, &mut quantised),
                "book {book} row {i}"
            );
            assert_eq!(&quantised[..4], &want, "book {book} row {i}");
            assert!(quantised[4..].iter().all(|&q| q == 0));
            assert_eq!(b.position(), w.used, "book {book} row {i}");
            checked += 1;
        }
    }
    assert_eq!(checked, 81 * 6 + 64 * 2 + 169 * 2 + 289);
    // An escape with more than eight leading ones is damage.
    let mut ics = ics0;
    ics.book[0][0] = 11;
    let mut w = BitWriter::default();
    w.code(
        HCB11
            .iter()
            .find(|r| r.value[0] == 16 && r.value[1] == 0)
            .unwrap(),
    );
    w.put(0, 1);
    for _ in 0..9 {
        w.put(1, 1);
    }
    w.put(0, 32);
    assert!(!read_spectrum(
        &mut BitReader::new(&w.bytes),
        &ics,
        &mut quantised
    ));
}

// ---------------------------------------------------------------- sections, scalefactors

#[test]
fn sections_use_escaped_lengths_and_refuse_bad_ones() {
    let mut ics = long_ics(40);
    let mut w = BitWriter::default();
    w.put(1, 4);
    w.put(31, 5);
    w.put(5, 5); // 36 bands of book 1
    w.put(13, 4);
    w.put(4, 5); // then 4 of noise
    assert!(read_sections(&mut BitReader::new(&w.bytes), &mut ics));
    assert!(ics.book[0][..36].iter().all(|&b| b == 1));
    assert!(ics.book[0][36..40].iter().all(|&b| b == 13));
    for bad in [
        vec![(12u32, 4u32), (31, 5), (9, 5)], // reserved book
        vec![(1, 4), (0, 5)],                 // empty section
        vec![(1, 4), (31, 5), (10, 5)],       // runs past max_sfb
    ] {
        let mut w = BitWriter::default();
        for (v, n) in bad {
            w.put(v, n);
        }
        let mut ics = long_ics(40);
        assert!(!read_sections(&mut BitReader::new(&w.bytes), &mut ics));
    }
}

#[test]
fn scalefactors_noise_and_intensity_positions_are_differential() {
    let mut ics = long_ics(6);
    ics.global_gain = 100;
    ics.book[0][..6].copy_from_slice(&[1, 1, 13, 15, 0, 13]);
    let mut w = BitWriter::default();
    w.code(sf_row(5));
    w.code(sf_row(-3));
    w.put(256 + 10, 9); // the first noise level: absolute, against global gain - 90
    w.code(sf_row(2)); // intensity position
    w.code(sf_row(-7)); // the next noise level: a delta
    let mut b = BitReader::new(&w.bytes);
    assert!(read_scalefactors(&mut b, &mut ics));
    assert_eq!(&ics.scalefactor[0][..6], &[105, 102, 20, 2, 0, 13]);
    assert_eq!(b.position(), w.used);
    // A gain that leaves 0..=255 is damage.
    let mut ics = long_ics(1);
    ics.global_gain = 250;
    ics.book[0][0] = 1;
    let mut w = BitWriter::default();
    w.code(sf_row(10));
    assert!(!read_scalefactors(&mut BitReader::new(&w.bytes), &mut ics));
}

// ------------------------------------------------------------------------------------ TNS

#[test]
fn tns_coefficients_are_dequantised_as_the_standard_says() {
    let mut ics = long_ics(10);
    let mut w = BitWriter::default();
    w.put(1, 2); // one filter
    w.put(1, 1); // 4-bit resolution
    w.put(10, 6); // ten bands
    w.put(2, 5); // order 2
    w.put(1, 1); // downwards
    w.put(0, 1); // not compressed
    w.put(3, 4);
    w.put(0b1000, 4); // -8
    assert!(read_tns(&mut BitReader::new(&w.bytes), &mut ics));
    assert_eq!(ics.tns.filters[0], 1);
    assert_eq!(ics.tns.length[0][0], 10);
    assert_eq!(ics.tns.order[0][0], 2);
    assert_eq!(ics.tns.direction[0][0], 1);
    let c = ics.tns.coefficient[0][0];
    assert_eq!(c[0], (3.0 / (7.5 / (PI / 2.0))).sin() as f32);
    assert_eq!(c[1], (-8.0 / (8.5 / (PI / 2.0))).sin() as f32);
    // Order above 12 is damage.
    let mut w = BitWriter::default();
    w.put(1, 2);
    w.put(1, 1);
    w.put(10, 6);
    w.put(13, 5);
    assert!(!read_tns(&mut BitReader::new(&w.bytes), &mut long_ics(10)));
}

#[test]
fn tns_is_an_all_pole_filter_over_its_bands() {
    for direction in [0, 1] {
        let mut c = Channel::new();
        c.ics = long_ics(10); // 40 coefficients at 44.1 kHz
        c.ics.tns_present = true;
        c.ics.tns.filters[0] = 1;
        c.ics.tns.length[0][0] = c.ics.swb_count;
        c.ics.tns.order[0][0] = 1;
        c.ics.tns.direction[0][0] = direction;
        c.ics.tns.coefficient[0][0][0] = 0.5;
        let start = if direction == 0 { 0 } else { 39 };
        c.coefficient[start] = 1.0;
        c.coefficient[100] = 3.0; // outside the filter's bands
        apply_tns(&mut c, 4);
        for k in 0..40usize {
            let at = if direction == 0 { k } else { 39 - k };
            let want = (-0.5f32).powi(k as i32);
            assert!(
                (c.coefficient[at] - want).abs() < 1e-7,
                "k {k}: {}",
                c.coefficient[at]
            );
        }
        assert_eq!(c.coefficient[100], 3.0);
        assert!(c.coefficient[40..100].iter().all(|&v| v == 0.0));
    }
}

// ------------------------------------------------------------------- PNS, M/S, intensity

#[test]
fn noise_is_a_fixed_lcg_shared_by_the_stream() {
    let mut seed = 0x1f2e3d4cu32;
    let mut s = seed;
    for _ in 0..1000 {
        let want = s.wrapping_mul(1664525).wrapping_add(1013904223);
        assert_eq!(next_noise(&mut seed), want);
        s = want;
    }
    // Two fresh decoders give the same noise, bit for bit.
    let frame = noise_frame(256 + 30);
    let mut a = configured(&MONO44);
    let mut b = configured(&MONO44);
    let mut pa = vec![0.0f32; MAX_OUTPUT];
    let mut pb = vec![0.0f32; MAX_OUTPUT];
    for _ in 0..3 {
        a.decode(&frame, &mut pa).unwrap();
        b.decode(&frame, &mut pb).unwrap();
        assert_eq!(pa[..1024], pb[..1024]);
    }
    assert_eq!(a.noise_seed, b.noise_seed);
    // reset() forgets the signal, not the noise generator (as the phone's decoder): after it,
    // the same frame gives other noise of the same level.
    let mut fresh = configured(&MONO44);
    let mut first = vec![0.0f32; MAX_OUTPUT];
    fresh.decode(&frame, &mut first).unwrap();
    a.reset();
    a.decode(&frame, &mut pa).unwrap();
    assert_ne!(pa[..1024], first[..1024]);
    let ratio = rms(&pa, 1024, 1, 0) / rms(&first, 1024, 1, 0);
    assert!((ratio - 1.0).abs() < 0.2, "ratio {ratio}");
}

fn stereo_pair(book_left: u8, book_right: u8) -> (Channel, Channel) {
    let mut l = Channel::new();
    let mut r = Channel::new();
    l.ics = long_ics(2);
    r.ics = long_ics(2);
    l.ics.book[0][..2].copy_from_slice(&[book_left; 2]);
    r.ics.book[0][..2].copy_from_slice(&[book_right; 2]);
    for k in 0..8 {
        l.coefficient[k] = 1.0 + k as f32;
        r.coefficient[k] = 0.25 * k as f32;
    }
    (l, r)
}

#[test]
fn mid_side_is_sum_and_difference_where_flagged() {
    let mut ms = vec![0u8; 8 * MAX_SFB];
    ms[0] = 1; // band 0 only
    let (mut l, mut r) = stereo_pair(1, 1);
    apply_stereo(&mut l, &mut r, 1, &ms);
    for k in 0..4 {
        let (m, s) = (1.0 + k as f32, 0.25 * k as f32);
        assert_eq!((l.coefficient[k], r.coefficient[k]), (m + s, m - s));
    }
    for k in 4..8 {
        assert_eq!(
            (l.coefficient[k], r.coefficient[k]),
            (1.0 + k as f32, 0.25 * k as f32)
        );
    }
    let all = vec![1u8; 8 * MAX_SFB];
    let (mut l, mut r) = stereo_pair(1, 1);
    apply_stereo(&mut l, &mut r, 2, &all);
    assert_eq!(l.coefficient[7], 8.0 + 1.75);
    // Not for noise bands.
    let (mut l, mut r) = stereo_pair(13, 13);
    apply_stereo(&mut l, &mut r, 2, &all);
    assert_eq!(l.coefficient[7], 8.0);
}

#[test]
fn intensity_scales_the_left_channel_by_its_position_and_sign() {
    let none = vec![0u8; 8 * MAX_SFB];
    let mut flagged = vec![0u8; 8 * MAX_SFB];
    flagged[0] = 1;
    flagged[1] = 1;
    for (book, ms_present, ms, sign) in [
        (15u8, 0, &none, 1.0f32),
        (14, 0, &none, -1.0),
        (15, 1, &flagged, -1.0), // a mid/side flag inverts the phase
        (14, 1, &flagged, 1.0),
    ] {
        let (mut l, mut r) = stereo_pair(1, book);
        r.ics.scalefactor[0][0] = 4;
        r.ics.scalefactor[0][1] = -8;
        apply_stereo(&mut l, &mut r, ms_present, ms);
        for k in 0..8 {
            let scale = if k < 4 { 0.5f32 } else { 4.0 };
            assert_eq!(
                r.coefficient[k],
                l.coefficient[k] * scale * sign,
                "book {book} k {k}"
            );
        }
    }
}

// ------------------------------------------------------------- transform and filterbank

#[test]
fn imdct_matches_its_definition() {
    for half in [FRAME, SHORT] {
        let mut m = Imdct::new(half);
        let mut seed = 7u32;
        let input: Vec<f32> = (0..half)
            .map(|_| (next_noise(&mut seed) as i32 as f64 / 2147483648.0) as f32)
            .collect();
        let mut out = vec![0.0f32; 2 * half];
        let scale = 2.0f32 / (2 * half) as f32;
        m.run(&input, &mut out, scale);
        let mut worst = 0.0f64;
        let mut peak = 0.0f64;
        for (n, &o) in out.iter().enumerate() {
            let mut sum = 0.0f64;
            for (k, &x) in input.iter().enumerate() {
                let angle =
                    PI / half as f64 * (n as f64 + 0.5 + half as f64 / 2.0) * (k as f64 + 0.5);
                sum += x as f64 * angle.cos();
            }
            let want = sum * scale as f64;
            worst = worst.max((o as f64 - want).abs());
            peak = peak.max(want.abs());
        }
        assert!(
            worst < 1e-5 * peak,
            "half {half}: error {worst}, peak {peak}"
        );
    }
}

/// The window an encoder uses for a long frame of sequence `seq` with shapes `before`/`now`
/// (the decoder's own tables), over 2048 samples.
fn analysis_window(seq: i32, before: i32, now: i32) -> Vec<f64> {
    let t = tables();
    let long = |s: i32| if s != 0 { &t.kbd_long } else { &t.sine_long };
    let short = |s: i32| if s != 0 { &t.kbd_short } else { &t.sine_short };
    let flat = (FRAME - SHORT) / 2;
    let mut w = vec![0.0f64; 2 * FRAME];
    for n in 0..FRAME {
        w[n] = if seq == LONG_STOP {
            if n < flat {
                0.0
            } else if n < flat + SHORT {
                short(before)[n - flat] as f64
            } else {
                1.0
            }
        } else {
            long(before)[n] as f64
        };
        w[FRAME + n] = if seq == LONG_START {
            if n < flat {
                1.0
            } else if n < flat + SHORT {
                short(now)[SHORT - 1 - (n - flat)] as f64
            } else {
                0.0
            }
        } else {
            long(now)[FRAME - 1 - n] as f64
        };
    }
    w
}

fn forward_mdct(x: &[f64], half: usize) -> Vec<f32> {
    (0..half)
        .map(|k| {
            let mut sum = 0.0f64;
            for (n, &v) in x.iter().enumerate() {
                let angle =
                    PI / half as f64 * (n as f64 + 0.5 + half as f64 / 2.0) * (k as f64 + 0.5);
                sum += v * angle.cos();
            }
            // The encoder's MDCT of the standard: X[k] = 2 sum z[n] cos(...).
            (2.0 * sum) as f32
        })
        .collect()
}

#[test]
fn every_window_shape_and_sequence_transition_reconstructs_the_signal() {
    // Frames with every legal transition and every shape change between them; the decoder's
    // overlap-add must give the encoder's input back (time-domain alias cancellation).
    let plan: [(i32, i32); 13] = [
        (ONLY_LONG, 0),
        (ONLY_LONG, 1),
        (LONG_START, 0),
        (EIGHT_SHORT, 1),
        (EIGHT_SHORT, 0),
        (LONG_STOP, 1),
        (LONG_START, 1),
        (EIGHT_SHORT, 1),
        (LONG_STOP, 0),
        (ONLY_LONG, 0),
        (LONG_START, 0),
        (LONG_STOP, 0),
        (ONLY_LONG, 1),
    ];
    let mut seed = 3u32;
    let x: Vec<f64> = (0..(plan.len() + 1) * FRAME)
        .map(|n| {
            let noise = next_noise(&mut seed) as i32 as f64 / 2147483648.0;
            0.3 * (n as f64 * 0.013).sin() + 0.2 * noise
        })
        .collect();
    let t = tables();
    let mut c = Channel::new();
    let mut long = Imdct::new(FRAME);
    let mut short = Imdct::new(SHORT);
    let mut work = [0.0f32; 2 * FRAME];
    let mut block = [0.0f32; 2 * SHORT];
    let mut previous = 0;
    let mut worst = 0.0f64;
    let flat = (FRAME - SHORT) / 2;
    for (i, &(seq, shape)) in plan.iter().enumerate() {
        let span = &x[i * FRAME..i * FRAME + 2 * FRAME];
        c.coefficient = [0.0; FRAME];
        if seq == EIGHT_SHORT {
            for w in 0..8 {
                let off = flat + w * SHORT;
                let rising = if w == 0 { previous } else { shape };
                let rs = if rising != 0 {
                    &t.kbd_short
                } else {
                    &t.sine_short
                };
                let fs = if shape != 0 {
                    &t.kbd_short
                } else {
                    &t.sine_short
                };
                let seg: Vec<f64> = (0..2 * SHORT)
                    .map(|n| {
                        let win = if n < SHORT {
                            rs[n]
                        } else {
                            fs[2 * SHORT - 1 - n]
                        } as f64;
                        span[off + n] * win * 32768.0
                    })
                    .collect();
                c.coefficient[w * SHORT..(w + 1) * SHORT]
                    .copy_from_slice(&forward_mdct(&seg, SHORT));
            }
        } else {
            let win = analysis_window(seq, previous, shape);
            let seg: Vec<f64> = (0..2 * FRAME).map(|n| span[n] * win[n] * 32768.0).collect();
            c.coefficient.copy_from_slice(&forward_mdct(&seg, FRAME));
        }
        c.ics.sequence = seq;
        c.ics.shape = shape;
        synthesise(&mut c, &mut long, &mut short, &mut work, &mut block);
        previous = shape;
        if i == 0 {
            continue; // the first half has no overlap partner
        }
        for n in 0..FRAME {
            worst = worst.max((c.time[n] as f64 - x[i * FRAME + n]).abs());
        }
    }
    assert!(worst < 2e-5, "reconstruction error {worst}");
}

// --------------------------------------------------------------------------- SBR QMF bank

#[test]
fn qmf_analysis_then_synthesis_doubles_the_rate_of_a_low_band_signal() {
    // 32-band analysis at the core rate, the bands into the lower half of a 64-band synthesis:
    // the same signal at twice the rate, after the bank's delay.
    let mut ah = [0.0f32; ANALYSIS_TAPS];
    let mut sh = SynthesisHistory::new();
    let f = 0.031; // cycles per input sample
    let amp = 0.5;
    let mut out = Vec::new();
    for s in 0..200 {
        let input: Vec<f32> = (0..32)
            .map(|n| (amp * (2.0 * PI * f * (s * 32 + n) as f64).sin()) as f32)
            .collect();
        ah.copy_within(..ANALYSIS_TAPS - 32, 32);
        for (to, x) in ah[..32].iter_mut().rev().zip(input) {
            *to = x * 32768.0;
        }
        let mut bands = Row::ZERO;
        analyse_slots(&ah, 0, 32, std::slice::from_mut(&mut bands));
        let mut full = Row::ZERO;
        full.re[..32].copy_from_slice(&bands.re);
        full.im[..32].copy_from_slice(&bands.im);
        let mut o = [0.0f32; 64];
        synthesise_slots(&mut sh, std::slice::from_ref(&full), &mut o);
        out.extend_from_slice(&o);
    }
    let part = &out[20 * 64..];
    let w = 2.0 * PI * f / 2.0;
    let (mut ss, mut sc) = (0.0f64, 0.0f64);
    for (n, &v) in part.iter().enumerate() {
        ss += v as f64 * (w * n as f64).sin();
        sc += v as f64 * (w * n as f64).cos();
    }
    let (a, b) = (2.0 * ss / part.len() as f64, 2.0 * sc / part.len() as f64);
    let fitted = (a * a + b * b).sqrt();
    let mut residual = 0.0f64;
    for (n, &v) in part.iter().enumerate() {
        let r = v as f64 - a * (w * n as f64).sin() - b * (w * n as f64).cos();
        residual += r * r;
    }
    let residual = (residual / part.len() as f64).sqrt();
    assert!((fitted / amp - 1.0).abs() < 0.01, "amplitude {fitted}");
    assert!(residual < 1e-3 * amp, "residual {residual}");
}

// ------------------------------------------------------------------- parametric stereo

#[test]
fn ps_parameters_move_between_band_counts() {
    let mut v = [0i8; crate::ps::MAX_BANDS];
    for (b, x) in v.iter_mut().enumerate().take(10) {
        *x = b as i8 - 3;
    }
    crate::ps::remap(&mut v, 10, 20);
    for (b, &x) in v.iter().enumerate().take(20) {
        assert_eq!(x, (b / 2) as i8 - 3);
    }
    crate::ps::remap(&mut v, 20, 10);
    for (b, &x) in v.iter().enumerate().take(10) {
        assert_eq!(x, b as i8 - 3);
    }
    let mut flat = [5i8; crate::ps::MAX_BANDS];
    crate::ps::remap(&mut flat, 20, 34);
    assert!(flat.iter().all(|&x| x == 5));
    crate::ps::remap(&mut flat, 34, 20);
    assert!(flat[..20].iter().all(|&x| x == 5));
}

#[test]
fn ps_of_silence_is_silence() {
    let mut ps = crate::ps::ParametricStereo::new();
    let mut mono = [Row::ZERO; 32];
    let ahead = [Row::ZERO; 6];
    let mut right = [Row::ZERO; 32];
    ps.process(&mut mono, &ahead, &mut right);
    assert!(mono
        .iter()
        .chain(right.iter())
        .flat_map(|row| row.re.iter().chain(&row.im))
        .all(|&x| x == 0.0));
}

#[test]
fn sbr_configurations_double_the_rate_and_make_stereo() {
    // HE-AAC (explicit, hierarchical): a mono 22.05 kHz core with SBR to 44.1 kHz.
    let d = configured(&[0x2b, 0x8a, 0x08, 0x00]);
    assert!(d.doubled_rate() && d.format_known());
    assert_eq!(
        (d.sample_rate(), d.channels(), d.frame_samples()),
        (44100, 2, 2048)
    );
    // Implicit signalling: the format is settled by the first frame.
    let lc = configured(&[0x13, 0x88]);
    assert!(!lc.format_known());
    // An LC stream above 24 kHz cannot carry implicit SBR.
    assert!(configured(&MONO44).format_known());
}

// ------------------------------------------------------------------------------------ ADTS

pub(crate) fn adts_frame(payload: &[u8], blocks: u8, protected: bool) -> Vec<u8> {
    let header = if protected {
        9 + 2 * (blocks as usize - 1)
    } else {
        7
    };
    let len = header + payload.len();
    let mut h = vec![
        0xff,
        0xf0 | if protected { 0 } else { 1 },
        (1 << 6) | (4 << 2), // LC, 44.1 kHz
        (1 << 6) | ((len >> 11) & 3) as u8,
        (len >> 3) as u8,
        (((len & 7) << 5) | 0x1f) as u8,
        0xfc | (blocks - 1),
    ];
    h.resize(header, 0);
    h.extend_from_slice(payload);
    h
}

#[test]
fn adts_header_and_config() {
    let f = adts_frame(&[0u8; 20], 1, false);
    let h = AdtsHeader::parse(&f).unwrap();
    assert_eq!(
        (h.profile, h.rate_index, h.channel_configuration),
        (1, 4, 1)
    );
    assert_eq!(h.frame_length, 27);
    assert_eq!(h.audio_specific_config(), MONO44);
    assert!(AdtsHeader::parse(&f[1..]).is_none());
    let mut bad = f.clone();
    bad[1] |= 0x02; // layer != 0
    assert!(AdtsHeader::parse(&bad).is_none());
    let p = AdtsHeader::parse(&adts_frame(&[0u8; 20], 2, true)).unwrap();
    assert_eq!(
        (p.header_length(), p.blocks, p.protection_absent),
        (11, 2, false)
    );
    assert_eq!(
        id3v2_len(b"ID3\x04\x00\x00\x00\x00\x01\x02"),
        Some(10 + 130)
    );
    assert_eq!(id3v2_len(b"ID3\x04\x00\x10\x00\x00\x00\x00"), Some(20));
    assert_eq!(id3v2_len(b"ID3\x04\x00\x00\x80\x00\x00\x00"), None);
}

fn adts_file(frames: usize) -> (Vec<u8>, Vec<u8>) {
    let payload = noise_frame(256 + 30);
    let mut file = Vec::new();
    file.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x14");
    file.extend_from_slice(&[0u8; 20]);
    file.extend_from_slice(&[0x12, 0xff, 0xf1, 0x00, 0x55]); // junk with a false sync
    for _ in 0..frames {
        file.extend_from_slice(&adts_frame(&payload, 1, false));
    }
    (file, payload)
}

#[test]
fn adts_scan_skips_tags_and_junk_and_drops_a_cut_frame() {
    let (mut file, payload) = adts_file(10);
    let frame = adts_frame(&payload, 1, false);
    // Junk between frames, then a frame cut short by the end of the file.
    let mid = file.len() - 3 * frame.len();
    file.splice(mid..mid, [0xffu8, 0xf1, 0x50, 0x80, 0x00, 0x1f, 0xfc, 0x11]);
    file.extend_from_slice(&frame[..frame.len() - 2]);
    let index = AdtsIndex::scan(&mut Cursor::new(&file)).unwrap().unwrap();
    assert_eq!(index.frames.len(), 10);
    assert_eq!(index.frames[0].offset, 35);
    assert_eq!(index.skipped, 8);
    assert!(AdtsIndex::scan(&mut Cursor::new(vec![0u8; 5000]))
        .unwrap()
        .is_none());
    assert!(AdtsIndex::scan(&mut Cursor::new(Vec::new()))
        .unwrap()
        .is_none());
}

#[test]
fn adts_reader_counts_frames_and_keeps_a_damaged_one_as_silence() {
    let (mut file, payload) = adts_file(12);
    // Damage the payload of frame 6: a reserved section book makes it unreadable.
    let start = 35 + 6 * (7 + payload.len()) + 7;
    file[start + 2] = 0xff;
    file[start + 3] = 0xff;
    let mut r = crate::reader_from(Cursor::new(file)).unwrap();
    assert_eq!(
        (r.sample_rate(), r.channels(), r.frame_samples()),
        (44100, 1, 1024)
    );
    assert_eq!(r.total_frames(), 12 * 1024);
    let mut buf = Vec::new();
    let mut at = 0;
    while let Some(b) = r.read_block(&mut buf).unwrap() {
        assert_eq!(b.start, at);
        let silent = buf.iter().all(|&v| v == 0.0);
        assert_eq!(silent, b.start == 6 * 1024, "block at {}", b.start);
        at += b.frames as u64;
    }
    assert_eq!(at, 12 * 1024);
    assert_eq!(r.damaged_packets(), 1);
    assert_eq!(r.seek_frame(5000).unwrap(), 5000);
    let b = r.read_block(&mut buf).unwrap().unwrap();
    assert_eq!((b.start, b.frames), (5000, 5 * 1024 - 5000));
    assert_eq!(r.seek_frame(1 << 40).unwrap(), 12 * 1024);
    assert!(r.read_block(&mut buf).unwrap().is_none());
}

#[test]
fn adts_frames_with_several_blocks_and_crc_decode_every_block() {
    let payload = noise_frame(256 + 30);
    let mut two = payload.clone();
    two.extend_from_slice(&[0, 0]); // the CRC after the first block of a protected frame
    two.extend_from_slice(&payload);
    let mut file = Vec::new();
    for _ in 0..4 {
        file.extend_from_slice(&adts_frame(&two, 2, true));
    }
    let mut r = crate::reader_from(Cursor::new(file)).unwrap();
    assert_eq!(r.total_frames(), 8 * 1024);
    let mut buf = Vec::new();
    let mut n = 0;
    while let Some(b) = r.read_block(&mut buf).unwrap() {
        assert_eq!(b.frames, 2048);
        let a = rms(&buf, 1024, 1, 0);
        let c = rms(&buf[1024..], 1024, 1, 0);
        // Both blocks hold noise of the same level (the very first fades in from silence).
        assert!(a > 1e-6 && c > 1e-6, "{a} {c}");
        if n > 0 {
            assert!((c / a - 1.0).abs() < 0.3, "{a} {c}");
        }
        n += 1;
    }
    assert_eq!(n, 4);
    assert_eq!(r.damaged_packets(), 0);
}

#[test]
fn a_stream_whose_first_packets_never_decode_is_refused() {
    let mut file = Vec::new();
    for _ in 0..8 {
        file.extend_from_slice(&adts_frame(&[0xff; 40], 1, false));
    }
    let e = crate::reader_from(Cursor::new(file))
        .err()
        .expect("refused");
    assert!(
        matches!(&e, lj_core::Error::Unsupported(m) if m.contains("first 4 packets")),
        "{e}"
    );
    assert!(!crate::is_not_our_format(&e));
}

#[test]
fn damaged_packets_before_the_first_good_one_give_no_sound() {
    let payload = noise_frame(256 + 30);
    let mut file = Vec::new();
    for i in 0..9 {
        let p: &[u8] = if i < 3 { &[0xff; 40] } else { &payload };
        file.extend_from_slice(&adts_frame(p, 1, false));
    }
    let mut r = crate::reader_from(Cursor::new(file)).unwrap();
    assert_eq!(r.lead_packet(), 3);
    assert_eq!(r.total_frames(), 6 * 1024);
    let mut buf = Vec::new();
    let b = r.read_block(&mut buf).unwrap().unwrap();
    assert_eq!(b.start, 0);
    assert!(buf.iter().any(|&v| v != 0.0));
}

#[test]
fn other_content_is_not_our_format() {
    for data in [
        Vec::new(),
        b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec(),
        b"fLaC\x00\x00\x00\x22".to_vec(),
        vec![0xffu8, 0xfb, 0x90, 0x64, 0, 0, 0, 0], // an MP3 frame header
        (0..4000u32).map(|i| (i * 7919 % 251) as u8).collect(),
    ] {
        let e = crate::reader_from(Cursor::new(data))
            .err()
            .expect("not ours");
        assert!(crate::is_not_our_format(&e), "{e}");
    }
}

// ------------------------------------------------------------------- the warm-up of a seek

/// Every packet decodes and brings what it says: the writer and the decoder agree.
#[test]
fn every_packet_of_the_test_writer_is_sound() {
    let mut d = configured(&testenc::CONFIG);
    let mut out = vec![0.0; MAX_OUTPUT];
    for (n, p) in testenc::stream(12, 4, Some(6)).iter().enumerate() {
        assert_eq!(d.decode(p, &mut out), Ok(2048), "packet {n}");
        assert!(!d.sbr_waiting_for_header(), "packet {n}: its SBR data");
        assert!(!d.stereo_waiting_for_header(), "packet {n}: its stereo");
        assert!(d.parametric_stereo());
    }
    let sum = |c: usize| (0..2048).map(|i| out[2 * i + c].powi(2)).sum::<f32>();
    let (l, r) = (sum(0), sum(1));
    assert!(l > 0.0 && (l / r).max(r / l) > 4.0, "not panned: {l} {r}");
    let mut d = configured(&testenc::CONFIG);
    for (n, p) in testenc::rich_stream(60, 21, Some(10)).iter().enumerate() {
        assert_eq!(d.decode(p, &mut out), Ok(2048), "rich packet {n}");
        assert!(!d.sbr_waiting_for_header(), "rich packet {n}: its SBR data");
        assert!(
            !d.stereo_waiting_for_header(),
            "rich packet {n}: its stereo"
        );
        assert!(out[..4096].chunks(2).any(|c| c[0] != c[1]), "mono at {n}");
        let loudest = out[..4096].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((0.01..1.0).contains(&loudest), "rich packet {n}: {loudest}");
    }
}

/// Counts the bytes read, so that a test sees how far back a seek started.
struct Counting {
    file: Cursor<Vec<u8>>,
    read: std::rc::Rc<std::cell::Cell<usize>>,
}

impl std::io::Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        self.read.set(self.read.get() + n);
        Ok(n)
    }
}

impl std::io::Seek for Counting {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

/// The first four blocks after a seek to `frame` on a fresh reader, and the bytes the seek read.
fn after_seek(file: &[u8], warmup: Option<SeekWarmup>, frame: u64) -> (Vec<f32>, usize) {
    let read = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut r = crate::reader_from(Counting {
        file: Cursor::new(file.to_vec()),
        read: read.clone(),
    })
    .unwrap();
    if let Some(w) = warmup {
        r.set_seek_warmup(w);
    }
    let before = read.get();
    assert_eq!(r.seek_frame(frame).unwrap(), frame);
    let cost = read.get() - before;
    let (mut out, mut block) = (Vec::new(), Vec::new());
    for _ in 0..4 {
        r.read_block(&mut block).unwrap().unwrap();
        out.extend_from_slice(&block);
    }
    (out, cost)
}

fn whole(file: &[u8]) -> Vec<f32> {
    let mut r = crate::reader_from(Cursor::new(file)).unwrap();
    let (mut out, mut block) = (Vec::new(), Vec::new());
    while r.read_block(&mut block).unwrap().is_some() {
        out.extend_from_slice(&block);
    }
    out
}

fn is_mono(v: &[f32]) -> bool {
    v.chunks(2).all(|c| c[0] == c[1])
}

/// The error of `got` against the start of `want`, relative to `want`'s power.
fn relative_error(got: &[f32], want: &[f32]) -> f32 {
    let e: f32 = got.iter().zip(want).map(|(a, b)| (a - b).powi(2)).sum();
    let p: f32 = want[..got.len()].iter().map(|b| b * b).sum();
    e / p
}

#[test]
fn a_full_warm_up_reaches_the_stereo_header() {
    // The SBR header every 5 packets, the stereo header every 50.
    let file = testenc::adts(&testenc::stream(240, 5, Some(50)));
    let full = whole(&file);
    for packet in [30u64, 51, 60, 99, 149, 199, 230] {
        let frame = packet * 2048 + 700;
        let truth = &full[2 * frame as usize..];
        let (frozen, _) = after_seek(&file, Some(SeekWarmup::Frozen), frame);
        let (settled, _) = after_seek(&file, Some(SeekWarmup::Full), frame);
        // Packet 199's next one brings the header, so only its first block is certain.
        let first = 2 * (2048 - 700);
        let near = packet % 50 <= 8;
        assert_eq!(is_mono(&frozen[..first]), !near, "packet {packet}");
        assert!(!is_mono(&settled[..first]), "packet {packet}");
        let e = relative_error(&settled, truth);
        assert!(e < 1e-4, "packet {packet}: {e}");
    }
}

#[test]
fn the_warm_up_is_the_frozen_one_unless_asked_for() {
    let file = testenc::adts(&testenc::stream(120, 5, Some(50)));
    for frame in [30 * 2048u64, 90 * 2048 + 11] {
        let plain = after_seek(&file, None, frame);
        assert!(plain == after_seek(&file, Some(SeekWarmup::Frozen), frame));
        assert!(plain != after_seek(&file, Some(SeekWarmup::Full), frame));
        assert!(is_mono(&plain.0));
    }
}

/// A stream with one stereo header, at its start, is not decoded from there at every seek.
#[test]
fn the_search_for_a_stereo_header_is_bounded() {
    let packets = testenc::stream(1500, 5, Some(0));
    let longest = packets.iter().map(Vec::len).max().unwrap() + 7;
    let file = testenc::adts(&packets);
    let (_, cost) = after_seek(&file, Some(SeekWarmup::Full), 1400 * 2048);
    // The doublings up to the bound: less than twice the last one.
    assert!(cost > HEADER_REACH * longest / 2, "{cost} bytes");
    assert!(cost < 2 * HEADER_REACH * longest, "{cost} bytes");
    // Within the bound the header is found.
    let near = HEADER_REACH as u64 / 2 * 2048;
    assert!(!is_mono(&after_seek(&file, Some(SeekWarmup::Full), near).0));
}

/// Without parametric stereo both warm-ups are the same, read for read and bit for bit.
#[test]
fn streams_without_parametric_stereo_seek_alike_with_both_warm_ups() {
    let he = testenc::adts(&testenc::stream(120, 20, None));
    let lc: Vec<u8> = (0..120)
        .flat_map(|i| adts_frame(&noise_frame(280 + i % 9), 1, false))
        .collect();
    for (file, unit) in [(&he, 2048u64), (&lc, 1024)] {
        for packet in [1u64, 17, 45, 99] {
            let frame = packet * unit + 5;
            let a = after_seek(file, Some(SeekWarmup::Frozen), frame);
            let b = after_seek(file, Some(SeekWarmup::Full), frame);
            assert!(a == b, "packet {packet}");
        }
    }
}

/// SBR data lost just before the target, or missing from a long stretch, is not brought back by
/// an earlier header: the seek does not decode the file from its start for it.
#[test]
fn a_seek_behind_lost_sbr_data_does_not_go_back_to_the_start() {
    let packets = testenc::stream(3000, 5, None);
    let longest = packets.iter().map(Vec::len).max().unwrap() + 7;
    // The last header before the target is in packet 2700; what came after the loss needs it.
    for (lost, target) in [(2701..2702, 2704u64), (1000..2990, 2704)] {
        let mut damaged = packets.clone();
        for p in &mut damaged[lost.clone()] {
            p.fill(0xff);
        }
        let file = testenc::adts(&damaged);
        let (_, cost) = after_seek(&file, Some(SeekWarmup::Full), target * 2048);
        assert!(cost < 40 * longest, "{lost:?}: {cost} bytes");
    }
}
