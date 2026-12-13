// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Unit tests without files: the C++ tests' cases (lj_equalizer_test.cpp, lj_loudness_test.cpp)
//! ported one by one, then checks of our own.

use std::f64::consts::PI;

use crate::equalizer::{self, EqSettings, Equalizer, BAND_FREQUENCIES};
use crate::loudness::LoudnessMeter;

fn levels_all(v: i32) -> [i32; 10] {
    [v; 10]
}

fn settings(enabled: bool, levels: [i32; 10], bass: i32, preamp: i32) -> EqSettings {
    EqSettings {
        enabled,
        levels,
        bass,
        preamp,
    }
}

fn eq(rate: u32, ch: usize, s: EqSettings) -> Equalizer {
    let mut e = Equalizer::new(rate, ch).expect("create");
    e.set_settings(&s);
    e.reset();
    e
}

fn sine(amplitude: f64, freq: f64, i: usize, rate: f64) -> f32 {
    (amplitude * (2.0 * PI * freq * i as f64 / rate).sin()) as f32
}

// ---- lj_equalizer_test.cpp, in order ----

#[test]
fn cpp_bypass_is_bit_exact_for_every_layout_and_rate() {
    let flat = EqSettings::default();
    for rate in [8000u32, 16000, 44100, 48000, 96000, 192000] {
        for ch in [1usize, 2, 6] {
            let mut e = eq(rate, ch, flat);
            let latency = e.latency_frames();
            let frames = latency + 1000;
            let mut input = vec![0.0f32; frames * ch];
            for (i, x) in input.iter_mut().take(1000 * ch).enumerate() {
                *x = ((i % 137) as f32 - 68.0) / 128.0;
            }
            let mut output = input.clone();
            e.process_f32(&mut output);
            assert_eq!(
                &output[latency * ch..latency * ch + 1000 * ch],
                &input[..1000 * ch]
            );
            e.reset();
            let pcm: Vec<i16> = (0..4000 * ch)
                .map(|i| ((i % 65536) as i32 - 32768) as i16)
                .collect();
            let mut decoded = vec![0i16; pcm.len()];
            let mut written = 0;
            for offset in (0..4000).step_by(137) {
                let count = 137.min(4000 - offset);
                written += e.render_s16(
                    &pcm[offset * ch..(offset + count) * ch],
                    &mut decoded[written * ch..(written + count) * ch],
                );
            }
            written += e.drain_s16(&mut decoded[written * ch..]);
            assert!(
                written == 4000 && pcm == decoded,
                "PCM16 chunking/EOS keeps frames and bits"
            );
            e.reset();
            let mut decoded_f = vec![0.0f32; pcm.len()];
            written = 0;
            for offset in (0..4000).step_by(137) {
                let count = 137.min(4000 - offset);
                written += e.render_s16_to_f32(
                    &pcm[offset * ch..(offset + count) * ch],
                    &mut decoded_f[written * ch..(written + count) * ch],
                );
            }
            written += e.drain_f32(&mut decoded_f[written * ch..]);
            assert_eq!(written, 4000);
            for (f, p) in decoded_f.iter().zip(&pcm) {
                assert_eq!(*f, *p as f32 / 32768.0);
            }
        }
    }
}

#[test]
fn cpp_fade_in() {
    for rate in [8000u32, 44100, 48000, 192000] {
        let mut e = eq(rate, 2, EqSettings::default());
        let latency = e.latency_frames();
        let fade = (rate as usize / 200).max(1);
        let frames = latency + fade + 500;
        let mut constant = vec![0.5f32; frames * 2];
        e.fade_in();
        e.process_f32(&mut constant);
        assert!(
            constant[latency * 2] < 0.01,
            "fade-in starts from near silence"
        );
        for i in 1..fade {
            assert!(constant[(latency + i) * 2] >= constant[(latency + i - 1) * 2]);
            assert_eq!(constant[(latency + i) * 2 + 1], constant[(latency + i) * 2]);
        }
        for i in fade..fade + 500 {
            assert_eq!(
                constant[(latency + i) * 2],
                0.5,
                "after the fade, bit-exact again"
            );
        }
        e.fade_in();
        e.reset();
        let mut after = vec![0.5f32; frames * 2];
        e.process_f32(&mut after);
        assert_eq!(after[latency * 2], 0.5, "reset cancels an armed fade");
    }
}

#[test]
fn cpp_preamp_without_tone_dither_and_no_boost() {
    let boosted = levels_all(1500);
    let mut e = eq(48000, 2, settings(false, boosted, 1000, -2400));
    let scale = 10f64.powf(-24.0 / 20.0);
    let quiet = vec![1i16; 2000 * 2];
    let mut out_f = vec![0.0f32; quiet.len()];
    let mut written = e.render_s16_to_f32(&quiet, &mut out_f);
    written += e.drain_f32(&mut out_f[written * 2..]);
    assert_eq!(written, 2000);
    let expected = ((1.0 / 32768.0) * scale) as f32;
    for s in &out_f {
        assert!(
            (s - expected).abs() < 1e-9,
            "float output keeps 1-LSB precision at -24 dB"
        );
    }
    e.reset();
    let silence = vec![0i16; 1000 * 2];
    let mut silence_out = vec![7i16; 1000 * 2];
    let mut sw = e.render_s16(&silence, &mut silence_out);
    sw += e.drain_s16(&mut silence_out[sw * 2..]);
    assert!(
        sw == 1000 && silence_out == silence,
        "dither keeps digital silence black"
    );

    let sub_lsb = vec![4i16; 20000];
    let mut dithered = vec![0i16; 20000];
    let mut mono = eq(48000, 1, settings(false, [0; 10], 0, -2400));
    let mut dw = mono.render_s16(&sub_lsb, &mut dithered);
    dw += mono.drain_s16(&mut dithered[dw..]);
    let mean = dithered.iter().map(|v| *v as f64).sum::<f64>() / 20000.0;
    assert!(
        dw == 20000 && (mean - 4.0 * scale).abs() < 0.03,
        "sub-LSB mean kept ({mean})"
    );

    let mut e = eq(48000, 2, settings(false, boosted, 0, 600));
    let latency = e.latency_frames();
    let mut loud = vec![0.0f32; (latency + 4000) * 2];
    for i in 0..4000 {
        loud[2 * i] = 0.9;
        loud[2 * i + 1] = -0.225;
    }
    let sent = loud.clone();
    e.process_f32(&mut loud);
    assert_eq!(
        &loud[latency * 2..],
        &sent[..4000 * 2],
        "a positive pre-amp is unity"
    );
}

