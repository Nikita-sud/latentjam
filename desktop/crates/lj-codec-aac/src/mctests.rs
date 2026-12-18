// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Multichannel tests over streams written here bit by bit (a test-only AAC-LC writer: channel
//! elements with silent, noise or single-line spectra): every channel configuration's element
//! order against the canonical output order, a program config element in the configuration and
//! in band, the LFE element, coupling channel elements (their targets), and SBR with one tool
//! per element.

use std::io::Cursor;

use lj_core::channel_layout::speaker::*;
use lj_core::{ChannelLayout, Decoder, MatrixMixdown};

use crate::core::{FrameDecoder, FrameError, MAX_OUTPUT};
use crate::tests::{noise_channel, put_spectral, sf_row, BitWriter};

/// What one channel of an element carries.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Content {
    Silent,
    /// Noise substitution in the first 30 bands at this level.
    Noise(u32),
    /// One spectral line (coefficient 1 of band 0) of this quantised value, long window.
    Line(i32),
    /// Silent, but in eight short windows.
    ShortSilent,
}

fn put_channel(w: &mut BitWriter, c: Content) {
    match c {
        Content::Silent | Content::ShortSilent => {
            w.put(100, 8); // global gain
            w.put(0, 1);
            if c == Content::ShortSilent {
                w.put(2, 2); // EIGHT_SHORT_SEQUENCE
                w.put(0, 1);
                w.put(0, 4); // max_sfb
                w.put(0x7f, 7); // one group
            } else {
                w.put(0, 2);
                w.put(0, 1);
                w.put(0, 6); // max_sfb
                w.put(0, 1);
            }
            w.put(0, 1); // pulse
            w.put(0, 1); // tns
            w.put(0, 1); // gain control
        }
        Content::Noise(level) => noise_channel(w, 120, level, 30, true),
        Content::Line(v) => {
            w.put(160, 8);
            w.put(0, 1);
            w.put(0, 2);
            w.put(0, 1);
            w.put(1, 6); // max_sfb 1
            w.put(0, 1);
            w.put(11, 4); // escape book over band 0
            w.put(1, 5);
            w.code(sf_row(0)); // its scalefactor: the global gain
            w.put(0, 1);
            w.put(0, 1);
            w.put(0, 1);
            put_spectral(w, 11, &[0, v]);
            put_spectral(w, 11, &[0, 0]);
        }
    }
}

/// A channel element: 0 single, 1 pair (separate windows), 3 LFE.
fn put_element(w: &mut BitWriter, id: u32, tag: u32, a: Content, b: Content) {
    w.put(id, 3);
    w.put(tag, 4);
    if id == 1 {
        w.put(0, 1); // common_window
        put_channel(w, a);
        put_channel(w, b);
    } else {
        put_channel(w, a);
    }
}

/// The elements of a channel configuration, as (id, channels).
fn elements_of(config: u8) -> Vec<u32> {
    match config {
        1 => vec![0],
        2 => vec![1],
        3 => vec![0, 1],
        4 => vec![0, 1, 0],
        5 => vec![0, 1, 1],
        6 => vec![0, 1, 1, 3],
        7 => vec![0, 1, 1, 1, 3],
        11 => vec![0, 1, 1, 0, 3],
        12 => vec![0, 1, 1, 1, 3],
        _ => unreachable!(),
    }
}

/// One access unit of `ids` elements where element channel `active` (counted over the
/// elements' channels in order) carries `content` and every other channel is silent. Elements
/// get tags from `tags` when given.
fn access_unit(ids: &[u32], tags: Option<&[u32]>, active: usize, content: Content) -> Vec<u8> {
    let mut w = BitWriter::default();
    write_elements(&mut w, ids, tags, &|i| {
        if i == active {
            content
        } else {
            Content::Silent
        }
    });
    w.put(7, 3);
    w.align();
    w.bytes
}

fn write_elements(
    w: &mut BitWriter,
    ids: &[u32],
    tags: Option<&[u32]>,
    content: &dyn Fn(usize) -> Content,
) {
    let mut ch = 0;
    for (e, &id) in ids.iter().enumerate() {
        let tag = tags.map_or(0, |t| t[e]);
        let a = content(ch);
        let b = if id == 1 {
            content(ch + 1)
        } else {
            Content::Silent
        };
        put_element(w, id, tag, a, b);
        ch += if id == 1 { 2 } else { 1 };
    }
}

