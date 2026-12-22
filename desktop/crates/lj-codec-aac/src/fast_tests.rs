// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The decoder's fast paths against the plain form of the same thing (the phone decoder's loops,
//! kept here): equal bit for bit, over odd lengths, the ends of the data and extreme values.

use std::f64::consts::PI;

use crate::bits::BitReader;
use crate::core::{
    overlap_long, read_spectrum, swb_long, swb_short, tables, Ics, EIGHT_SHORT, FRAME, SHORT,
};
use crate::huffman::HuffTable;
use crate::imdct::Imdct;
use crate::sbr::{self, Row};
use crate::tables::*;

/// xorshift64*
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 8
    }
    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// Values of every size a float has, zeros of both signs among them.
    fn float(&mut self) -> f32 {
        match self.below(16) {
            0 => 0.0,
            1 => -0.0,
            2 => f32::MIN_POSITIVE / 8.0,
            3 => -1.0e30,
            4 => 1.0e30,
            _ => (self.next() as i32 as f32) * 2.0f32.powi(self.below(60) as i32 - 50),
        }
    }
}

fn same(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x.to_bits(), y.to_bits(), "at {i}: {x} {y}");
    }
}

#[test]
fn a_field_is_its_bits_one_by_one_also_past_the_end() {
    let mut r = Rng(1);
    for length in 0..24 {
        let data = r.bytes(length);
        for _ in 0..200 {
            let (mut a, mut b) = (BitReader::new(&data), BitReader::new(&data));
            for _ in 0..12 {
                let count = r.below(33) as u32;
                let plain = (0..count).fold(0u32, |v, _| (v << 1) | b.bit());
                assert_eq!(a.read(count), plain);
                assert_eq!((a.position(), a.overrun()), (b.position(), b.overrun()));
            }
        }
    }
}

fn check_code(name: &str, rows: &'static [HuffRow], r: &mut Rng) {
    let table = HuffTable::new(rows);
    let check = |data: &[u8], skip: usize| {
        let (mut a, mut b) = (BitReader::new(data), BitReader::new(data));
        a.skip(skip);
        b.skip(skip);
        for _ in 0..8 {
            assert_eq!(table.decode(&mut a), table.walk(&mut b), "{name}");
            assert_eq!((a.position(), a.overrun()), (b.position(), b.overrun()));
        }
    };
    // Every codeword, with room after it and cut short at each length.
    for row in rows {
        let word = (row.code as u64) << (64 - row.length as u32);
        let mut data = word.to_be_bytes().to_vec();
        data.extend([0x5a; 8]);
        check(&data, 0);
        for n in 0..4 {
            check(&data[..n], 0);
        }
    }
    for _ in 0..20_000 {
        let n = r.below(24);
        let data = r.bytes(n);
        check(&data, r.below(9));
    }
}

#[test]
fn a_look_up_finds_what_the_tree_finds() {
    let mut r = Rng(2);
    let books: [&'static [HuffRow]; 11] = [
        &HCB1, &HCB2, &HCB3, &HCB4, &HCB5, &HCB6, &HCB7, &HCB8, &HCB9, &HCB10, &HCB11,
    ];
    for (i, rows) in books.into_iter().enumerate() {
        check_code(&format!("book {}", i + 1), rows, &mut r);
        // What one look at 57 bits rests on (see `read_band`), and a value in a byte.
        let most = if i == 10 { 12 } else { 16 };
        assert!(rows.iter().all(|r| r.length as u32 <= most));
        assert!(rows.iter().flat_map(|r| r.value).all(|v| v.abs() <= 16));
    }
    check_code("scalefactors", &HCB_SF, &mut r);
}