#[test]
fn cpp_level_step_with_tone_on() {
    let mut bassy = [0; 10];
    bassy[0] = 1500;
    bassy[1] = 1500;
    let mut moved = eq(48000, 1, settings(true, bassy, 1000, -600));
    let mut held = eq(48000, 1, settings(true, bassy, 1000, -600));
    let frames = 48000;
    let mut a: Vec<f32> = (0..frames).map(|i| sine(0.01, 40.0, i, 48000.0)).collect();
    let mut b = a.clone();
    moved.process_f32(&mut a[..24000]);
    held.process_f32(&mut b[..24000]);
    moved.set_settings(&settings(true, bassy, 1000, -650));
    let mut i = 24000;
    while i < frames {
        let n = 256.min(frames - i);
        moved.process_f32(&mut a[i..i + n]);
        held.process_f32(&mut b[i..i + n]);
        i += n;
    }
    let peak = b.iter().fold(0.0f64, |m, x| m.max(x.abs() as f64));
    let deviation = a
        .iter()
        .zip(&b)
        .fold(0.0f64, |m, (x, y)| m.max((x - y).abs() as f64));
    let mut settled = 0.0f64;
    for i in frames - 2400..frames {
        if (b[i].abs() as f64) > 0.5 * peak {
            settled = settled.max((a[i] as f64 / b[i] as f64).abs());
        }
    }
    let step = 1.0 - 10f64.powf(-0.5 / 20.0);
    assert!(deviation <= step * peak * 1.02);
    assert!((settled - 10f64.powf(-0.5 / 20.0)).abs() < 1e-4);
    assert_eq!(&a[..24000], &b[..24000]);
}

#[test]
fn cpp_settle_with_tone_on_also_mid_ramp() {
    let mut bassy = [0; 10];
    bassy[0] = 1500;
    bassy[1] = 1500;
    for mid_ramp in [false, true] {
        let mut moved = eq(48000, 2, settings(true, bassy, 1000, 0));
        let mut always = eq(48000, 2, settings(true, bassy, 1000, -1800));
        let frames = 24000;
        let mut a = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let v = sine(0.01, 40.0, i, 48000.0);
            a[2 * i] = v;
            a[2 * i + 1] = v;
        }
        let mut b = a.clone();
        let cut = 12000;
        let first = cut - if mid_ramp { 200 } else { 0 };
        moved.process_f32(&mut a[..first * 2]);
        if mid_ramp {
            moved.set_settings(&settings(true, bassy, 1000, -600));
            moved.process_f32(&mut a[first * 2..cut * 2]);
        }
        always.process_f32(&mut b[..cut * 2]);
        moved.set_settings(&settings(true, bassy, 1000, -1800));
        moved.settle_preamp();
        moved.process_f32(&mut a[cut * 2..]);
        always.process_f32(&mut b[cut * 2..]);
        let worst = a[cut * 2..]
            .iter()
            .zip(&b[cut * 2..])
            .fold(0.0f64, |m, (x, y)| m.max((x - y).abs() as f64));
        assert!(
            worst < 1e-7,
            "settle holds the new level exactly ({mid_ramp})"
        );
    }
}

#[test]
fn cpp_rise_is_even_in_db() {
    let mut core = eq(48000, 1, settings(false, [0; 10], 0, -1800));
    let latency = core.latency_frames();
    let frames = latency + 50000;
    let mut ones = vec![0.5f32; frames];
    core.set_settings(&settings(false, [0; 10], 0, 0));
    core.process_f32(&mut ones);
    let db = |f: usize| 20.0 * (ones[latency + f] as f64 / 0.5).log10();
    assert!((db(4800) - (-16.2)).abs() < 0.05);
    assert!((db(24000) - (-9.0)).abs() < 0.05);
    assert!(ones[latency + 48000] == 0.5 && ones[frames - 1] == 0.5);
}

#[test]
fn cpp_new_stream_keeps_rise_and_start_level() {
    let flat = [0; 10];
    let mut core = eq(48000, 1, settings(false, flat, 0, -1800));
    core.set_settings(&settings(false, flat, 0, 0));
    let mut some = vec![0.5f32; 4800];
    core.process_f32(&mut some);
    let mid = core.current_level();
    assert!(mid > 0.13 && mid < 0.2 && core.rising_level() == mid);
    core.reset();
    assert_eq!(core.current_level(), mid);
    core.process_f32(&mut some);
    assert!(core.current_level() > mid && core.current_level() < 0.3);
    core.set_settings(&settings(false, flat, 0, -2400));
    core.reset();
    let quiet24 = 10f64.powf(-24.0 / 20.0);
    assert!((core.current_level() - quiet24).abs() < 1e-12 && core.rising_level() == 0.0);
    core.set_settings(&settings(false, flat, 0, 0));
    core.reset();
    assert!((core.current_level() - quiet24).abs() < 1e-12 && core.rising_level() == quiet24);
    core.set_settings(&settings(false, flat, 0, -2400));
    core.reset();
    core.set_settings(&settings(false, flat, 0, 0));
    core.snap_preamp();
    core.reset();
    assert!(core.current_level() == 1.0 && core.rising_level() == 0.0);
    let mut fresh = Equalizer::new(48000, 1).unwrap();
    fresh.set_settings(&settings(false, flat, 0, 0));
    fresh.start_level(mid);
    fresh.reset();
    assert_eq!(fresh.current_level(), mid);
    let mut quiet = Equalizer::new(48000, 1).unwrap();
    quiet.set_settings(&settings(false, flat, 0, -3000));
    quiet.start_level(1.0);
    quiet.reset();
    assert!((quiet.current_level() - 10f64.powf(-1.5)).abs() < 1e-12);
}

#[test]
fn cpp_boosted_tone_is_limited_before_attenuation() {
    let mut e = eq(48000, 2, settings(true, levels_all(1500), 1000, -2400));
    let mut loud = vec![0.0f32; 24000 * 2];
    for i in 0..24000 {
        let s = sine(0.95, 50.0, i, 48000.0);
        loud[2 * i] = s;
        loud[2 * i + 1] = -s;
    }
    e.process_f32(&mut loud);
    let max_allowed = (0.944062 * 10f64.powf(-24.0 / 20.0)) as f32;
    for s in &loud {
        assert!(s.is_finite() && s.abs() <= max_allowed);
    }
    assert!(e.take_meter_gain() < 0.5);
}