/// An AudioSpecificConfig: AAC-LC at rate index `rate`, channel configuration `config`; with
/// `sbr`, explicit HE-AAC signalling (object type 5) with the doubled rate.
pub(crate) fn asc(rate: u32, config: u32, sbr: bool) -> BitWriter {
    let mut w = BitWriter::default();
    if sbr {
        w.put(5, 5);
        w.put(rate, 4);
        w.put(config, 4);
        w.put(rate - 3, 4);
        w.put(2, 5);
    } else {
        w.put(2, 5);
        w.put(rate, 4);
        w.put(config, 4);
    }
    w.put(0, 3); // 1024 frames, no core coder, no extension
    w
}

struct PceSpec<'a> {
    front: &'a [(bool, u32)],
    side: &'a [(bool, u32)],
    back: &'a [(bool, u32)],
    lfe: &'a [u32],
    coupling: u32,
    matrix: Option<(u32, bool)>,
}

/// A program_config_element; its byte alignment counts from the start of `w`.
fn put_pce(w: &mut BitWriter, p: &PceSpec) {
    w.put(0, 4); // tag
    w.put(1, 2); // object type: LC
    w.put(4, 4); // 44.1 kHz
    w.put(p.front.len() as u32, 4);
    w.put(p.side.len() as u32, 4);
    w.put(p.back.len() as u32, 4);
    w.put(p.lfe.len() as u32, 2);
    w.put(1, 3); // one data element
    w.put(p.coupling, 4);
    w.put(1, 1); // mono mixdown element
    w.put(0, 4);
    w.put(0, 1);
    match p.matrix {
        Some((i, pseudo)) => {
            w.put(1, 1);
            w.put(i, 2);
            w.put(pseudo as u32, 1);
        }
        None => w.put(0, 1),
    }
    for list in [p.front, p.side, p.back] {
        for &(cpe, tag) in list {
            w.put(cpe as u32, 1);
            w.put(tag, 4);
        }
    }
    for &tag in p.lfe {
        w.put(tag, 4);
    }
    w.put(0, 4); // the data element's tag
    for _ in 0..p.coupling {
        w.put(0, 1);
        w.put(0, 4);
    }
    w.align();
    w.put(3, 8); // a comment of three bytes
    for b in b"abc" {
        w.put(*b as u32, 8);
    }
}

pub(crate) fn adts(config: u32, rate: u32, payload: &[u8]) -> Vec<u8> {
    let len = 7 + payload.len();
    let mut h = vec![
        0xff,
        0xf1,
        (1 << 6) | ((rate as u8) << 2) | ((config as u8) >> 2),
        (((config as u8) & 3) << 6) | ((len >> 11) & 3) as u8,
        (len >> 3) as u8,
        (((len & 7) << 5) | 0x1f) as u8,
        0xfc,
    ];
    h.extend_from_slice(payload);
    h
}

pub(crate) fn decoder(config: &[u8]) -> FrameDecoder {
    let mut d = FrameDecoder::new();
    assert!(d.configure(config), "configuration refused");
    d
}

/// Decodes `frames` copies of `unit` and returns the last frame's output.
pub(crate) fn decode_frames(d: &mut FrameDecoder, unit: &[u8], frames: usize) -> Vec<f32> {
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    for _ in 0..frames {
        d.decode(unit, &mut pcm).expect("frame decodes");
    }
    pcm.truncate(d.frame_samples() * d.channels());
    pcm
}

/// The output channels that are not all zero.
pub(crate) fn sounding(pcm: &[f32], channels: usize) -> Vec<usize> {
    (0..channels)
        .filter(|&c| pcm.iter().skip(c).step_by(channels).any(|&x| x != 0.0))
        .collect()
}

