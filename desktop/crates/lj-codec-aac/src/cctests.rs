// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Coupling channel element tests (ISO/IEC 14496-3, syntax 4.4.2.1, decoding 4.6.8.3) over
//! streams written here bit by bit: no encoder at hand writes coupling channels.
//!
//! The expected output is built from what the decoder gives for streams without coupling, by
//! the straight formula: a coupling channel adds its gain times its own signal, and its own
//! signal is what the same individual_channel_stream gives as an ordinary single channel (with
//! the target's TNS filter when it is coupled before the target's TNS). The gains are computed
//! here in f64 from the gain elements: `cc_scale` ^ -value, `cc_scale` = 2^(1/8), 2^(1/4),
//! 2^(1/2) or 2 by `gain_element_scale`, and the value's lowest bit as the sign where
//! `gain_element_sign` is set (band-wise gains only).

use std::process::Command;

use crate::core::{coupling_gain, FrameDecoder, FrameError, MAX_OUTPUT};
use crate::mctests::{adts, asc, decoder};
use crate::tables::{SWB_OFFSET_1024_48, SWB_OFFSET_128_48};
use crate::tests::{put_spectral, sf_row, BitWriter};

// ------------------------------------------------------------------------------ writers

/// A global gain at which a quantised value of 50 comes out at about -30 dBFS.
const LOUD: u32 = 150;

/// One individual_channel_stream at 44.1 kHz: the escape book over `max_sfb` bands (one window
/// group for eight short windows), every scalefactor the global gain, spectral lines where
/// given.
#[derive(Clone, Debug, Default)]
struct IcsSpec {
    global_gain: u32,
    max_sfb: u32,
    shape: u32,
    /// (coefficient, quantised value); for eight short windows the coefficient is
    /// window * 128 + line.
    lines: Vec<(usize, i32)>,
    /// One TNS filter (long windows only): length in bands from the top, direction, 4-bit
    /// coefficients.
    tns: Option<(u32, bool, Vec<u32>)>,
    short: bool,
    /// The window_sequence of a long-window stream: 0 only long, 1 long start, 3 long stop.
    sequence: u32,
}

/// A TNS filter of order 2 over every band.
fn full_tns() -> Option<(u32, bool, Vec<u32>)> {
    Some((49, false, vec![6, 3]))
}

impl IcsSpec {
    fn silent() -> Self {
        IcsSpec {
            global_gain: 100,
            ..Default::default()
        }
    }

    fn lines(lines: &[(usize, i32)]) -> Self {
        let last = lines.iter().map(|l| l.0).max().unwrap_or(0);
        IcsSpec {
            global_gain: LOUD,
            max_sfb: band_count(&SWB_OFFSET_1024_48, last),
            lines: lines.to_vec(),
            ..Default::default()
        }
    }

    fn short_lines(lines: &[(usize, i32)]) -> Self {
        let last = lines.iter().map(|l| l.0 % 128).max().unwrap_or(0);
        IcsSpec {
            global_gain: LOUD,
            max_sfb: band_count(&SWB_OFFSET_128_48, last),
            lines: lines.to_vec(),
            short: true,
            ..Default::default()
        }
    }

    fn with_max_sfb(mut self, max_sfb: u32) -> Self {
        self.max_sfb = max_sfb;
        self
    }

    fn with_sequence(mut self, sequence: u32) -> Self {
        self.sequence = sequence;
        self
    }

    fn with_tns(mut self) -> Self {
        self.tns = full_tns();
        self
    }
}

/// Bands up to and including the one that holds `line`.
fn band_count(offsets: &[i16], line: usize) -> u32 {
    offsets.iter().position(|&o| o as usize > line).unwrap() as u32
}

fn put_ics(w: &mut BitWriter, s: &IcsSpec) {
    w.put(s.global_gain, 8);
    w.put(0, 1);
    let (offsets, windows): (&[i16], usize) = if s.short {
        w.put(2, 2); // EIGHT_SHORT_SEQUENCE
        w.put(s.shape, 1);
        w.put(s.max_sfb, 4);
        w.put(0x7f, 7); // one group of eight
        assert!(s.max_sfb < 7);
        if s.max_sfb > 0 {
            w.put(11, 4);
            w.put(s.max_sfb, 3);
        }
        (&SWB_OFFSET_128_48, 8)
    } else {
        w.put(s.sequence, 2);
        w.put(s.shape, 1);
        w.put(s.max_sfb, 6);
        w.put(0, 1);
        // One section over every band: a length of 31 escapes to the next five bits.
        if s.max_sfb > 0 {
            w.put(11, 4);
            let mut left = s.max_sfb;
            while left >= 31 {
                w.put(31, 5);
                left -= 31;
            }
            w.put(left, 5);
        }
        (&SWB_OFFSET_1024_48, 1)
    };
    for _ in 0..s.max_sfb {
        w.code(sf_row(0));
    }
    w.put(0, 1); // pulse
    match &s.tns {
        Some((length, direction, coef)) => {
            assert!(!s.short);
            w.put(1, 1);
            w.put(1, 2); // one filter
            w.put(1, 1); // coef_res: four-bit coefficients
            w.put(*length, 6);
            w.put(coef.len() as u32, 5);
            w.put(*direction as u32, 1);
            w.put(0, 1); // coef_compress
            for &c in coef {
                w.put(c, 4);
            }
        }
        None => w.put(0, 1),
    }
    w.put(0, 1); // gain control
    let value = |k: usize| s.lines.iter().find(|l| l.0 == k).map_or(0, |l| l.1);
    // A max_sfb past the rate's bands (a damaged stream) gets no lines there: the table ends.
    for sfb in 0..s.max_sfb as usize {
        let (a, b) = match (offsets.get(sfb), offsets.get(sfb + 1)) {
            (Some(&a), Some(&b)) if b >= a => (a as usize, b as usize),
            _ => break,
        };
        for window in 0..windows {
            for k in (a..b).step_by(2) {
                let at = window * 128 + k;
                put_spectral(w, 11, &[value(at), value(at + 1)]);
            }
        }
    }
}