#[test]
fn cpp_paused_raise_and_snap() {
    let flat = [0; 10];
    let mut paused = eq(48000, 1, settings(false, flat, 0, -2400));
    let quiet = 10f64.powf(-24.0 / 20.0);
    assert_eq!(paused.pending_raise_level(), 0.0);
    paused.set_settings(&settings(false, flat, 0, 0));
    assert!((paused.pending_raise_level() - quiet).abs() < 1e-12);
    assert_eq!(paused.rising_level(), 0.0);
    let mut next = Equalizer::new(48000, 1).unwrap();
    next.set_settings(&settings(false, flat, 0, 0));
    next.start_level(paused.pending_raise_level());
    next.reset();
    assert!((next.current_level() - quiet).abs() < 1e-12);
    let mut some = vec![0.5f32; 4800];
    next.process_f32(&mut some);
    assert!(next.current_level() > quiet && next.current_level() < 0.2);
    paused.snap_preamp();
    assert!(paused.current_level() == 1.0 && paused.pending_raise_level() == 0.0);
    paused.set_settings(&settings(false, flat, 0, -1200));
    paused.snap_preamp();
    let mid12 = 10f64.powf(-0.6);
    assert!((paused.current_level() - mid12).abs() < 1e-12);
    paused.set_settings(&settings(false, flat, 0, 0));
    assert!((paused.pending_raise_level() - mid12).abs() < 1e-12);
    paused.process_f32(&mut some);
    assert!(paused.current_level() > mid12 && paused.current_level() < 0.4);
    let mut cold = eq(48000, 1, settings(false, flat, 0, 0));
    cold.set_settings(&settings(false, flat, 0, -2400));
    cold.settle_preamp();
    cold.set_settings(&settings(false, flat, 0, -600));
    let floor24 = 10f64.powf(-1.2);
    assert!((cold.pending_raise_level() - floor24).abs() < 1e-12);
    cold.process_f32(&mut some);
    assert!(cold.current_level() > floor24 && cold.current_level() < 0.2);
}

#[test]
fn cpp_peak_level_and_level_ahead() {
    let flat = [0; 10];
    let mut core = eq(48000, 1, settings(false, flat, 0, -3000));
    assert_eq!(core.take_peak_level(), 0.0);
    let quiet = 10f64.powf(-1.5);
    let mut block = vec![0.5f32; 4800];
    core.process_f32(&mut block);
    assert!((core.take_peak_level() - quiet).abs() < 1e-12);
    assert_eq!(core.take_peak_level(), 0.0);
    core.set_settings(&settings(false, flat, 0, 0));
    let ahead = core.level_ahead(4800);
    core.process_f32(&mut block);
    let reached = core.take_peak_level();
    assert!((20.0 * (reached / quiet).log10() - 3.0).abs() < 0.01);
    assert_eq!(reached, core.current_level());
    assert!(ahead >= reached * (1.0 - 1e-12) && ahead <= reached * (1.0 + 1e-9));
    assert_eq!(core.level_ahead(96000), 1.0);
    core.set_settings(&settings(false, flat, 0, -3000));
    assert_eq!(core.level_ahead(4800), reached);
    core.process_f32(&mut block);
    let falling = core.take_peak_level();
    assert!(falling < reached && falling > reached * 0.99);
    assert!((core.current_level() - quiet).abs() < 1e-12);
    let mut seed: u32 = 20261204;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 8
    };
    for _ in 0..6000 {
        let action = next() % 10;
        if action < 4 {
            let p = -((next() % 61) as i32) * 50;
            core.set_settings(&settings(false, flat, 0, p));
        }
        if action == 1 {
            core.settle_preamp();
        }
        if action == 2 {
            core.snap_preamp();
        }
        if action == 3 || action == 4 {
            core.reset();
        }
        let count = 1 + (next() % 4800) as usize;
        let bound = core.level_ahead(count as i32);
        core.process_f32(&mut block[..count]);
        let peak = core.take_peak_level();
        assert!(peak >= quiet * (1.0 - 1e-12) && peak <= 1.0);
        assert!(bound >= peak * (1.0 - 1e-9));
        assert!(bound <= peak * 1.02);
    }
    let mut eos = eq(48000, 1, settings(false, flat, 0, -3000));
    eos.set_settings(&settings(false, flat, 0, 0));
    let input = vec![1000i16; 4800];
    let mut out = vec![0i16; 4800];
    let mut taken = eos.render_s16(&input, &mut out);
    let before = eos.take_peak_level();
    taken += eos.drain_s16(&mut out[taken..]);
    assert!(taken == 4800 && eos.take_peak_level() > before);
    assert_eq!(eos.current_level(), before);
}

#[test]
fn cpp_settle_never_raises() {
    let mut core = eq(48000, 1, settings(false, [0; 10], 0, -1800));
    let latency = core.latency_frames();
    let mut block = vec![0.5f32; latency + 4800];
    core.set_settings(&settings(false, [0; 10], 0, 0));
    core.settle_preamp();
    core.process_f32(&mut block);
    assert!(*block.last().unwrap() < 0.5 * 0.2);
}

#[test]
fn cpp_settled_while_stopped() {
    let mut core = eq(48000, 2, EqSettings::default());
    let latency = core.latency_frames();
    let mut first = vec![0.5f32; latency * 2];
    let mut next = first.clone();
    core.process_f32(&mut first);
    core.set_settings(&settings(false, [0; 10], 0, -1800));
    core.settle_preamp();
    core.process_f32(&mut next);
    let expected = (0.5 * 10f64.powf(-18.0 / 20.0)) as f32;
    for s in &next {
        assert!((s - expected).abs() < 1e-6);
    }
}

#[test]
fn cpp_ceiling_and_stereo_linking() {
    let mut e = eq(48000, 2, settings(true, levels_all(1200), 1000, 0));
    let mut signal = vec![0.0f32; 48000 * 2];
    for i in 0..48000 {
        signal[2 * i] = sine(3.0, 40.0, i, 48000.0);
        signal[2 * i + 1] = -signal[2 * i] / 4.0;
    }
    for chunk in signal.chunks_mut(512 * 2) {
        e.process_f32(chunk);
    }
    for i in 0..48000 {
        assert!(signal[2 * i].is_finite() && signal[2 * i].abs() <= 0.944062);
        assert!((signal[2 * i + 1] + signal[2 * i] / 4.0).abs() < 0.000001);
    }
}