#[test]
fn every_configuration_puts_each_element_channel_on_its_speaker() {
    // Element channels in the order they are sent, and the canonical output channel of each.
    let cases: [(u8, &[usize]); 9] = [
        (1, &[0]),
        (2, &[0, 1]),
        (3, &[2, 0, 1]),                 // C, L R -> FL FR FC
        (4, &[2, 0, 1, 3]),              // C, L R, Cs -> FL FR FC BC
        (5, &[2, 0, 1, 3, 4]),           // C, L R, Ls Rs -> FL FR FC BL BR
        (6, &[2, 0, 1, 4, 5, 3]),        // + LFE -> FL FR FC LFE BL BR
        (7, &[2, 6, 7, 0, 1, 4, 5, 3]),  // C, Lc Rc, L R, Ls Rs, LFE -> FL FR FC LFE BL BR FLC FRC
        (11, &[2, 0, 1, 5, 6, 4, 3]),    // C, L R, Ls Rs, Cs, LFE -> FL FR FC LFE BC SL SR
        (12, &[2, 0, 1, 6, 7, 4, 5, 3]), // C, L R, Ls Rs, Lsr Rsr, LFE -> FL FR FC LFE BL BR SL SR
    ];
    for (config, expected) in cases {
        let ids = elements_of(config);
        let a = asc(4, config as u32, false);
        let channels = expected.len();
        for (active, &want) in expected.iter().enumerate() {
            let mut d = decoder(&a.bytes);
            assert_eq!(d.channels(), channels, "configuration {config}");
            let unit = access_unit(&ids, None, active, Content::Noise(256 + 40));
            let pcm = decode_frames(&mut d, &unit, 2);
            assert_eq!(
                sounding(&pcm, channels),
                [want],
                "configuration {config}, element channel {active}"
            );
        }
        let d = decoder(&a.bytes);
        let layout = d.channel_layout();
        assert_eq!(usize::from(layout.channels), channels);
        assert_eq!(
            layout.mask.count_ones() as usize,
            channels,
            "configuration {config}"
        );
    }
}

#[test]
fn the_multichannel_layouts_are_the_conventional_ones() {
    let layout = |c: u32| decoder(&asc(4, c, false).bytes).channel_layout();
    assert_eq!(layout(6), ChannelLayout::default_for(6));
    assert_eq!(layout(5), ChannelLayout::default_for(5));
    assert_eq!(layout(3), ChannelLayout::default_for(3));
    assert_eq!(
        layout(4).mask,
        FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER | BACK_CENTER
    );
    // 7 is the front-wide 7.1 of the 2005 table.
    assert_eq!(
        layout(7).mask,
        FRONT_LEFT
            | FRONT_RIGHT
            | FRONT_CENTER
            | LOW_FREQUENCY
            | BACK_LEFT
            | BACK_RIGHT
            | FRONT_LEFT_OF_CENTER
            | FRONT_RIGHT_OF_CENTER
    );
    assert_eq!(layout(11), ChannelLayout::default_for(7));
    assert_eq!(layout(12), ChannelLayout::default_for(8));
    for refused in [8u32, 9, 10, 13, 14, 15] {
        let a = asc(4, refused, false);
        assert!(
            !FrameDecoder::new().configure(&a.bytes),
            "configuration {refused}"
        );
        assert!(crate::config::refusal(&a.bytes).is_some());
    }
}

#[test]
fn elements_that_do_not_fit_the_configuration_damage_the_frame() {
    let a = asc(4, 6, false);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    // An element missing (no LFE), one too many, and a single element where a pair belongs.
    for ids in [&[0u32, 1, 1][..], &[0, 1, 1, 3, 0], &[0, 0, 1, 3]] {
        let mut d = decoder(&a.bytes);
        let unit = access_unit(ids, None, 0, Content::Noise(256 + 40));
        assert_eq!(
            d.decode(&unit, &mut pcm),
            Err(FrameError::Damaged),
            "{ids:?}"
        );
        assert!(pcm[..1024 * 6].iter().all(|&x| x == 0.0));
    }
}

#[test]
fn the_lfe_element_takes_long_windows_only() {
    let a = asc(4, 6, false);
    let mut d = decoder(&a.bytes);
    let mut w = BitWriter::default();
    write_elements(&mut w, &[0, 1, 1], None, &|_| Content::Silent);
    put_element(&mut w, 3, 0, Content::ShortSilent, Content::Silent);
    w.put(7, 3);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    assert_eq!(d.decode(&w.bytes, &mut pcm), Err(FrameError::Damaged));
    // A single channel element may switch to short windows.
    let mut w = BitWriter::default();
    put_element(&mut w, 0, 0, Content::ShortSilent, Content::Silent);
    write_elements(&mut w, &[1, 1, 3], None, &|_| Content::Silent);
    w.put(7, 3);
    assert!(d.decode(&w.bytes, &mut pcm).is_ok());
    // A spectral line in the LFE reaches the LFE output only.
    let unit = access_unit(&[0, 1, 1, 3], None, 5, Content::Line(20));
    let pcm = decode_frames(&mut d, &unit, 2);
    assert_eq!(sounding(&pcm, 6), [3]);
}