/// The spectrum one codeword and one bit at a time.
fn plain_spectrum(bits: &mut BitReader, ics: &Ics, quantised: &mut [i32; FRAME]) -> bool {
    let books: [&'static [HuffRow]; 11] = [
        &HCB1, &HCB2, &HCB3, &HCB4, &HCB5, &HCB6, &HCB7, &HCB8, &HCB9, &HCB10, &HCB11,
    ];
    quantised.fill(0);
    let mut window = 0;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            let book = ics.book[g][sfb];
            if book == 0 || book > 11 {
                continue;
            }
            let table = HuffTable::new(books[book as usize - 1]);
            let start = ics.swb[sfb] as usize;
            let width = ics.swb[sfb + 1] as usize - start;
            let step = if book < 5 { 4 } else { 2 };
            for w in 0..ics.group_length[g] as usize {
                let base = if ics.sequence == EIGHT_SHORT {
                    (window + w) * SHORT + start
                } else {
                    start
                };
                for k in (0..width).step_by(step) {
                    let Some(value) = table.walk(bits) else {
                        return false;
                    };
                    let mut v = value.map(i32::from);
                    for x in v.iter_mut().take(step) {
                        let is_unsigned = book == 3 || book == 4 || book >= 7;
                        if is_unsigned && *x != 0 && bits.bit() != 0 {
                            *x = -*x;
                        }
                    }
                    for x in v.iter_mut().take(2) {
                        if book != 11 || x.abs() != 16 {
                            continue;
                        }
                        let mut ones = 0;
                        while bits.bit() != 0 {
                            ones += 1;
                            if ones > 8 {
                                return false;
                            }
                        }
                        let rest = (0..ones + 4).fold(0, |v, _| v << 1 | bits.bit() as i32);
                        *x = x.signum() * ((1 << (ones + 4)) + rest);
                    }
                    quantised[base + k..base + k + step].copy_from_slice(&v[..step]);
                }
            }
        }
        window += ics.group_length[g] as usize;
    }
    !bits.overrun()
}

#[test]
fn the_spectrum_is_read_as_one_codeword_at_a_time_reads_it() {
    let mut r = Rng(3);
    let (mut good, mut long_escapes) = (0, 0);
    let (mut a, mut b) = ([0i32; FRAME], [0i32; FRAME]);
    for round in 0..1500 {
        let mut ics = Ics::default();
        let rate = r.below(12);
        if round % 3 == 0 {
            ics.sequence = EIGHT_SHORT;
            ics.windows = 8;
            ics.swb = swb_short(rate);
            ics.swb_count = SWB_SHORT_WINDOW_COUNT[rate] as i32;
            ics.groups = 3;
            ics.group_length = [1, 4, 3, 0, 0, 0, 0, 0];
        } else {
            ics.swb = swb_long(rate);
            ics.swb_count = SWB_LONG_WINDOW_COUNT[rate] as i32;
        }
        let bands = ics.swb_count as usize;
        assert!(ics.swb[..=bands].windows(2).all(|w| (w[1] - w[0]) % 4 == 0));
        ics.max_sfb = (1 + r.below(bands)) as i32;
        // One book in most rounds, so that the ones that end most random data do not hide the
        // rest.
        let book = r.below(12) as u8;
        for row in ics.book.iter_mut() {
            for x in row.iter_mut() {
                *x = if round % 4 == 0 {
                    r.below(16) as u8
                } else {
                    book
                };
            }
        }
        let n = match round % 5 {
            0 => r.below(40),
            1 => r.below(400),
            _ => 4000,
        };
        let mut data = r.bytes(n);
        if round % 2 == 0 {
            // Runs of ones: the longest codewords and escapes.
            for x in data.iter_mut() {
                *x |= r.next() as u8;
            }
        }
        let skip = r.below(9);
        let (mut x, mut y) = (BitReader::new(&data), BitReader::new(&data));
        x.skip(skip);
        y.skip(skip);
        let ok = read_spectrum(&mut x, &ics, &mut a);
        assert_eq!(ok, plain_spectrum(&mut y, &ics, &mut b));
        assert_eq!(a, b);
        assert_eq!((x.position(), x.overrun()), (y.position(), y.overrun()));
        good += ok as u32;
        long_escapes += a.iter().filter(|x| x.abs() >= 1024).count();
    }
    assert!(good > 300 && long_escapes > 20, "{good} {long_escapes}");
}