fn put_sce(w: &mut BitWriter, id: u32, tag: u32, s: &IcsSpec) {
    w.put(id, 3);
    w.put(tag, 4);
    put_ics(w, s);
}

fn put_cpe(w: &mut BitWriter, tag: u32, l: &IcsSpec, r: &IcsSpec) {
    w.put(1, 3);
    w.put(tag, 4);
    w.put(0, 1); // separate windows
    put_ics(w, l);
    put_ics(w, r);
}

#[derive(Clone, Copy, Debug)]
struct Target {
    cpe: bool,
    tag: u32,
    l: bool,
    r: bool,
}

const fn sce(tag: u32) -> Target {
    Target {
        cpe: false,
        tag,
        l: false,
        r: false,
    }
}

const fn cpe(tag: u32, l: bool, r: bool) -> Target {
    Target {
        cpe: true,
        tag,
        l,
        r,
    }
}

#[derive(Clone, Debug)]
enum Gain {
    /// common_gain_element: a scalefactor-book value
    Common(i32),
    /// dpcm_gain_element per band of the coupling channel (all of the escape book here)
    Bands(Vec<i32>),
}

#[derive(Clone, Debug)]
struct Cce {
    tag: u32,
    independent: bool,
    targets: Vec<Target>,
    after_tns: bool,
    sign: bool,
    scale: u32,
    ics: IcsSpec,
    /// Gain element lists 1 and on (list 0 is not sent).
    gains: Vec<Gain>,
}

impl Cce {
    /// Into the centre (list 0) and both channels of the front pair (lists 1 and 2).
    fn new(ics: IcsSpec, gains: [Gain; 2]) -> Self {
        Cce {
            tag: 0,
            independent: false,
            targets: vec![sce(0), cpe(0, true, true)],
            after_tns: false,
            sign: false,
            scale: 0,
            ics,
            gains: gains.to_vec(),
        }
    }
}

fn gain_lists(targets: &[Target]) -> usize {
    targets
        .iter()
        .map(|t| if t.cpe && t.l && t.r { 2 } else { 1 })
        .sum()
}

fn put_cce(w: &mut BitWriter, c: &Cce) {
    w.put(2, 3); // ID_CCE
    w.put(c.tag, 4);
    w.put(c.independent as u32, 1);
    w.put(c.targets.len() as u32 - 1, 3);
    for t in &c.targets {
        w.put(t.cpe as u32, 1);
        w.put(t.tag, 4);
        if t.cpe {
            w.put(t.l as u32, 1);
            w.put(t.r as u32, 1);
        }
    }
    w.put(c.after_tns as u32, 1);
    w.put(c.sign as u32, 1);
    w.put(c.scale, 2);
    put_ics(w, &c.ics);
    assert_eq!(c.gains.len() + 1, gain_lists(&c.targets));
    for g in &c.gains {
        match g {
            Gain::Common(value) => {
                if !c.independent {
                    w.put(1, 1);
                }
                w.code(sf_row(*value));
            }
            Gain::Bands(deltas) => {
                assert!(!c.independent);
                w.put(0, 1);
                assert_eq!(deltas.len(), c.ics.max_sfb as usize);
                for &d in deltas {
                    w.code(sf_row(d));
                }
            }
        }
    }
}

/// A program_config_element: a front centre (single, tag 0), a front pair (tag 0) and the
/// coupling channels `cces` (independently switched, tag).
fn put_pce(w: &mut BitWriter, cces: &[(bool, u32)]) {
    w.put(5, 3); // ID_PCE
    w.put(0, 4);
    w.put(1, 2); // LC
    w.put(4, 4); // 44.1 kHz
    w.put(2, 4); // two front elements
    w.put(0, 4);
    w.put(0, 4);
    w.put(0, 2);
    w.put(0, 3);
    w.put(cces.len() as u32, 4);
    w.put(0, 3); // no mixdowns
    w.put(0, 1);
    w.put(0, 4);
    w.put(1, 1);
    w.put(0, 4);
    for &(independent, tag) in cces {
        w.put(independent as u32, 1);
        w.put(tag, 4);
    }
    w.align();
    w.put(0, 8); // no comment
}

/// One access unit of a centre and a front pair (tags 0) and coupling channels: channel
/// configuration 3, or with `pce` channel configuration 0 with an in-band program config
/// element that lists the coupling channels (ffmpeg's decoder takes coupling channels only so).
#[derive(Clone, Debug)]
struct Unit {
    c: IcsSpec,
    l: IcsSpec,
    r: IcsSpec,
    cces: Vec<Cce>,
    cces_first: bool,
    pce: bool,
}