const PCE_51: PceSpec = PceSpec {
    front: &[(false, 1), (true, 2)],
    side: &[],
    back: &[(true, 3)],
    lfe: &[4],
    coupling: 1,
    matrix: Some((1, true)),
};

#[test]
fn a_program_config_element_in_the_configuration_names_the_elements() {
    let mut w = asc(4, 0, false);
    put_pce(&mut w, &PCE_51);
    let mut d = decoder(&w.bytes);
    assert_eq!(d.channels(), 6);
    let pce = d.stream_config().pce.expect("the configuration's PCE");
    assert_eq!(
        (pce.channels(), pce.coupling_count, pce.mono_mixdown),
        (6, 1, Some(0))
    );
    let layout = d.channel_layout();
    assert_eq!(layout.mask, ChannelLayout::default_for(6).mask);
    assert_eq!(
        layout.matrix_mixdown,
        Some(MatrixMixdown {
            index: 1,
            pseudo_surround: true
        })
    );
    // The elements come in another order than the PCE lists them: the tags place them.
    let ids = [1u32, 3, 1, 0];
    let tags = [3u32, 4, 2, 1];
    // Element channels as sent: Ls Rs | LFE | L R | C.
    let expected = [4usize, 5, 3, 0, 1, 2];
    for (active, &want) in expected.iter().enumerate() {
        d.reset();
        let unit = access_unit(&ids, Some(&tags), active, Content::Noise(256 + 40));
        let pcm = decode_frames(&mut d, &unit, 2);
        assert_eq!(sounding(&pcm, 6), [want], "element channel {active}");
    }
}

/// An ADTS file of `frames` access units of channel configuration 0, each starting with an
/// in-band PCE; the centre carries noise.
fn inband_file(frames: usize) -> Vec<u8> {
    let mut file = Vec::new();
    for _ in 0..frames {
        let mut w = BitWriter::default();
        w.put(5, 3); // ID_PCE
        put_pce(&mut w, &PCE_51);
        write_elements(&mut w, &[0, 1, 1, 3], Some(&[1, 2, 3, 4]), &|i| {
            if i == 0 {
                Content::Line(20)
            } else {
                Content::Silent
            }
        });
        w.put(7, 3);
        w.align();
        file.extend_from_slice(&adts(0, 4, &w.bytes));
    }
    file
}

#[test]
fn an_in_band_program_config_element_names_the_elements_of_an_adts_stream() {
    let file = inband_file(10);
    let mut r = crate::reader_from(Cursor::new(file)).expect("opens");
    assert_eq!((r.channels(), r.sample_rate()), (6, 44100));
    assert_eq!(r.channel_layout().mask, 0x3F);
    assert!(r.channel_layout().matrix_mixdown.is_some());
    let mut buf = Vec::new();
    let mut frames = 0;
    while let Some(b) = r.read_block(&mut buf).unwrap() {
        assert_eq!(sounding(&buf, 6), [2], "block at {}", b.start);
        frames += b.frames;
    }
    assert_eq!(frames, 10 * 1024);
    assert_eq!(r.damaged_packets(), 0);
    // A seek before anything was played: the programme is known to the playing decoder.
    let mut r = crate::reader_from(Cursor::new(inband_file(10))).unwrap();
    assert_eq!(r.seek_frame(4000).unwrap(), 4000);
    let b = r.read_block(&mut buf).unwrap().unwrap();
    assert_eq!(b.start, 4000);
    assert_eq!(sounding(&buf, 6), [2]);
    let d = crate::AacDecoder::new(r);
    assert_eq!(d.format().channels, 6);
    assert_eq!(d.channel_layout().mask, 0x3F);
    // Configuration 0 with no program anywhere is refused.
    let mut w = BitWriter::default();
    write_elements(&mut w, &[0, 1, 1, 3], None, &|_| Content::Silent);
    w.put(7, 3);
    w.align();
    let unit = adts(0, 4, &w.bytes);
    let file: Vec<u8> = (0..6).flat_map(|_| unit.clone()).collect();
    assert!(crate::reader_from(Cursor::new(file)).is_err());
}