/// The phone's transform: bit reversal, then radix-2 stages from distance 1 on.
fn plain_imdct(input: &[f32], scale: f32) -> Vec<f32> {
    let m = input.len();
    let q = m / 2;
    let (mut re, mut im) = (vec![0.0f32; q], vec![0.0f32; q]);
    for k in 0..q {
        let angle = PI * (4 * k + 1) as f64 / (4.0 * m as f64);
        let (c, s) = (angle.cos() as f32, angle.sin() as f32);
        let (a, b) = (input[2 * k], input[m - 1 - 2 * k]);
        re[k] = a * c + b * s;
        im[k] = b * c - a * s;
    }
    let bits = q.trailing_zeros();
    for i in 0..q {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut span = 1;
    while span < q {
        for start in (0..q).step_by(2 * span) {
            for k in 0..span {
                let angle = 2.0 * PI * (k * (q / (2 * span))) as f64 / q as f64;
                let (c, s) = (angle.cos() as f32, angle.sin() as f32);
                let (a, b) = (start + k, start + k + span);
                let tr = re[b] * c + im[b] * s;
                let ti = im[b] * c - re[b] * s;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        span *= 2;
    }
    let mut dct = vec![0.0f32; m];
    for k in 0..q {
        let angle = PI * k as f64 / m as f64;
        let (c, s) = (angle.cos() as f32, angle.sin() as f32);
        dct[2 * k] = (re[k] * c + im[k] * s) * scale;
        dct[m - 1 - 2 * k] = -(im[k] * c - re[k] * s) * scale;
    }
    (0..2 * m)
        .map(|n| {
            if n < q {
                dct[n + q]
            } else if n < m + q {
                -dct[m + q - 1 - n]
            } else {
                -dct[n - m - q]
            }
        })
        .collect()
}

#[test]
fn the_transform_keeps_the_bits_of_the_textbook_one() {
    let mut r = Rng(4);
    for half in [SHORT, 256, 512, FRAME] {
        let mut t = Imdct::new(half);
        for round in 0..40 {
            let mut input = vec![0.0f32; half];
            match round {
                0 => {}
                1 => input.fill(-0.0),
                2..8 => input[r.below(half)] = r.float(),
                8 => input.fill(1.0e38),
                _ => input.fill_with(|| r.float()),
            }
            let mut out = vec![1.0f32; 2 * half];
            t.run(&input, &mut out, 2.0 / (2 * half) as f32 / 32768.0);
            let plain = plain_imdct(&input, 2.0 / (2 * half) as f32 / 32768.0);
            if round != 8 {
                same(&out, &plain);
            } else {
                // Overflow: the same places overflow (a NaN's own bits are not looked at).
                for (a, b) in out.iter().zip(&plain) {
                    assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()));
                }
            }
        }
    }
}

#[test]
fn long_frames_overlap_as_their_windowed_samples_do() {
    let mut r = Rng(8);
    let mut t = Imdct::new(FRAME);
    let mut overlap = [0.0f32; FRAME];
    let mut plain_overlap = [0.0f32; FRAME];
    for _ in 0..30 {
        let input: Vec<f32> = (0..FRAME).map(|_| r.float()).collect();
        let before: Vec<f32> = (0..FRAME).map(|_| r.float() * 1.0e-6).collect();
        let now: Vec<f32> = (0..FRAME).map(|_| r.float() * 1.0e-6).collect();
        let scale = 2.0 / (2 * FRAME) as f32 / 32768.0;
        let mut time = [1.0f32; FRAME];
        overlap_long(t.dct(&input, scale), &before, &now, &mut time, &mut overlap);
        let x = plain_imdct(&input, scale);
        let mut plain = [0.0f32; FRAME];
        for n in 0..FRAME {
            plain[n] = plain_overlap[n] + x[n] * before[n];
            plain_overlap[n] = x[FRAME + n] * now[FRAME - 1 - n];
        }
        same(&time, &plain);
        same(&overlap, &plain_overlap);
    }
}

#[test]
fn a_coefficient_gets_the_sign_of_its_number() {
    use crate::core::{reconstruct, Channel};
    let t = tables();
    let mut c = Channel::new();
    c.ics.max_sfb = 10;
    c.ics.book[0].fill(11);
    c.ics.scalefactor[0].fill(137);
    let gain = t.pow2quarter[137 - 100 + 256];
    let mut q = [0i32; FRAME];
    let some = [0, 1, -1, 2, -2, 15, -16, 8191, -8191, 0, 77, -300];
    for (x, v) in q.iter_mut().zip(some) {
        *x = v;
    }
    assert!(reconstruct(&mut c, &mut q, &mut 1, None, None));
    for (&got, v) in c.coefficient.iter().zip(some) {
        let value = t.pow43[v.unsigned_abs() as usize] * gain;
        let plain = if v < 0 { -value } else { value };
        assert_eq!(got.to_bits(), plain.to_bits());
    }
    for bad in [8192, -8192, i32::MIN] {
        q[5] = bad;
        assert!(!reconstruct(&mut c, &mut q, &mut 1, None, None));
    }
}

#[test]
fn the_filterbanks_keep_the_bits_of_their_sums_in_order() {
    let mut r = Rng(5);
    let mut plain_a = [0.0f32; 320];
    let mut fast_s = sbr::SynthesisHistory::new();
    let mut plain_s = [0.0f32; 1280];
    for slot in 0..60 {
        let input: Vec<f32> = (0..32).map(|_| r.float() * 1.0e-20).collect();
        plain_a.copy_within(0..288, 32);
        for n in 0..32 {
            plain_a[31 - n] = input[n] * 32768.0;
        }
        // All bands, and any stretch of them.
        let (from, to) = if slot < 4 {
            (0, 32)
        } else {
            (4 * r.below(9), 4 * r.below(9))
        };
        let mut bands = Row {
            re: [7.0; 32],
            im: [7.0; 32],
        };
        sbr::analyse_slots(&plain_a, from, to, std::slice::from_mut(&mut bands));
        let folded: Vec<f32> = (0..64)
            .map(|n| {
                (0..5).fold(0.0f32, |s, j| {
                    s + plain_a[n + 64 * j] * SBR_QMF_C[2 * (n + 64 * j)]
                })
            })
            .collect();
        for k in 0..32 {
            if !(from..to).contains(&k) {
                same(&[bands.re[k], bands.im[k]], &[7.0, 7.0]);
                continue;
            }
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (n, &x) in folded.iter().enumerate() {
                let angle = PI / 64.0 * (k as f64 + 0.5) * ((2 * n) as f64 - 0.5);
                re += x * (2.0 * angle.cos()) as f32;
                im += x * (2.0 * angle.sin()) as f32;
            }
            same(&[bands.re[k], bands.im[k]], &[re, im]);
        }

        // Every number of bands with sound, zeros of both signs above them.
        let used = if slot < 4 { 0 } else { r.below(65) };
        let mut full = Row {
            re: [0.0; 64],
            im: [-0.0; 64],
        };
        for k in 0..used {
            full.re[k] = r.float();
            full.im[k] = r.float();
        }
        let mut out = [1.0f32; 64];
        sbr::synthesise_slots(&mut fast_s, std::slice::from_ref(&full), &mut out);
        plain_s.copy_within(0..1152, 128);
        let mut slots = [[0.0f32; 128]; 3];
        for n in 0..128 {
            let mut sum = 0.0f32;
            for (k, (re, im)) in full.re.iter().zip(&full.im).enumerate() {
                let angle = PI / 128.0 * (k as f64 + 0.5) * (2 * n as i32 - 255) as f64;
                let (c, s) = ((angle.cos() / 64.0) as f32, (angle.sin() / 64.0) as f32);
                sum += re * c - im * s;
            }
            plain_s[n] = sum;
            slots[0][n] = sum;
        }
        // The two ways the bank may take, by what the C library gives.
        sbr::both_modulations(&full, &mut slots);
        same(&slots[1], &slots[0]);
        if sbr::factors_are_mirrored() {
            same(&slots[2], &slots[0]);
        }
        let plain: Vec<f32> = (0..64)
            .map(|k| {
                let mut sum = 0.0f32;
                for n in 0..5 {
                    sum += plain_s[256 * n + k] * SBR_QMF_C[128 * n + k];
                    sum += plain_s[256 * n + 192 + k] * SBR_QMF_C[128 * n + 64 + k];
                }
                sum * (1.0f32 / 32768.0)
            })
            .collect();
        same(&out, &plain);
    }
}

/// Where the processor has wider registers, the tests above are of the code for those.
#[test]
fn the_core_keeps_its_bits_with_four_lanes_too() {
    crate::wide::narrow(|| {
        a_field_is_its_bits_one_by_one_also_past_the_end();
        a_look_up_finds_what_the_tree_finds();
        the_spectrum_is_read_as_one_codeword_at_a_time_reads_it();
        the_transform_keeps_the_bits_of_the_textbook_one();
        long_frames_overlap_as_their_windowed_samples_do();
        a_coefficient_gets_the_sign_of_its_number();
        the_filterbanks_keep_the_bits_of_their_sums_in_order();
    });
}