impl Unit {
    fn new(c: IcsSpec, cces: Vec<Cce>) -> Self {
        Unit {
            c,
            l: IcsSpec::silent(),
            r: IcsSpec::silent(),
            cces,
            cces_first: false,
            pce: false,
        }
    }

    /// The bytes, and the bit at which the coupling channels start.
    fn write(&self) -> (Vec<u8>, usize) {
        let mut w = BitWriter::default();
        if self.pce {
            let declared: Vec<(bool, u32)> =
                self.cces.iter().map(|x| (x.independent, x.tag)).collect();
            put_pce(&mut w, &declared);
        }
        let mut at = w.bits();
        if !self.cces_first {
            put_sce(&mut w, 0, 0, &self.c);
            put_cpe(&mut w, 0, &self.l, &self.r);
            at = w.bits();
        }
        for x in &self.cces {
            put_cce(&mut w, x);
        }
        if self.cces_first {
            put_sce(&mut w, 0, 0, &self.c);
            put_cpe(&mut w, 0, &self.l, &self.r);
        }
        w.put(7, 3); // END
        w.align();
        (w.bytes, at)
    }

    fn bytes(&self) -> Vec<u8> {
        self.write().0
    }

    fn config(&self) -> Vec<u8> {
        asc(4, if self.pce { 0 } else { 3 }, false).bytes
    }
}

// ----------------------------------------------------------------------------- decoding

/// Every frame of `units`, decoded by one decoder (interleaved, three channels: front left,
/// front right, front centre).
fn decode_units(config: &[u8], units: &[Vec<u8>]) -> Vec<f32> {
    let mut d = decoder(config);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut all = Vec::new();
    for u in units {
        let n = d.decode(u, &mut pcm).expect("frame decodes");
        all.extend_from_slice(&pcm[..n * d.channels()]);
    }
    all
}

fn decode(units: &[Unit]) -> Vec<f32> {
    let bytes: Vec<Vec<u8>> = units.iter().map(Unit::bytes).collect();
    decode_units(&units[0].config(), &bytes)
}

/// `frames` copies of `unit`, decoded.
fn decode_repeated(unit: &Unit, frames: usize) -> Vec<f32> {
    decode(&vec![unit.clone(); frames])
}

const L: usize = 0;
const R: usize = 1;
const C: usize = 2;

fn channel(pcm: &[f32], ch: usize) -> Vec<f64> {
    pcm.iter().skip(ch).step_by(3).map(|&x| x as f64).collect()
}

/// The centre channel of a stream with no coupling where the centre carries `c`.
fn centre_of(c: &IcsSpec, frames: usize) -> Vec<f64> {
    channel(&decode_repeated(&Unit::new(c.clone(), vec![]), frames), C)
}

fn assert_close(got: &[f64], want: &[f64], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    let peak = want.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    let worst = got
        .iter()
        .zip(want)
        .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
    assert!(
        worst <= 1e-6 * peak.max(1e-3),
        "{what}: off by {worst:e} (peak {peak:e})"
    );
}

fn scaled(x: &[f64], g: f64) -> Vec<f64> {
    x.iter().map(|v| v * g).collect()
}

fn sum(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(x, y)| x + y).collect()
}

/// The gain a gain element value stands for, straight from 4.6.8.3: `cc_scale` ^ -value; with
/// the sign bit, the lowest bit is the sign and the rest the value.
fn want_gain(value: i32, scale: u32, signed: bool) -> f64 {
    let cc_scale = [2f64.powf(0.125), 2f64.powf(0.25), 2f64.sqrt(), 2.0][scale as usize];
    let (negative, exponent) = if signed {
        (value.rem_euclid(2) == 1, value.div_euclid(2))
    } else {
        (false, value)
    };
    let g = cc_scale.powi(-exponent);
    if negative {
        -g
    } else {
        g
    }
}

// -------------------------------------------------------------------------------- tests

#[test]
fn the_gain_element_scale_table() {
    // gain_element_scale 0..3: cc_scale 2^(1/8), 2^(1/4), 2^(1/2), 2 (one step down in gain per
    // value step), and the decoder's gain against the straight formula over the value range.
    let cc_scale = [
        1.0905077326652577f64,
        1.189207115002721,
        std::f64::consts::SQRT_2,
        2.0,
    ];
    for scale in 0..4u32 {
        assert!((coupling_gain(-1, scale, false) as f64 - cc_scale[scale as usize]).abs() < 1e-6);
        for value in -60..=60 {
            for signed in [false, true] {
                let want = want_gain(value, scale, signed);
                let got = coupling_gain(value, scale, signed) as f64;
                assert!(
                    (got - want).abs() <= 1e-6 * want.abs(),
                    "scale {scale} value {value} signed {signed}: {got} vs {want}"
                );
            }
        }
    }
    // The sign: value 5 with the sign bit is -(cc_scale ^ -2).
    assert_eq!(coupling_gain(5, 3, true), -0.25);
    assert_eq!(coupling_gain(4, 3, true), 0.25);
    assert_eq!(coupling_gain(-3, 3, true), -4.0);
}