/// A coupling channel element with `targets` (is_cpe, both channels), switched independently
/// or not, whose own channel carries noise in four bands.
fn put_coupling(w: &mut BitWriter, independent: bool, targets: &[(bool, bool)]) {
    w.put(2, 3); // ID_CCE
    w.put(0, 4);
    w.put(independent as u32, 1);
    w.put(targets.len() as u32 - 1, 3);
    let mut lists = 0;
    for &(cpe, both) in targets {
        lists += 1;
        w.put(cpe as u32, 1);
        w.put(0, 4);
        if cpe {
            w.put(1, 1);
            w.put(both as u32, 1);
            if both {
                lists += 1;
            }
        }
    }
    w.put(0, 1); // cc_domain
    w.put(1, 1); // gain_element_sign
    w.put(2, 2); // gain_element_scale
    noise_channel(w, 120, 256 + 20, 4, true);
    for list in 1..lists {
        if independent {
            w.code(sf_row(3));
            continue;
        }
        let common = list % 2 == 1;
        w.put(common as u32, 1);
        if common {
            w.code(sf_row(-2));
        } else {
            for _ in 0..4 {
                w.code(sf_row(1)); // one per band that is not of the zero book
            }
        }
    }
}

#[test]
fn coupling_channel_elements_are_read_to_their_end_and_reach_only_their_targets() {
    // The coupling channels name the centre (tag 0) and the first pair of tag 0 (the front
    // pair): those channels change, the surrounds and the LFE do not. (The coupling channel's
    // own noise draws from the stream's one noise generator, so the left channel carries a line,
    // not noise.) The crate's coupling tests check what is added.
    let a = asc(4, 6, false);
    let plain = access_unit(&[0, 1, 1, 3], None, 1, Content::Line(20));
    let mut reference = decoder(&a.bytes);
    let want = decode_frames(&mut reference, &plain, 3);
    for (independent, targets) in [
        (false, &[(false, false)][..]),
        (false, &[(true, true), (false, false), (true, false)][..]),
        (true, &[(true, true), (false, false)][..]),
    ] {
        let mut w = BitWriter::default();
        write_elements(&mut w, &[0, 1], None, &|i| {
            if i == 1 {
                Content::Line(20)
            } else {
                Content::Silent
            }
        });
        put_coupling(&mut w, independent, targets);
        write_elements(&mut w, &[1, 3], None, &|_| Content::Silent);
        w.put(7, 3);
        w.align();
        let mut d = decoder(&a.bytes);
        let got = decode_frames(&mut d, &w.bytes, 3);
        assert_eq!(d.coupling_elements(), 3);
        // Every bit of the element was read: END comes right after it.
        assert_eq!(d.consumed_bits().div_ceil(8), w.bytes.len());
        let changed: Vec<usize> = (0..6)
            .filter(|&c| {
                got.iter()
                    .zip(&want)
                    .skip(c)
                    .step_by(6)
                    .any(|(x, y)| x != y)
            })
            .collect();
        let pair = targets.iter().any(|t| t.0);
        let single = targets.iter().any(|t| !t.0);
        let mut expected = Vec::new();
        if pair {
            expected.extend([0, 1]);
        }
        if single {
            expected.push(2);
        }
        expected.sort();
        assert_eq!(changed, expected, "{independent} {targets:?}");
    }
}