#[test]
fn cpp_ended_stream_continues_bit_exactly() {
    let levels = levels_all(1200);
    for ch in [1usize, 2, 6] {
        let mut whole = eq(48000, ch, settings(true, levels, 1000, -600));
        let mut split = eq(48000, ch, settings(true, levels, 1000, -600));
        let (frames, cut) = (9000usize, 4321usize);
        let latency = split.latency_frames();
        let mut pcm = vec![0i16; frames * ch];
        for i in 0..frames {
            for c in 0..ch {
                pcm[i * ch + c] = sine(12000.0, 60.0 + 40.0 * c as f64, i, 48000.0) as i16;
            }
        }
        let mut one = vec![0i16; pcm.len()];
        let mut two = vec![0i16; pcm.len()];
        let mut w = whole.render_s16(&pcm, &mut one);
        w += whole.drain_s16(&mut one[w * ch..]);
        assert_eq!(w, frames);
        let mut s = split.render_s16(&pcm[..cut * ch], &mut two[..cut * ch]);
        s += split.drain_s16(&mut two[s * ch..(s + 7) * ch]);
        s += split.drain_s16(&mut two[s * ch..]);
        assert!(s == cut && split.pending_frames() == 0);
        s += split.render_s16(&pcm[cut * ch..], &mut two[s * ch..]);
        s += split.drain_s16(&mut two[s * ch..]);
        assert_eq!(s, frames);
        assert_eq!(&one[..(cut - latency) * ch], &two[..(cut - latency) * ch]);
        assert_eq!(&one[cut * ch..], &two[cut * ch..]);

        let mut whole_f = eq(48000, ch, settings(true, levels, 1000, -1800));
        let mut split_f = eq(48000, ch, settings(true, levels, 1000, -1800));
        let mut one_f = vec![0.0f32; pcm.len()];
        let mut two_f = vec![0.0f32; pcm.len()];
        let mut wf = whole_f.render_s16_to_f32(&pcm, &mut one_f);
        wf += whole_f.drain_f32(&mut one_f[wf * ch..]);
        let mut sf = split_f.render_s16_to_f32(&pcm[..cut * ch], &mut two_f[..cut * ch]);
        sf += split_f.drain_f32(&mut two_f[sf * ch..(sf + 7) * ch]);
        sf += split_f.drain_f32(&mut two_f[sf * ch..]);
        sf += split_f.render_s16_to_f32(&pcm[cut * ch..], &mut two_f[sf * ch..]);
        sf += split_f.drain_f32(&mut two_f[sf * ch..]);
        assert!(wf == frames && sf == frames);
        assert_eq!(
            &one_f[..(cut - latency) * ch],
            &two_f[..(cut - latency) * ch]
        );
        assert_eq!(&one_f[cut * ch..], &two_f[cut * ch..]);
    }
}

#[test]
fn cpp_level_change_across_ended_stream() {
    let flat = [0; 10];
    let (frames, lead) = (60000usize, 1000usize);
    let steady = vec![16384i16; frames * 2];
    for rising in [true, false] {
        for cut in [lead + 100, lead + 240, lead + 241, lead + 700, lead + 30000] {
            let (from, to) = if rising { (-1800, 0) } else { (0, -1800) };
            let mut whole = eq(48000, 2, settings(false, flat, 0, from));
            let mut split = eq(48000, 2, settings(false, flat, 0, from));
            let mut one = vec![0.0f32; frames * 2];
            let mut two = vec![0.0f32; frames * 2];
            let mut w = whole.render_s16_to_f32(&steady[..lead * 2], &mut one[..lead * 2]);
            let mut s = split.render_s16_to_f32(&steady[..lead * 2], &mut two[..lead * 2]);
            whole.set_settings(&settings(false, flat, 0, to));
            split.set_settings(&settings(false, flat, 0, to));
            let n = frames - lead;
            w += whole.render_s16_to_f32(&steady[lead * 2..], &mut one[w * 2..(w + n) * 2]);
            w += whole.drain_f32(&mut one[w * 2..]);
            let n = cut - lead;
            s += split.render_s16_to_f32(&steady[lead * 2..cut * 2], &mut two[s * 2..(s + n) * 2]);
            s += split.drain_f32(&mut two[s * 2..]);
            assert_eq!(s, cut);
            let n = frames - cut;
            s += split.render_s16_to_f32(&steady[cut * 2..], &mut two[s * 2..(s + n) * 2]);
            s += split.drain_f32(&mut two[s * 2..]);
            assert!(w == frames && s == frames);
            assert!(one == two, "rising {rising} cut {cut}");
            for i in 1..frames {
                if rising {
                    assert!(two[2 * i] >= two[2 * i - 2]);
                } else {
                    assert!(two[2 * i] <= two[2 * i - 2]);
                }
            }
            let reached = (0.5 * 10f64.powf(to as f64 / 2000.0)) as f32;
            assert!(two[2 * lead] != reached && (two[2 * (frames - 1)] - reached).abs() < 1e-7);
        }
    }
}

#[test]
fn cpp_concurrent_publication_and_latest_bypass_wins() {
    let mut e = eq(48000, 2, settings(true, levels_all(1200), 0, -1200));
    let control = e.control();
    let start = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let go = start.clone();
    let producer = std::thread::spawn(move || {
        while !go.load(std::sync::atomic::Ordering::Acquire) {
            std::hint::spin_loop();
        }
        for i in 0..20000i32 {
            let mut curve = [0; 10];
            for (j, c) in curve.iter_mut().enumerate() {
                *c = if (i as usize + j) % 2 == 1 {
                    1200
                } else {
                    -1200
                };
            }
            control.set_settings(&settings(i % 3 != 0, curve, i % 1001, (i % 73) * 50 - 3000));
            if i % 7 == 0 {
                control.settle_preamp();
            }
            if i % 11 == 0 {
                control.snap_preamp();
            }
        }
        control.set_settings(&EqSettings::default());
        control.snap_preamp();
    });
    let mut block = [0.0f32; 512];
    start.store(true, std::sync::atomic::Ordering::Release);
    for _ in 0..20000 {
        for (j, s) in block.iter_mut().enumerate() {
            *s = if j % 2 == 1 { 0.2 } else { -0.2 };
        }
        e.process_f32(&mut block);
        for s in &block {
            assert!(s.is_finite() && s.abs() <= 1.0);
        }
    }
    producer.join().unwrap();
    for _ in 0..400 {
        block.fill(0.1);
        e.process_f32(&mut block);
    }
    assert!(
        block.iter().all(|s| *s == 0.1),
        "latest bypass command must not be lost"
    );
}