#[test]
fn common_and_band_wise_gains_with_every_scale_and_sign() {
    // The coupling channel has one line in each of bands 0, 1 and 2. List 0 (the centre) is 1;
    // list 1 (left) is band-wise, its DPCM values summed band by band; list 2 (right) common.
    let line = [1usize, 5, 9];
    let parts: Vec<Vec<f64>> = line
        .iter()
        .map(|&k| centre_of(&IcsSpec::lines(&[(k, 50)]).with_max_sfb(3), 3))
        .collect();
    let all = IcsSpec::lines(&[(1, 50), (5, 50), (9, 50)]);
    for scale in 0..4 {
        for sign in [false, true] {
            for (deltas, common) in [([3, 2, -3], 5), ([2, 1, 2], -3), ([0, 0, 0], 0)] {
                let mut cce = Cce::new(
                    all.clone(),
                    [Gain::Bands(deltas.to_vec()), Gain::Common(common)],
                );
                cce.scale = scale;
                cce.sign = sign;
                let pcm = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce]), 3);
                let what = format!("scale {scale} sign {sign} {deltas:?} {common}");
                let mut want = [vec![0.0; parts[0].len()], vec![], vec![]];
                want[1] = want[0].clone();
                want[2] = want[0].clone();
                let mut value = 0;
                for (j, part) in parts.iter().enumerate() {
                    value += deltas[j];
                    want[C] = sum(&want[C], part);
                    want[L] = sum(&want[L], &scaled(part, want_gain(value, scale, sign)));
                    // A common gain element carries no sign.
                    want[R] = sum(&want[R], &scaled(part, want_gain(common, scale, false)));
                }
                for ch in [L, R, C] {
                    assert_close(&channel(&pcm, ch), &want[ch], &format!("{what} ch {ch}"));
                }
            }
        }
    }
}

#[test]
fn dependent_coupling_before_or_after_the_targets_tns() {
    // The centre has a line and a TNS filter; the coupling channel a line in another band.
    let target = IcsSpec::lines(&[(30, 40)]).with_max_sfb(10).with_tns();
    let own = IcsSpec::lines(&[(10, 50)]).with_max_sfb(10);
    let alone = centre_of(&target, 3);
    let through_tns = centre_of(&own.clone().with_tns(), 3);
    let plain = centre_of(&own, 3);
    for after_tns in [false, true] {
        let mut cce = Cce::new(own.clone(), [Gain::Common(8), Gain::Common(-8)]);
        cce.after_tns = after_tns;
        let pcm = decode_repeated(&Unit::new(target.clone(), vec![cce]), 3);
        // cc_domain 0: added to the spectrum the target's TNS then filters; 1: after it.
        let coupled = if after_tns { &plain } else { &through_tns };
        assert_close(&channel(&pcm, C), &sum(&alone, coupled), "centre");
        // The pair has no TNS: the coupling channel as it is, at 2^-1 and 2^+1.
        assert_close(&channel(&pcm, L), &scaled(&plain, 0.5), "left");
        assert_close(&channel(&pcm, R), &scaled(&plain, 2.0), "right");
    }
    // The coupling channel's own TNS filter is applied to it, in either domain.
    for after_tns in [false, true] {
        let mut cce = Cce::new(own.clone().with_tns(), [Gain::Common(0), Gain::Common(0)]);
        cce.after_tns = after_tns;
        let pcm = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce]), 3);
        for ch in [L, R, C] {
            assert_close(&channel(&pcm, ch), &through_tns, "own TNS");
        }
    }
}

#[test]
fn a_pair_target_takes_its_left_its_right_both_or_neither() {
    let own = IcsSpec::lines(&[(3, 50)]);
    let y = centre_of(&own, 3);
    let g = want_gain(4, 0, false);
    let zero = vec![0.0; y.len()];
    // (left, right) flags -> (left gain, right gain); the centre is list 0 in every case.
    for (l, r, want_l, want_r) in [
        (true, false, g, 0.0),
        (false, true, 0.0, g),
        // Neither flag: the one list is applied to both channels.
        (false, false, g, g),
    ] {
        let mut cce = Cce::new(own.clone(), [Gain::Common(4), Gain::Common(0)]);
        cce.targets = vec![sce(0), cpe(0, l, r)];
        cce.gains.truncate(1);
        let pcm = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce]), 3);
        assert_close(&channel(&pcm, C), &y, "centre");
        assert_close(
            &channel(&pcm, L),
            &scaled(&y, want_l),
            &format!("{l} {r} left"),
        );
        assert_close(
            &channel(&pcm, R),
            &scaled(&y, want_r),
            &format!("{l} {r} right"),
        );
    }
    // The pair first, both channels: lists 0 and 1; the centre is not a target.
    let mut cce = Cce::new(own.clone(), [Gain::Common(4), Gain::Common(0)]);
    cce.targets = vec![cpe(0, true, true)];
    cce.gains.truncate(1);
    let pcm = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce]), 3);
    assert_close(&channel(&pcm, L), &y, "left, list 0");
    assert_close(&channel(&pcm, R), &scaled(&y, g), "right, list 1");
    assert_close(&channel(&pcm, C), &zero, "centre");
}