#[test]
fn sbr_runs_one_tool_per_element_with_the_same_delay_for_every_channel() {
    // Explicit HE-AAC, 22.05 kHz core with 44.1 kHz output, 5.1, no SBR data in the stream:
    // every channel goes through its element's filterbanks (the LFE's too) and comes out at
    // twice the rate.
    let a = asc(7, 6, true);
    let mut d = decoder(&a.bytes);
    assert_eq!(
        (d.channels(), d.sample_rate(), d.frame_samples()),
        (6, 44100, 2048)
    );
    assert!(d.doubled_rate());
    let mut w = BitWriter::default();
    write_elements(&mut w, &[0, 1, 1, 3], None, &|_| Content::Line(20));
    w.put(7, 3);
    w.align();
    let pcm = decode_frames(&mut d, &w.bytes, 3);
    assert_eq!(sounding(&pcm, 6), [0, 1, 2, 3, 4, 5]);
    // The same line in every channel: identical output, sample for sample.
    for frame in pcm.as_chunks::<6>().0 {
        assert!(frame.iter().all(|&x| x == frame[0]));
    }
    assert!(!d.parametric_stereo());
    // Only the centre: only the front centre sounds.
    let unit = access_unit(&[0, 1, 1, 3], None, 0, Content::Line(20));
    let mut d = decoder(&a.bytes);
    let pcm = decode_frames(&mut d, &unit, 3);
    assert_eq!(sounding(&pcm, 6), [2]);
}

#[test]
fn mono_and_stereo_still_decode_as_before() {
    // The element writer's mono and stereo frames match the configuration-1 and -2 paths: one
    // single element, one pair.
    let mut d = decoder(&asc(4, 1, false).bytes);
    let pcm = decode_frames(&mut d, &access_unit(&[0], None, 0, Content::Line(20)), 2);
    assert_eq!(sounding(&pcm, 1), [0]);
    assert_eq!(d.channel_layout(), ChannelLayout::default_for(1));
    let mut d = decoder(&asc(4, 2, false).bytes);
    let pcm = decode_frames(&mut d, &access_unit(&[1], None, 1, Content::Line(20)), 2);
    assert_eq!(sounding(&pcm, 2), [1]);
    // A mono SBR stream is two channels, as before.
    let d = decoder(&asc(7, 1, true).bytes);
    assert_eq!(d.channels(), 2);
    // An LFE element in a mono stream damages the frame.
    let mut d = decoder(&asc(4, 1, false).bytes);
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    assert_eq!(
        d.decode(&access_unit(&[3], None, 0, Content::Silent), &mut pcm),
        Err(FrameError::Damaged)
    );
}

/// A LOAS stream (ISO/IEC 14496-3, 1.7.3: AudioSyncStream over AudioMuxElement(1)) of `frames`
/// copies of `unit`, each with its own StreamMuxConfig (audioMuxVersion 0, one program and
/// layer, frameLengthType 0) carrying `config`.
fn loas(config: &BitWriter, unit: &[u8], frames: usize) -> Vec<u8> {
    let mut file = Vec::new();
    for _ in 0..frames {
        let mut w = BitWriter::default();
        w.put(0, 1); // useSameStreamMux
        w.put(0, 1); // audioMuxVersion
        w.put(1, 1); // allStreamsSameTimeFraming
        w.put(0, 6); // numSubFrames
        w.put(0, 4); // numProgram
        w.put(0, 3); // numLayer
        for &b in &config.bytes[..config.bits() / 8] {
            w.put(b as u32, 8);
        }
        let rest = config.bits() % 8;
        if rest > 0 {
            w.put(
                (config.bytes[config.bits() / 8] >> (8 - rest)) as u32,
                rest as u32,
            );
        }
        w.put(0, 3); // frameLengthType
        w.put(0xff, 8); // latmBufferFullness
        w.put(0, 1); // otherDataPresent
        w.put(0, 1); // crcCheckPresent
        let mut left = unit.len();
        while left >= 255 {
            w.put(255, 8);
            left -= 255;
        }
        w.put(left as u32, 8);
        for &b in unit {
            w.put(b as u32, 8);
        }
        w.align();
        let len = w.bytes.len();
        file.push(0x56);
        file.push(0xe0 | (len >> 8) as u8);
        file.push(len as u8);
        file.extend_from_slice(&w.bytes);
    }
    file
}