// ---- lj_loudness_test.cpp ----

fn feed(meter: &mut LoudnessMeter, rate: u32, frames: usize, amplitude: f32) {
    let mut chunk = vec![0.0f32; 4096];
    let mut offset = 0;
    while offset < frames {
        let count = 4096.min(frames - offset);
        for (i, x) in chunk.iter_mut().take(count).enumerate() {
            let phase = 2.0 * PI * 1000.0 * (i + offset) as f64 / rate as f64;
            *x = amplitude * phase.sin() as f32;
        }
        assert!(meter.add(&chunk[..count]));
        offset += count;
    }
}

#[test]
fn cpp_loudness_boundaries() {
    for rate in [8000u32, 44100, 48000, 96000, 192000] {
        let mut m = LoudnessMeter::new(rate, 1).unwrap();
        feed(&mut m, rate, rate as usize, 0.1);
        let r = m.finish().unwrap();
        assert!(r.lufs.is_finite() && r.lufs > -25.0 && r.lufs < -18.0);
        assert!((r.true_peak_dbtp + 20.0).abs() < 0.5);
    }
    for frames in [3199usize, 3200] {
        let mut m = LoudnessMeter::new(8000, 1).unwrap();
        feed(&mut m, 8000, frames, 0.1);
        assert_eq!(m.finish().is_some(), frames == 3200);
    }
    let mut silent = LoudnessMeter::new(48000, 1).unwrap();
    feed(&mut silent, 48000, 48000, 0.0);
    assert!(silent.finish().is_none());
    for frames in [4096usize, 4097] {
        let mut m = LoudnessMeter::new(48000, 1).unwrap();
        let input = vec![0.1f32; frames];
        assert_eq!(m.add(&input), frames == 4096);
        assert!(m.finish().is_none());
    }
    for invalid in [32.01f32, -32.01, f32::INFINITY] {
        let mut m = LoudnessMeter::new(48000, 1).unwrap();
        assert!(!m.add(&[invalid]));
        assert!(m.finish().is_none());
    }
}

#[test]
fn cpp_loudness_scan_stereo_and_second_finish() {
    for _ in 0..12 {
        let mut m = LoudnessMeter::new(48000, 2).unwrap();
        let mut samples = [0.0f32; 960];
        for i in 0..480 {
            samples[2 * i] = (0.1 * (2.0 * PI * 1000.0 * i as f64 / 48000.0).sin()) as f32;
            samples[2 * i + 1] = -samples[2 * i];
        }
        for _ in 0..200 {
            assert!(m.add(&samples));
        }
        let r = m.finish().unwrap();
        assert!((r.lufs + 20.0).abs() < 0.15 && (r.true_peak_dbtp + 20.0).abs() < 0.15);
        assert!(m.finish().is_none());
    }
}

fn measured(channels: usize) -> (f64, f64) {
    let mut m = LoudnessMeter::new(48000, channels).unwrap();
    let mut chunk = vec![0.0f32; 4096 * channels];
    let total = 48000 * 5;
    let mut offset = 0;
    while offset < total {
        let count = 4096.min(total - offset);
        for i in 0..count {
            let amplitude = if offset + i < 48000 * 2 { 0.01 } else { 0.2 };
            let phase = 2.0 * PI * 1000.0 * (i + offset) as f64 / 48000.0;
            let s = (amplitude * phase.sin()) as f32;
            for c in 0..channels {
                chunk[i * channels + c] = s;
            }
        }
        assert!(m.add(&chunk[..count * channels]));
        offset += count;
    }
    let r = m.finish().unwrap();
    (r.lufs, r.true_peak_dbtp)
}

#[test]
fn cpp_mono_is_as_loud_as_it_plays() {
    let (mono, mono_peak) = measured(1);
    let (stereo, stereo_peak) = measured(2);
    assert!((mono - stereo).abs() < 0.11);
    assert!((mono_peak - stereo_peak).abs() < 0.01);
    assert!((stereo + 13.98).abs() < 0.3);
}