#[test]
fn independent_coupling_is_added_after_the_filterbank_with_its_own_windows() {
    // The coupling channel switches to eight short windows while its targets stay long: it goes
    // through a filterbank of its own (with its own overlap from frame to frame), and only its
    // time signal meets theirs. Frames differ, so that the overlap counts.
    let frames = 5;
    let target = |i: usize| IcsSpec::lines(&[(20, 30 + 5 * i as i32)]);
    let own = |i: usize| {
        if i.is_multiple_of(2) {
            IcsSpec::lines(&[(2, 40 + 3 * i as i32), (7, -25)])
        } else {
            IcsSpec::short_lines(&[(3, 20 + i as i32), (128 * 5 + 6, -30)])
        }
    };
    let units: Vec<Unit> = (0..frames)
        .map(|i| {
            let mut cce = Cce::new(own(i), [Gain::Common(-6), Gain::Common(6)]);
            cce.independent = true;
            cce.sign = true; // no effect on a common gain
            Unit::new(target(i), vec![cce])
        })
        .collect();
    let pcm = decode(&units);
    let alone = channel(
        &decode(
            &(0..frames)
                .map(|i| Unit::new(target(i), vec![]))
                .collect::<Vec<_>>(),
        ),
        C,
    );
    let coupled = channel(
        &decode(
            &(0..frames)
                .map(|i| Unit::new(own(i), vec![]))
                .collect::<Vec<_>>(),
        ),
        C,
    );
    assert_close(&channel(&pcm, C), &sum(&alone, &coupled), "centre");
    assert_close(
        &channel(&pcm, L),
        &scaled(&coupled, want_gain(-6, 0, false)),
        "left",
    );
    assert_close(
        &channel(&pcm, R),
        &scaled(&coupled, want_gain(6, 0, false)),
        "right",
    );
    // A dependently switched coupling channel must share its targets' grid of windows.
    let cce = Cce::new(own(1), [Gain::Common(0), Gain::Common(0)]);
    let mut d = decoder(&units[0].config());
    let mut out = vec![1.0f32; MAX_OUTPUT];
    assert_eq!(
        d.decode(&Unit::new(target(0), vec![cce]).bytes(), &mut out),
        Err(FrameError::Damaged)
    );
    assert!(out[..3 * 1024].iter().all(|&x| x == 0.0));
}

#[test]
fn a_coupling_channel_may_come_before_its_targets() {
    let mut cce = Cce::new(
        IcsSpec::lines(&[(4, 50)]),
        [Gain::Common(2), Gain::Common(-1)],
    );
    cce.after_tns = true;
    let mut unit = Unit::new(IcsSpec::lines(&[(40, 20)]).with_tns(), vec![cce]);
    let after = decode_repeated(&unit, 3);
    unit.cces_first = true;
    assert_eq!(decode_repeated(&unit, 3), after);
    let mut cce = unit.cces[0].clone();
    cce.independent = true;
    unit.cces = vec![cce];
    let before = decode_repeated(&unit, 3);
    unit.cces_first = false;
    assert_eq!(decode_repeated(&unit, 3), before);
}

#[test]
fn a_target_that_did_not_come_is_passed_over() {
    // Targets: the centre (list 0), a single element of tag 5 that the stream does not have
    // (list 1), the pair's left channel (list 2), a pair of tag 3 (list 3).
    let own = IcsSpec::lines(&[(3, 50)]);
    let y = centre_of(&own, 3);
    let mut cce = Cce::new(own, [Gain::Common(0), Gain::Common(0)]);
    cce.targets = vec![sce(0), sce(5), cpe(0, true, false), cpe(3, false, true)];
    cce.gains = vec![Gain::Common(-8), Gain::Common(8), Gain::Common(-8)];
    let pcm = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce]), 3);
    assert_close(&channel(&pcm, C), &y, "centre");
    assert_close(&channel(&pcm, L), &scaled(&y, 0.5), "left");
    assert_close(&channel(&pcm, R), &vec![0.0; y.len()], "right");
}

#[test]
fn targets_are_found_by_their_tags_in_a_channel_configuration() {
    // 5.1 (configuration 6): C (tag 0), L R (tag 0), Ls Rs (tag 1), LFE. The coupling channel
    // names the pair of tag 1: the surrounds, output channels 4 and 5.
    let own = IcsSpec::lines(&[(3, 50)]);
    let y = centre_of(&own, 3);
    let mut cce = Cce::new(own, [Gain::Common(0), Gain::Common(0)]);
    cce.targets = vec![cpe(1, true, true)];
    cce.gains = vec![Gain::Common(8)];
    let s = IcsSpec::silent();
    let mut w = BitWriter::default();
    put_sce(&mut w, 0, 0, &s);
    put_cpe(&mut w, 0, &s, &s);
    put_cpe(&mut w, 1, &s, &s);
    put_sce(&mut w, 3, 0, &s); // LFE
    put_cce(&mut w, &cce);
    w.put(7, 3);
    w.align();
    let mut d = decoder(&asc(4, 6, false).bytes);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut got = vec![Vec::new(); 6];
    for _ in 0..3 {
        d.decode(&w.bytes, &mut pcm).unwrap();
        for (ch, g) in got.iter_mut().enumerate() {
            g.extend(
                pcm[..6 * 1024]
                    .iter()
                    .skip(ch)
                    .step_by(6)
                    .map(|&x| x as f64),
            );
        }
    }
    let zero = vec![0.0; y.len()];
    for ch in 0..4 {
        assert_close(&got[ch], &zero, &format!("channel {ch}"));
    }
    assert_close(&got[4], &y, "back left");
    assert_close(&got[5], &scaled(&y, 0.5), "back right");
}

// ------------------------------------------------------------------------------------ LFE