/// Which output channel ffmpeg's native AAC decoder (`aac_latm` over `aac`, a black box) puts each element channel of
/// every channel configuration on, by speaker name, against this decoder's layout: a second
/// opinion on the Table 1.19 order, not a conformance proof. Run with `--ignored --nocapture`;
/// needs ffmpeg and ffprobe, writes only temporary files.
#[test]
#[ignore]
fn channel_order_against_ffmpeg() {
    let Some(ff) = crate::cctests::ffmpeg() else {
        eprintln!("no ffmpeg");
        return;
    };
    let probe = ff.replace("ffmpeg", "ffprobe");
    // ffmpeg's layout names and their speakers, from `ffmpeg -layouts`.
    let table = std::process::Command::new(&ff)
        .args(["-hide_banner", "-layouts"])
        .output()
        .unwrap();
    let table = String::from_utf8_lossy(&table.stdout).to_string();
    let names = [
        ("FL", FRONT_LEFT),
        ("FR", FRONT_RIGHT),
        ("FC", FRONT_CENTER),
        ("LFE", LOW_FREQUENCY),
        ("BL", BACK_LEFT),
        ("BR", BACK_RIGHT),
        ("FLC", FRONT_LEFT_OF_CENTER),
        ("FRC", FRONT_RIGHT_OF_CENTER),
        ("BC", BACK_CENTER),
        ("SL", SIDE_LEFT),
        ("SR", SIDE_RIGHT),
    ];
    let speaker = |n: &str| names.iter().find(|x| x.0 == n).map(|x| x.1);
    let dir = std::env::temp_dir().join(format!("lj-order-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut differ = Vec::new();
    let mut refused = Vec::new();
    for config in [1u8, 2, 3, 4, 5, 6, 7, 11, 12] {
        let ids = elements_of(config);
        let ours = decoder(&asc(4, config as u32, false).bytes).channel_layout();
        let channels = ours.channels as usize;
        for active in 0..channels {
            // Each element of a kind its own tag, counted from 0 (ffmpeg wants them distinct).
            let tags: Vec<u32> = ids
                .iter()
                .enumerate()
                .map(|(i, id)| ids[..i].iter().filter(|x| *x == id).count() as u32)
                .collect();
            let unit = access_unit(&ids, Some(&tags), active, Content::Line(40));
            let output = dir.join("o.f32");
            // ADTS has three bits for the configuration, so the stream goes to ffmpeg as LOAS
            // (LATM), whose StreamMuxConfig carries a whole AudioSpecificConfig.
            let file = loas(&asc(4, config as u32, false), &unit, 4);
            let input = dir.join("o.loas");
            std::fs::write(&input, &file).unwrap();
            let o = std::process::Command::new(&probe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=channel_layout",
                    "-of",
                ])
                .args(["default=nw=1:nk=1"])
                .arg(&input)
                .output()
                .unwrap();
            let layout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            // `NAME           FL+FR+...` lines of the table; a layout ffmpeg names by its
            // speakers is taken as it is.
            let speakers: Vec<String> = table
                .lines()
                .find(|l| l.split_whitespace().next() == Some(layout.as_str()))
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or(&layout)
                .split('+')
                .map(String::from)
                .collect();
            let status = std::process::Command::new(&ff)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&input)
                .args(["-f", "f32le", "-c:a", "pcm_f32le"])
                .arg(&output)
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("configuration {config:>2}, element channel {active}: ffmpeg refused it");
                refused.push((config, active));
                continue;
            }
            let pcm: Vec<f32> = std::fs::read(&output)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            let theirs = sounding(&pcm, speakers.len());
            let theirs: Vec<String> = theirs.iter().map(|&c| speakers[c].clone()).collect();
            let mut d = decoder(&asc(4, config as u32, false).bytes);
            let mine = sounding(&decode_frames(&mut d, &unit, 2), channels);
            let mine: Vec<u32> = mine.iter().filter_map(|&c| ours.speaker(c)).collect();
            let theirs_bits: Vec<Option<u32>> = theirs.iter().map(|n| speaker(n)).collect();
            let name = |b: u32| names.iter().find(|x| x.1 == b).map_or("?", |x| x.0);
            eprintln!(
                "configuration {config:>2} ({layout}), element channel {active}: ours {:?}, ffmpeg {:?}",
                mine.iter().map(|&b| name(b)).collect::<Vec<_>>(),
                theirs
            );
            if theirs_bits != mine.iter().map(|&b| Some(b)).collect::<Vec<_>>() {
                differ.push((config, active));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("element channels on another speaker than ffmpeg's: {differ:?}");
    eprintln!("streams ffmpeg did not decode: {refused:?}");
}