#[test]
fn cpp_loudness_refusals_and_threads() {
    assert!(LoudnessMeter::new(0, 2).is_none());
    assert!(LoudnessMeter::new(192001, 2).is_none());
    assert!(LoudnessMeter::new(48000, 6).is_none());
    let mut m = LoudnessMeter::new(48000, 1).unwrap();
    assert!(!m.add(&[f32::NAN]));
    assert!(m.finish().is_none());
    // The C++ test's four threads creating and reading meters at once: the Rust tables are
    // built once behind a OnceLock, so concurrent meters need no lock.
    let threads: Vec<_> = (0..4)
        .map(|_| std::thread::spawn(cpp_loudness_scan_stereo_and_second_finish))
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

// ---- Our own checks ----

/// Gain of the whole equalizer at `freq`, from a steady sine (energy ratio, settled part).
fn eq_gain_db(s: EqSettings, rate: u32, freq: f64) -> f64 {
    let mut e = eq(rate, 1, s);
    let n = rate as usize * 2;
    let mut x: Vec<f32> = (0..n).map(|i| sine(0.05, freq, i, rate as f64)).collect();
    let input = x.clone();
    e.process_f32(&mut x);
    let lat = e.latency_frames();
    let (mut ei, mut eo) = (0.0, 0.0);
    for i in n / 2..n - lat {
        ei += (input[i] as f64).powi(2);
        eo += (x[i + lat] as f64).powi(2);
    }
    10.0 * (eo / ei).log10()
}

#[test]
fn band_responses_measured_with_sines_match_the_ui_curve() {
    for rate in [44100u32, 48000, 96000] {
        for (band, freq) in BAND_FREQUENCIES.iter().enumerate() {
            if *freq as f64 >= rate as f64 * 0.45 {
                continue;
            }
            for db in [-1200, 900] {
                let mut levels = [0; 10];
                levels[band] = db;
                let s = settings(true, levels, 0, 0);
                let mut curve = [0.0f32; 3];
                let f = *freq as f32;
                let freqs = [f, f / 3.0, (f * 3.0).min(rate as f32 * 0.45)];
                let headroom = equalizer::frequency_response(
                    rate as i32,
                    true,
                    &levels,
                    0,
                    &freqs,
                    &mut curve,
                );
                assert_eq!(headroom, (db.max(0) as f32 / 100.0).min(2.0));
                for (f, want) in freqs.iter().zip(curve) {
                    let got = eq_gain_db(s, rate, *f as f64);
                    assert!(
                        (got - want as f64).abs() < 0.05,
                        "{rate} Hz band {freq} {db}: {f} Hz {got} vs {want}"
                    );
                }
                // At the centre the bell gives its gain, less the static headroom.
                let centre = db as f64 / 100.0 - headroom as f64;
                assert!((curve[0] as f64 - centre).abs() < 0.02);
            }
        }
        // Bass shelf: +9 dB well below 100 Hz (less the 2 dB headroom), flat far above.
        let s = settings(true, [0; 10], 1000, 0);
        assert!((eq_gain_db(s, rate, 25.0) - 7.0).abs() < 0.3);
        assert!((eq_gain_db(s, rate, 8000.0) + 2.0).abs() < 0.05);
    }
}

#[test]
fn impulse_response_is_finite_and_decays() {
    let mut e = eq(48000, 2, settings(true, levels_all(1500), 1000, 0));
    let lat = e.latency_frames();
    let mut x = vec![0.0f32; 48000 * 2];
    x[0] = 0.5;
    x[1] = -0.5;
    e.process_f32(&mut x);
    assert!(
        x[..lat * 2].iter().all(|v| *v == 0.0),
        "the delay comes first"
    );
    assert!(x[lat * 2] != 0.0);
    let tail = x[40000 * 2..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(tail < 1e-6, "decays ({tail})");
    for i in 0..48000 {
        assert_eq!(x[2 * i], -x[2 * i + 1], "linked, sign-symmetric channels");
    }
}

#[test]
fn tone_change_crossfades_over_20_ms() {
    let rate = 48000u32;
    let mut a = eq(rate, 1, settings(true, [0; 10], 0, 0));
    let mut x: Vec<f32> = (0..rate as usize)
        .map(|i| sine(0.3, 1000.0, i, rate as f64))
        .collect();
    a.process_f32(&mut x[..24000]);
    let mut levels = [0; 10];
    levels[5] = -1500; // 1 kHz down 15 dB
    a.set_settings(&settings(true, levels, 0, 0));
    a.process_f32(&mut x[24000..]);
    let lat = a.latency_frames();
    let peak = |r: std::ops::Range<usize>| x[r].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let (before, after) = (
        peak(lat + 20000..lat + 23000),
        peak(lat + 30000..lat + 40000),
    );
    assert!((before - 0.3).abs() < 1e-3);
    assert!((20.0 * (after as f64 / 0.3).log10() + 15.0).abs() < 0.1);
    // Smooth: no step larger than the sine's own slope allows.
    let slope = 0.3 * 2.0 * PI * 1000.0 / rate as f64;
    for i in lat + 23900..lat + 25200 {
        assert!(((x[i] - x[i - 1]).abs() as f64) < slope * 1.05);
    }
}

#[test]
fn nan_inf_and_subnormal_inputs() {
    for tone in [false, true] {
        let mut e = eq(44100, 2, settings(tone, levels_all(600), 500, -300));
        let lat = e.latency_frames();
        let mut x = vec![0.25f32; 4000 * 2];
        x[100] = f32::NAN;
        x[101] = f32::INFINITY;
        x[300] = f32::NEG_INFINITY;
        x[500] = f32::from_bits(1);
        x[501] = -f32::from_bits(0x7f_ffff);
        e.process_f32(&mut x);
        assert!(
            x.iter().all(|v| v.is_finite() && v.abs() <= 1.0),
            "non-finite reads as 0"
        );
        assert!(
            x.iter().all(|v| !v.is_subnormal()),
            "flush-to-zero: no subnormal output"
        );
        if !tone {
            // The level is ramping down from unity at first; compare against a clean stream.
            let mut clean = eq(44100, 2, settings(tone, levels_all(600), 500, -300));
            let mut y = vec![0.25f32; 4000 * 2];
            y[100] = 0.0;
            y[101] = 0.0;
            y[300] = 0.0;
            y[500] = 0.0;
            y[501] = -0.0;
            clean.process_f32(&mut y);
            assert_eq!(x, y);
            assert_eq!(x[100 + lat * 2], 0.0);
        }
    }
}

#[test]
fn silence_stays_exactly_silent_and_tails_flush() {
    let mut e = eq(48000, 2, settings(true, levels_all(1500), 1000, -1000));
    let mut x = vec![0.0f32; 48000 * 2];
    e.process_f32(&mut x);
    assert!(x.iter().all(|v| *v == 0.0));
    let mut burst: Vec<f32> = (0..4800 * 2)
        .map(|i| sine(0.5, 60.0, i / 2, 48000.0))
        .collect();
    e.process_f32(&mut burst);
    let mut quiet = vec![0.0f32; 480000 * 2];
    e.process_f32(&mut quiet);
    assert!(quiet[quiet.len() - 1000..].iter().all(|v| *v == 0.0));
}

#[test]
fn extreme_gains_are_limited() {
    for rate in [8000u32, 44100, 192000, 768000] {
        let mut e = eq(rate, 2, settings(true, levels_all(9999), 99999, 0));
        let mut x: Vec<f32> = (0..rate as usize)
            .map(|i| sine(30.0, 40.0, i / 2, rate as f64))
            .collect();
        e.process_f32(&mut x);
        assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 0.944_061));
        let mut cut = eq(rate, 1, settings(true, levels_all(-9999), 0, -99999));
        let mut y = vec![0.5f32; 4096];
        cut.process_f32(&mut y);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 0.5));
    }
}