/// Three frames of a 5.1 stream (configuration 6) whose LFE element is `lfe`, everything else
/// silent: the six output channels (front left, front right, centre, LFE, back left, back
/// right), or the first error.
fn decode_51_with_lfe(lfe: &IcsSpec) -> Result<Vec<Vec<f32>>, FrameError> {
    let s = IcsSpec::silent();
    let mut w = BitWriter::default();
    put_sce(&mut w, 0, 0, &s);
    put_cpe(&mut w, 0, &s, &s);
    put_cpe(&mut w, 1, &s, &s);
    put_sce(&mut w, 3, 0, lfe);
    w.put(7, 3);
    w.align();
    let mut d = decoder(&asc(4, 6, false).bytes);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut got = vec![Vec::new(); 6];
    for _ in 0..3 {
        d.decode(&w.bytes, &mut pcm)?;
        for (ch, g) in got.iter_mut().enumerate() {
            g.extend(pcm[..6 * 1024].iter().skip(ch).step_by(6));
        }
    }
    Ok(got)
}

/// Only the lowest 12 spectral coefficients of an LFE element sound (a restriction of the
/// standard on encoders, from memory: see `FrameDecoder::limit_lfe`): lines from 12 up,
/// however many bands carry them, are dropped, the lines below kept, and the stream stays in
/// step. A single channel element keeps its high lines.
#[test]
fn an_lfe_element_keeps_its_lowest_twelve_lines_only() {
    let low = [(0usize, 40), (5, 50), (11, -30)];
    let want = decode_51_with_lfe(&IcsSpec::lines(&low)).unwrap();
    assert!(want[3].iter().any(|&x| x != 0.0), "the low lines sound");
    for ch in [0, 1, 2, 4, 5] {
        assert!(want[ch].iter().all(|&x| x == 0.0), "channel {ch}");
    }
    let mut wide = low.to_vec();
    wide.extend([(12, 50), (13, -50), (100, 40), (500, 30), (1023, 20)]);
    for spec in [
        IcsSpec::lines(&wide),
        // Every band of the rate, the last one empty.
        IcsSpec::lines(&wide).with_max_sfb(49),
        IcsSpec::lines(&low).with_max_sfb(49),
    ] {
        assert_eq!(decode_51_with_lfe(&spec).unwrap(), want, "{spec:?}");
    }
    // Lines from 12 up alone: a silent LFE.
    let high = decode_51_with_lfe(&IcsSpec::lines(&[(12, 50), (700, 50)])).unwrap();
    assert!(high[3].iter().all(|&x| x == 0.0));
    // The same lines in the centre's single channel element sound.
    let s = IcsSpec::silent();
    let mut w = BitWriter::default();
    put_sce(&mut w, 0, 0, &IcsSpec::lines(&[(700, 50)]));
    put_cpe(&mut w, 0, &s, &s);
    put_cpe(&mut w, 1, &s, &s);
    put_sce(&mut w, 3, 0, &s);
    w.put(7, 3);
    w.align();
    let mut d = decoder(&asc(4, 6, false).bytes);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    d.decode(&w.bytes, &mut pcm).unwrap();
    d.decode(&w.bytes, &mut pcm).unwrap();
    assert!(pcm[..6 * 1024].iter().skip(2).step_by(6).any(|&x| x != 0.0));
}

/// An LFE element out of range is a damaged frame, never a panic: max_sfb past the rate's 49
/// bands (up to the 6-bit field's 63), short windows, long start and stop windows.
#[test]
fn an_lfe_element_out_of_range_damages_the_frame() {
    for max_sfb in 50..64 {
        let spec = IcsSpec::lines(&[(5, 50)]).with_max_sfb(max_sfb);
        assert_eq!(
            decode_51_with_lfe(&spec),
            Err(FrameError::Damaged),
            "{max_sfb}"
        );
    }
    for spec in [
        IcsSpec::short_lines(&[(3, 20)]),
        IcsSpec::lines(&[(5, 50)]).with_sequence(1),
        IcsSpec::lines(&[(5, 50)]).with_sequence(3),
    ] {
        assert_eq!(decode_51_with_lfe(&spec), Err(FrameError::Damaged));
    }
}

#[test]
fn a_damaged_coupling_element_gives_a_silent_frame() {
    let mut cce = Cce::new(
        IcsSpec::lines(&[(1, 50), (5, -50), (9, 3000)]),
        [Gain::Bands(vec![1, -2, 3]), Gain::Common(4)],
    );
    cce.sign = true;
    let unit = Unit::new(IcsSpec::lines(&[(20, 10)]), vec![cce.clone()]);
    let (bytes, start) = unit.write();
    let config = unit.config();
    let mut out = vec![0.0f32; MAX_OUTPUT];
    // Cut anywhere inside the coupling element (or before it): damaged, silent, every time.
    for cut in 0..bytes.len() - 1 {
        let mut d = decoder(&config);
        out.fill(1.0);
        let r = d.decode(&bytes[..cut], &mut out);
        assert_eq!(
            r,
            Err(FrameError::Damaged),
            "cut at byte {cut} (cce at bit {start})"
        );
        assert!(out[..3 * 1024].iter().all(|&x| x == 0.0), "cut at {cut}");
    }
    // Every single bit flipped, from the coupling element on: no panic, and what decodes is
    // finite and within the decoder's sane level.
    for bit in start..bytes.len() * 8 {
        let mut b = bytes.clone();
        b[bit / 8] ^= 0x80 >> (bit % 8);
        let mut d = decoder(&config);
        for _ in 0..2 {
            match d.decode(&b, &mut out) {
                Ok(n) => assert!(out[..n * 3].iter().all(|x| x.abs() < 16.0)),
                Err(e) => {
                    assert_eq!(e, FrameError::Damaged);
                    assert!(out[..3 * 1024].iter().all(|&x| x == 0.0));
                }
            }
        }
    }
    // Two coupling elements of one tag in an access unit.
    let twice = Unit::new(IcsSpec::silent(), vec![cce.clone(), cce.clone()]);
    let mut d = decoder(&config);
    assert_eq!(d.decode(&twice.bytes(), &mut out), Err(FrameError::Damaged));
    // Two of different tags are both applied.
    let mut other = cce.clone();
    other.tag = 7;
    let one = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce.clone()]), 2);
    let both = decode_repeated(&Unit::new(IcsSpec::silent(), vec![cce, other]), 2);
    for (a, b) in one.iter().zip(&both) {
        assert!((2.0 * a - b).abs() <= 1e-6 * a.abs().max(1e-3));
    }
    // A gain no sound has (2^60 in every band) overflows: damaged, silent.
    let mut loud = Cce::new(
        IcsSpec::lines(&[(1, 50)]),
        [Gain::Common(-60), Gain::Common(-60)],
    );
    loud.scale = 3;
    let mut d = decoder(&config);
    out.fill(1.0);
    assert_eq!(
        d.decode(&Unit::new(IcsSpec::silent(), vec![loud]).bytes(), &mut out),
        Err(FrameError::Damaged)
    );
    assert!(out[..3 * 1024].iter().all(|&x| x == 0.0));
}