#[test]
fn every_channel_count_and_entry_point_agrees() {
    let s = settings(
        true,
        [300, -200, 100, 0, 400, -600, 0, 200, 900, -300],
        400,
        -450,
    );
    for ch in 1..=32usize {
        let frames = 3000;
        let input: Vec<f32> = (0..frames * ch)
            .map(|k| sine(0.4, 50.0 + 37.0 * (k % ch) as f64, k / ch, 48000.0))
            .collect();
        let mut a = eq(48000, ch, s);
        let mut x = input.clone();
        a.process_f32(&mut x);
        let mut b = eq(48000, ch, s);
        let mut planes: Vec<Vec<f32>> = (0..ch)
            .map(|c| (0..frames).map(|i| input[i * ch + c]).collect())
            .collect();
        let mut refs: Vec<&mut [f32]> = planes.iter_mut().map(|p| p.as_mut_slice()).collect();
        b.process_planar(&mut refs);
        for i in 0..frames {
            for c in 0..ch {
                assert_eq!(x[i * ch + c].to_bits(), planes[c][i].to_bits());
            }
        }
    }
    assert!(Equalizer::new(48000, 33).is_none());
    assert!(Equalizer::new(48000, 0).is_none());
    assert!(Equalizer::new(0, 2).is_none());
    assert!(Equalizer::new(768001, 2).is_none());
    assert!(Equalizer::new(1, 1).is_some());
}

#[test]
fn misuse_never_panics() {
    let mut e = eq(48000, 2, EqSettings::default());
    e.process_f32(&mut []);
    e.process_f32(&mut [0.5]); // less than a frame
    let mut odd = [0.5f32; 5]; // trailing half frame left alone
    e.process_f32(&mut odd);
    assert_eq!(odd[4], 0.5);
    e.process_planar(&mut []);
    let mut one = [0.0f32; 4];
    e.process_planar(&mut [&mut one]); // too few planes
    assert_eq!(
        e.render_s16(&[1, 2, 3, 4], &mut [0; 2]),
        0,
        "output too small: nothing done"
    );
    assert_eq!(e.render_s16_to_f32(&[1, 2], &mut []), 0);
    assert_eq!(e.drain_s16(&mut []), 0);
    assert_eq!(e.drain_f32(&mut [0.0]), 0);
    let mut m = LoudnessMeter::new(48000, 2).unwrap();
    assert!(!m.add(&[0.1, 0.1, 0.1]), "partial frame");
    assert!(!m.add(&[0.1, 0.1]), "poisoned");
}

fn to_pcm(x: &[f32]) -> Vec<i16> {
    x.iter()
        .map(|v| {
            if v.is_finite() {
                (v.clamp(-1.0, 1.0) * 32767.0) as i16
            } else {
                0
            }
        })
        .collect()
}

#[test]
fn idle_fast_path_changes_nothing() {
    // Every entry point, with signals that enter and leave the fast path (loud peaks, NaN,
    // subnormals, fades, level and tone changes, drains), with and without the shortcut.
    let mut seed = 99u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..40 {
        let rate = [8000u32, 44100, 48000, 96000][round % 4];
        let ch = 1 + round % 3;
        let mut fast = Equalizer::new(rate, ch).unwrap();
        let mut slow = Equalizer::new(rate, ch).unwrap();
        slow.idle_fast_path = false;
        let mut produced = (Vec::new(), Vec::new());
        for step in 0..60 {
            let r = rnd();
            let s = match r % 9 {
                0 => Some(settings(true, levels_all(((r >> 8) % 600) as i32), 0, 0)),
                1 => Some(settings(false, [0; 10], 0, -(((r >> 8) % 3000) as i32))),
                2 | 3 => Some(EqSettings::default()),
                _ => None,
            };
            for (e, out) in [(&mut fast, &mut produced.0), (&mut slow, &mut produced.1)] {
                if let Some(s) = s {
                    e.set_settings(&s);
                }
                if step == 0 || r % 23 == 0 {
                    e.reset();
                }
                if r % 17 == 0 {
                    e.fade_in();
                }
                let frames = 1 + (r >> 20) as usize % 3000;
                let x: Vec<f32> = (0..frames * ch)
                    .map(|k| {
                        let v = sine(0.9, 330.0, k / ch + step * 3000, rate as f64);
                        match (r >> 40) % 11 {
                            0 if k == 3 => f32::NAN,
                            1 if k % 50 == 0 => 1.5,
                            2 if k == 7 => f32::from_bits(5),
                            3 => 0.0,
                            _ => v,
                        }
                    })
                    .collect();
                match (r >> 33) % 4 {
                    0 => {
                        let mut x = x;
                        e.process_f32(&mut x);
                        out.extend(x.iter().map(|v| v.to_bits()));
                    }
                    1 => {
                        let pcm = to_pcm(&x);
                        let mut o = vec![0i16; pcm.len()];
                        let n = e.render_s16(&pcm, &mut o);
                        out.extend(o[..n * ch].iter().map(|v| *v as u32));
                    }
                    2 => {
                        let pcm = to_pcm(&x);
                        let mut o = vec![0.0f32; pcm.len()];
                        let n = e.render_s16_to_f32(&pcm, &mut o);
                        out.extend(o[..n * ch].iter().map(|v| v.to_bits()));
                    }
                    _ => {
                        let mut o = vec![0.0f32; 500 * ch];
                        let n = e.drain_f32(&mut o);
                        out.extend(o[..n * ch].iter().map(|v| v.to_bits()));
                    }
                }
                out.push(e.current_level().to_bits() as u32);
                out.push(e.take_peak_level().to_bits() as u32);
            }
        }
        assert!(produced.0 == produced.1, "round {round}");
    }
}

#[test]
fn bypass_takes_the_fast_path() {
    let mut e = eq(44100, 2, settings(true, [0; 10], 0, 0));
    let mut x: Vec<f32> = (0..2000 * 2)
        .map(|i| sine(0.9, 440.0, i / 2, 44100.0))
        .collect();
    e.process_f32(&mut x);
    assert!(
        e.limiter_idle(),
        "flat tone at unity level: the limiter rests"
    );
    let mut loud = vec![1.5f32; 100];
    e.process_f32(&mut loud);
    assert!(!e.limiter_idle(), "an over leaves the shortcut");
}

// ---- Loudness: synthetic EBU Tech 3341 style cases ----