// ----------------------------------------------------------------- against ffmpeg's decoder

pub(crate) fn ffmpeg() -> Option<String> {
    [
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).exists())
    .map(String::from)
}

/// The coupling cases decoded by ffmpeg's native `aac` decoder as a black box (ADTS, channel
/// configuration 0 with the program config element in band, 12 frames that differ), against
/// this decoder: the largest sample difference per case. ffmpeg's agreement is evidence, not a
/// conformance proof. Run with `--ignored --nocapture`; needs ffmpeg, writes only temporary files.
#[test]
#[ignore]
fn coupling_against_ffmpeg() {
    let Some(ff) = ffmpeg() else {
        eprintln!("no ffmpeg");
        return;
    };
    let frames = 12;
    let vary = |lines: &[(usize, i32)], i: usize| -> Vec<(usize, i32)> {
        lines
            .iter()
            .map(|&(k, v)| (k, v + (i as i32 * 7) % 23 - 11))
            .collect()
    };
    type Case = Box<dyn Fn(usize) -> Unit>;
    let mut cases: Vec<(String, Case)> = Vec::new();
    for scale in 0..4u32 {
        for sign in [false, true] {
            cases.push((
                format!("gains scale {scale} sign {}", sign as u8),
                Box::new(move |i| {
                    let mut cce = Cce::new(
                        IcsSpec::lines(&vary(&[(1, 50), (5, -40), (9, 60)], i)),
                        [Gain::Bands(vec![3, 2, -3]), Gain::Common(5)],
                    );
                    cce.scale = scale;
                    cce.sign = sign;
                    Unit::new(IcsSpec::lines(&vary(&[(30, 20)], i)), vec![cce])
                }),
            ));
        }
    }
    for after_tns in [false, true] {
        for own_tns in [false, true] {
            cases.push((
                format!("domain {} own TNS {}", after_tns as u8, own_tns as u8),
                Box::new(move |i| {
                    let mut own = IcsSpec::lines(&vary(&[(10, 50), (17, -30)], i)).with_max_sfb(10);
                    if own_tns {
                        own = own.with_tns();
                    }
                    let mut cce = Cce::new(own, [Gain::Common(8), Gain::Common(-8)]);
                    cce.after_tns = after_tns;
                    let target = IcsSpec::lines(&vary(&[(30, 40)], i))
                        .with_max_sfb(10)
                        .with_tns();
                    Unit::new(target, vec![cce])
                }),
            ));
        }
    }
    cases.push((
        "independent, long windows".into(),
        Box::new(move |i| {
            let own = IcsSpec::lines(&vary(&[(2, 40), (7, -25)], i));
            let mut cce = Cce::new(own, [Gain::Common(-6), Gain::Common(6)]);
            cce.independent = true;
            Unit::new(IcsSpec::lines(&vary(&[(20, 30)], i)), vec![cce])
        }),
    ));
    // The coupling channel in long start, eight short, long stop windows, its targets long.
    let switching = move |i: usize| match i % 3 {
        0 => IcsSpec::lines(&vary(&[(2, 40), (7, -25)], i)).with_sequence(1),
        1 => IcsSpec::short_lines(&[(3, 20 + i as i32), (128 * 5 + 6, -30)]),
        _ => IcsSpec::lines(&vary(&[(2, 40), (7, -25)], i)).with_sequence(3),
    };
    cases.push((
        "independent, short windows".into(),
        Box::new(move |i| {
            let mut cce = Cce::new(switching(i), [Gain::Common(-6), Gain::Common(6)]);
            cce.independent = true;
            Unit::new(IcsSpec::lines(&vary(&[(20, 30)], i)), vec![cce])
        }),
    ));
    for (name, l, r) in [
        ("pair left", true, false),
        ("pair right", false, true),
        ("pair neither", false, false),
        ("pair both", true, true),
    ] {
        cases.push((
            name.into(),
            Box::new(move |i| {
                let mut cce = Cce::new(
                    IcsSpec::lines(&vary(&[(3, 50)], i)),
                    [Gain::Common(4), Gain::Common(-2)],
                );
                cce.targets = vec![sce(0), cpe(0, l, r)];
                cce.gains.truncate(gain_lists(&cce.targets) - 1);
                Unit::new(IcsSpec::silent(), vec![cce])
            }),
        ));
    }
    cases.push((
        "missing target tag".into(),
        Box::new(move |i| {
            let mut cce = Cce::new(
                IcsSpec::lines(&vary(&[(3, 50)], i)),
                [Gain::Common(0), Gain::Common(0)],
            );
            cce.targets = vec![sce(0), sce(5), cpe(0, true, false)];
            cce.gains = vec![Gain::Common(-8), Gain::Common(8)];
            Unit::new(IcsSpec::silent(), vec![cce])
        }),
    ));
    cases.push((
        "coupling first".into(),
        Box::new(move |i| {
            let cce = Cce::new(
                IcsSpec::lines(&vary(&[(4, 50)], i)),
                [Gain::Common(2), Gain::Common(-1)],
            );
            let mut u = Unit::new(IcsSpec::lines(&vary(&[(40, 20)], i)).with_tns(), vec![cce]);
            u.cces_first = true;
            u
        }),
    ));
    let dir = std::env::temp_dir().join(format!("lj-cce-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut failures = Vec::new();
    for (n, (name, case)) in cases.iter().enumerate() {
        let units: Vec<Unit> = (0..frames)
            .map(|i| {
                let mut u = case(i);
                u.pce = true;
                u
            })
            .collect();
        let bytes: Vec<Vec<u8>> = units.iter().map(Unit::bytes).collect();
        let ours = decode_units(&units[0].config(), &bytes);
        let file: Vec<u8> = bytes.iter().flat_map(|b| adts(0, 4, b)).collect();
        let input = dir.join(format!("{n}.aac"));
        let output = dir.join(format!("{n}.f32"));
        std::fs::write(&input, &file).unwrap();
        if std::env::var_os("LJ_CCE_KEEP").is_some() {
            let raw: Vec<u8> = ours.iter().flat_map(|x| x.to_le_bytes()).collect();
            std::fs::write(dir.join(format!("{n}.lj.f32")), raw).unwrap();
        }
        let status = Command::new(&ff)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-c:a",
                "aac",
                "-i",
            ])
            .arg(&input)
            .args(["-f", "f32le", "-c:a", "pcm_f32le"])
            .arg(&output)
            .status()
            .unwrap();
        assert!(status.success(), "{name}: ffmpeg failed");
        let theirs: Vec<f32> = std::fs::read(&output)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let peak = ours.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let worst = ours
            .iter()
            .zip(&theirs)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        eprintln!(
            "ffmpeg: {name:<28} samples {} / {}  peak {peak:.3e}  max |diff| {worst:.3e}",
            ours.len(),
            theirs.len()
        );
        if ours.len() != theirs.len() || worst > 1e-5 * peak {
            failures.push(name.clone());
        }
    }
    if std::env::var_os("LJ_CCE_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        eprintln!("kept {}", dir.display());
    }
    assert!(failures.is_empty(), "differ from ffmpeg: {failures:?}");
}

#[test]
fn coupling_reuses_its_state_from_frame_to_frame() {
    // A decoder that has made the state of a tag keeps it: a later frame with the same tag
    // decodes the same as a first one would (nothing of the previous frame's gains or targets
    // stays where the new element sends fewer).
    let mut wide = Cce::new(
        IcsSpec::lines(&[(1, 50), (5, 50), (9, 50)]),
        [Gain::Bands(vec![1, 1, 1]), Gain::Common(3)],
    );
    wide.targets = vec![sce(0), cpe(0, true, true)];
    let mut narrow = Cce::new(
        IcsSpec::lines(&[(1, 50)]),
        [Gain::Common(0), Gain::Common(0)],
    );
    narrow.targets = vec![sce(0)];
    narrow.gains.clear();
    let first = Unit::new(IcsSpec::silent(), vec![wide]);
    let second = Unit::new(IcsSpec::silent(), vec![narrow.clone()]);
    let mut d: FrameDecoder = decoder(&first.config());
    let mut out = vec![0.0f32; MAX_OUTPUT];
    d.decode(&first.bytes(), &mut out).unwrap();
    d.reset();
    d.decode(&second.bytes(), &mut out).unwrap();
    let mut fresh = decoder(&first.config());
    let mut want = vec![0.0f32; MAX_OUTPUT];
    fresh.decode(&second.bytes(), &mut want).unwrap();
    assert_eq!(&out[..3 * 1024], &want[..3 * 1024]);
    assert_eq!(d.coupling_elements(), 2);
    // An independently switched element after a reset (a seek) starts from silence, as its
    // targets do: nothing of its overlap from before the reset comes out.
    narrow.independent = true;
    let unit = Unit::new(IcsSpec::lines(&[(9, 20)]), vec![narrow]);
    let mut d = decoder(&unit.config());
    for _ in 0..3 {
        d.decode(&unit.bytes(), &mut out).unwrap();
    }
    d.reset();
    d.decode(&unit.bytes(), &mut out).unwrap();
    let mut fresh = decoder(&unit.config());
    fresh.decode(&unit.bytes(), &mut want).unwrap();
    assert_eq!(&out[..3 * 1024], &want[..3 * 1024]);
}