fn tone_frames(rate: u32, ch: usize, seconds: f64, dbfs: f64, start: usize) -> Vec<f32> {
    let n = (rate as f64 * seconds).round() as usize;
    let amplitude = 10f64.powf(dbfs / 20.0);
    let mut v = vec![0.0f32; n * ch];
    for i in 0..n {
        let s = (amplitude * (2.0 * PI * 1000.0 * (i + start) as f64 / rate as f64).sin()) as f32;
        for c in 0..ch {
            v[i * ch + c] = s;
        }
    }
    v
}

fn lufs_of(rate: u32, ch: usize, parts: &[(f64, f64)]) -> f64 {
    let mut m = LoudnessMeter::new(rate, ch).unwrap();
    let mut start = 0;
    for &(seconds, dbfs) in parts {
        let v = tone_frames(rate, ch, seconds, dbfs, start);
        start += v.len() / ch;
        assert!(m.add_all(&v));
    }
    m.finish().unwrap().lufs
}

#[test]
fn tech3341_steady_tones() {
    // Cases 1 and 2: a 1 kHz stereo sine at -23 / -33 dBFS per channel reads -23 / -33 LUFS.
    for rate in [
        8000u32, 11025, 22050, 32000, 44100, 48000, 88200, 96000, 176400, 192000,
    ] {
        let a = lufs_of(rate, 2, &[(20.0, -23.0)]);
        let b = lufs_of(rate, 2, &[(20.0, -33.0)]);
        assert!((a + 23.0).abs() < 0.1, "{rate}: {a}");
        assert!((b + 33.0).abs() < 0.1, "{rate}: {b}");
    }
}

#[test]
fn tech3341_gating_cases() {
    // Case 3: -36 / -23 / -36 dBFS for 10 / 60 / 10 s: -23 LUFS (relative gate).
    let l = lufs_of(48000, 2, &[(10.0, -36.0), (60.0, -23.0), (10.0, -36.0)]);
    assert!((l + 23.0).abs() < 0.1, "{l}");
    // Case 4: -72 / -36 / -23 / -36 / -72: -23 LUFS (absolute gate too).
    let parts = [
        (10.0, -72.0),
        (10.0, -36.0),
        (60.0, -23.0),
        (10.0, -36.0),
        (10.0, -72.0),
    ];
    let l = lufs_of(48000, 2, &parts);
    assert!((l + 23.0).abs() < 0.1, "{l}");
    // Case 5: -26 / -20 / -26 dBFS for 20 / 20.1 / 20 s: -23 LUFS.
    let l = lufs_of(48000, 2, &[(20.0, -26.0), (20.1, -20.0), (20.0, -26.0)]);
    assert!((l + 23.0).abs() < 0.1, "{l}");
    // Everything below the absolute gate: no measurement.
    let mut m = LoudnessMeter::new(48000, 2).unwrap();
    assert!(m.add_all(&tone_frames(48000, 2, 5.0, -75.0, 0)));
    assert!(m.finish().is_none());
}

#[test]
fn block_sizes_do_not_change_the_result() {
    for rate in [44100u32, 96000, 192000] {
        let sig: Vec<f32> = (0..rate as usize * 6 * 2)
            .map(|k| {
                let t = (k / 2) as f64 / rate as f64;
                let tone = 0.3 * (2.0 * PI * 200.0 * t).sin() + 0.1 * (2.0 * PI * 3100.0 * t).sin();
                (tone * if t % 2.0 < 1.0 { 1.0 } else { 0.2 }) as f32
            })
            .collect();
        let mut results = Vec::new();
        for block in [1usize, 7, 480, 1000, 4095, 4096] {
            let mut m = LoudnessMeter::new(rate, 2).unwrap();
            for chunk in sig.chunks(block * 2) {
                assert!(m.add(chunk));
            }
            let r = m.finish().unwrap();
            results.push((r.lufs.to_bits(), r.true_peak_dbtp.to_bits()));
        }
        assert!(
            results.windows(2).all(|w| w[0] == w[1]),
            "{rate}: {results:?}"
        );
    }
}

#[test]
fn true_peak_sees_intersample_overs() {
    // A sine at fs/4 phased 45 degrees: every sample is at 0.707 of the peak.
    let rate = 48000u32;
    let v: Vec<f32> = (0..rate as usize * 2)
        .flat_map(|i| {
            let s = (0.5 * (2.0 * PI * (i as f64) / 4.0 + PI / 4.0).sin()) as f32;
            [s, s]
        })
        .collect();
    let mut m = LoudnessMeter::new(rate, 2).unwrap();
    assert!(m.add_all(&v));
    let r = m.finish().unwrap();
    let sample_peak_db = 20.0 * (0.5f64 * 0.5f64.sqrt()).log10();
    assert!(
        r.true_peak_dbtp > sample_peak_db + 2.5,
        "{} vs {}",
        r.true_peak_dbtp,
        sample_peak_db
    );
    assert!((r.true_peak_dbtp - 20.0 * 0.5f64.log10()).abs() < 0.3);
}

#[test]
fn loudness_rate_limits() {
    assert!(LoudnessMeter::new(7999, 1).is_none());
    assert!(LoudnessMeter::new(8000, 1).is_some());
    assert!(LoudnessMeter::new(192000, 2).is_some());
    assert!(LoudnessMeter::new(48000, 0).is_none());
    assert!(LoudnessMeter::new(48000, 3).is_none());
}

#[test]
fn limiter_running_sum_after_limiting() {
    // After an over, the limiter's running sum of gains is not re-normalised: report where it
    // lands, and check the idle shortcut comes back either way.
    let mut drifted = 0;
    for burst in 1..40 {
        let mut e = eq(48000, 2, EqSettings::default());
        // Three seconds: a deep over takes over a second of 100 ms release to reach the snap.
        let mut x: Vec<f32> = (0..3 * 48000 * 2)
            .map(|i| {
                let t = i / 2;
                let a = if (1000..1000 + burst * 37).contains(&t) {
                    1.0 + burst as f64 * 0.37
                } else {
                    0.5
                };
                sine(a, 97.0, t, 48000.0)
            })
            .collect();
        e.process_f32(&mut x);
        let (gain, offset) = e.limiter_state();
        if offset != 0.0 {
            drifted += 1;
            assert!(gain <= 1.0 && gain > 1.0 - 1e-12, "{gain}");
        }
        assert!(e.limiter_idle(), "burst {burst}: back at rest");
    }
    println!("running sum off by a rounding residue after {drifted} of 39 limiting episodes");
}
