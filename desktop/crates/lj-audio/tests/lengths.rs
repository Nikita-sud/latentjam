// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The length the library shows of a file is the length the player gives it, and that is what
//! plays: for every kind of file, whole, cut short, and cut out of a longer stream.

use std::path::Path;

use lj_audio::{AppDecoders, OwnTagReader};
use lj_codec_vorbis::testenc as vorbis;
use lj_core::{DecoderFactory, TagReader};

/// Rounded down by the library (but for an MP3 with a LAME tag) and to the nearest by the player.
const ROUNDING: u64 = 1;
/// The library counts the encoder's delay and padding of AAC, which the player leaves out: under
/// three frames of 2048 samples at 44.1 kHz.
const PADDING: u64 = 140;
/// Where a file says no length, library and player agree on an estimate: an MP3's from its bit
/// rate (the frames here lack the odd padding byte), a Matroska file's without its last packet.
const ESTIMATE: u64 = 20;

fn fixture(name: &str) -> Vec<u8> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lj-analysis/tests/decoders/"
    );
    std::fs::read(format!("{dir}{name}")).unwrap()
}

/// What the library reads, what the player states, and what it plays, in ms.
fn lengths(dir: &Path, name: &str, bytes: &[u8]) -> (u64, Option<u64>, u64) {
    // No file name says more than the content.
    let path = dir.join("song");
    std::fs::write(&path, bytes).unwrap();
    let library = OwnTagReader.read(&path).map_or(0, |t| t.duration_ms);
    let mut d = (AppDecoders.open(&path)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let stated = d.duration_ms();
    let (mut frames, mut out) = (0u64, Vec::new());
    while let Ok(n @ 1..) = d.read(&mut out) {
        frames += n as u64;
    }
    (
        library,
        stated,
        frames * 1000 / u64::from(d.format().sample_rate),
    )
}

/// `format`: tag, channels, bits. The sizes are those of a file written to a pipe when `open`.
fn wave(tag: u16, channels: u16, bits: u16, samples: usize, open: Option<u32>) -> Vec<u8> {
    let align = channels * bits / 8;
    let data = vec![0u8; samples * usize::from(align)];
    let mut f = b"RIFF".to_vec();
    f.extend(open.unwrap_or(36 + data.len() as u32).to_le_bytes());
    f.extend(b"WAVEfmt \x10\0\0\0");
    f.extend(tag.to_le_bytes());
    f.extend(channels.to_le_bytes());
    f.extend(44_100u32.to_le_bytes());
    f.extend((44_100 * u32::from(align)).to_le_bytes());
    f.extend(align.to_le_bytes());
    f.extend(bits.to_le_bytes());
    f.extend(b"data");
    f.extend(open.unwrap_or(data.len() as u32).to_le_bytes());
    f.extend(data);
    f
}

fn aiff(samples: u32) -> Vec<u8> {
    let data = vec![0u8; samples as usize * 4];
    let mut f = b"FORM\0\0\0\0AIFFCOMM\0\0\0\x12\0\x02".to_vec();
    f.extend(samples.to_be_bytes());
    f.extend([0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    f.extend(b"SSND");
    f.extend((8 + data.len() as u32).to_be_bytes());
    f.extend([0; 8]);
    f.extend(data);
    f
}

/// Frames `from..60` of a FLAC stream of 4410 samples each, and its STREAMINFO.
fn flac_frames(from: u64, total: u64) -> (lj_codecs::flac::testenc::Info, Vec<Vec<u8>>) {
    use lj_codecs::flac::testenc::{frame, Assign, Header, Info, Kind, Sub};
    let info = Info {
        rate: 44_100,
        channels: 1,
        bits: 16,
        total,
        min_block: 4410,
        max_block: 4410,
        md5: [0; 16],
    };
    let frames = (from..60)
        .map(|number| {
            let h = Header {
                variable: false,
                number,
                rate_code: 0,
                rate: 0,
                size_code: 0,
                block_code: None,
            };
            let sub = Sub::new(Kind::Constant);
            frame(&h, Assign::Independent, 16, &[vec![5; 4410]], &[sub])
        })
        .collect();
    (info, frames)
}

fn flac(from: u64, total: u64) -> Vec<u8> {
    let (info, frames) = flac_frames(from, total);
    lj_codecs::flac::testenc::stream(&info, &[], &frames)
}

fn ogg_flac(from: u64, total: u64) -> Vec<u8> {
    let (info, frames) = flac_frames(from, total);
    let mut head = b"\x7FFLAC\x01\0\0\x01fLaC\0\0\0\x22".to_vec();
    head.extend(lj_codecs::flac::testenc::streaminfo(&info));
    let mut f = vorbis::page(2, 0, 9, 0, &[&head]);
    f.extend(vorbis::page(0, 0, 9, 1, &[&[0x84, 0, 0, 0]]));
    for (i, frame) in frames.iter().enumerate() {
        let end = (from as i64 + i as i64 + 1) * 4410;
        let last = if i + 1 == frames.len() { 4 } else { 0 };
        f.extend(vorbis::page(last, end, 9, 2 + i as u32, &[frame]));
    }
    f
}

/// Packets of 20 ms, `per_page` to a page, after 312 samples of pre-skip; positions from `shift`.
fn opus(packets: usize, per_page: usize, shift: i64) -> Vec<u8> {
    let head = b"OpusHead\x01\x01\x38\x01\x80\xBB\0\0\0\0\0";
    let mut f = vorbis::page(2, 0, 5, 0, &[head]);
    f.extend(vorbis::page(0, 0, 5, 1, &[b"OpusTags\0\0\0\0\0\0\0\0"]));
    let packet: &[u8] = &[31 << 3, 0];
    let mut at = 0;
    while at < packets {
        let n = per_page.min(packets - at);
        at += n;
        let last = if at == packets { 4 } else { 0 };
        let seq = 1 + at.div_ceil(per_page) as u32;
        f.extend(vorbis::page(
            last,
            at as i64 * 960 + shift,
            5,
            seq,
            &vec![packet; n],
        ));
    }
    f
}

fn vorbis_stream() -> vorbis::Stream {
    let cfg = vorbis::Config {
        channels: 2,
        rate: 8000,
        exps: [6, 8],
        residue_type: 2,
        couple: true,
    };
    vorbis::stream(cfg, 3, &[true; 300])
}

/// An Ogg file as it comes from joining a stream late: its header pages (those before `audio`),
/// then the pages from `audio + skip` on, `later` samples further on.
fn joined_late(ogg: &[u8], audio: usize, skip: usize, later: i64) -> Vec<u8> {
    let mut f = Vec::new();
    for (i, (a, b)) in vorbis::page_ranges(ogg).into_iter().enumerate() {
        let mut page = ogg[a..b].to_vec();
        if i >= audio {
            if i < audio + skip {
                continue;
            }
            let at = i64::from_le_bytes(page[6..14].try_into().unwrap());
            page[6..14].copy_from_slice(&(at + later).to_le_bytes());
        }
        f.extend(page);
    }
    vorbis::fix_crcs(&mut f);
    f
}

fn alac(o: &lj_codec_alac::testenc::Mp4Opts) -> Vec<u8> {
    let (cfg, packets) = alac_packets();
    lj_codec_alac::testenc::mp4(&cfg, &packets, &[4096; 25], o)
}

fn alac_packets() -> (lj_codec_alac::AlacConfig, Vec<Vec<u8>>) {
    use lj_codec_alac::testenc::{config, standard_layout, ElemOpts, Encoder};
    let cfg = config(4096, 16, 2, 44_100);
    let packet = Encoder::new(cfg).frame(&[0; 4096 * 2], &standard_layout(2), &|_| {
        ElemOpts::default()
    });
    (cfg, vec![packet; 25])
}

/// The file with the length in its movie header replaced.
fn movie_length(mut m4a: Vec<u8>, units: u32) -> Vec<u8> {
    let at = m4a.windows(4).position(|w| w == b"mvhd").unwrap() + 4;
    m4a[at + 16..at + 20].copy_from_slice(&units.to_be_bytes());
    m4a
}

/// `n` MPEG-1 Layer III frames at 128 kbit/s, 44.1 kHz, with nothing in them.
fn mp3(n: usize) -> Vec<u8> {
    let mut f = vec![0u8; 417];
    f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0]);
    f.repeat(n)
}

fn mp3_counted(n: u32) -> Vec<u8> {
    let mut f = mp3(1);
    f[36..44].copy_from_slice(b"Info\0\0\0\x01");
    f[44..48].copy_from_slice(&n.to_be_bytes());
    f.extend(mp3(n as usize));
    f
}

/// The same, its bytes counted too.
fn mp3_with_bytes(n: u32) -> Vec<u8> {
    let mut f = mp3_counted(n);
    let len = f.len() as u32;
    f[43] = 3;
    f[48..52].copy_from_slice(&len.to_be_bytes());
    f
}

/// `n` frames of the same kind, but of 48 kHz.
fn mp3_48k(n: usize) -> Vec<u8> {
    let mut f = vec![0u8; 384];
    f[..4].copy_from_slice(&[0xFF, 0xFB, 0x94, 0]);
    f.repeat(n)
}

/// `n` frames of the same kind, but mono.
fn mp3_mono(n: usize) -> Vec<u8> {
    let mut f = mp3(1);
    f[3] = 0xC0;
    f.repeat(n)
}

fn matroska(duration_ns: Option<u64>) -> Vec<u8> {
    use lj_mkv::mux::{mux, MuxPacket, MuxTrack, Options};
    let mut t = MuxTrack::audio("A_PCM/INT/LIT", Vec::new(), 48_000.0, 2);
    t.bit_depth = Some(16);
    let packets: Vec<MuxPacket> = (0..100)
        .map(|i| MuxPacket {
            ts_ns: i * 20_000_000,
            data: vec![0; 960 * 4],
            discard_padding_ns: 0,
        })
        .collect();
    let o = Options {
        duration_ns,
        ..Options::default()
    };
    mux(&t, &packets, &o)
}

#[test]
fn the_library_and_the_player_agree_on_every_length() {
    use lj_codec_alac::testenc::Mp4Opts;
    let half = |f: Vec<u8>| f[..f.len() / 2].to_vec();
    let tagged = |f: Vec<u8>| [&b"ID3\x04\0\0\0\0\0\x05tags."[..], &f].concat();
    let vs = vorbis_stream();
    let vorbis_at = |shift| vorbis::mux(&vs, 7, 3, shift, None);
    let fragments = |per| {
        alac(&Mp4Opts {
            fragment: Some(per),
            ..Mp4Opts::default()
        })
    };
    let generated = lj_codec_mp3::testgen::corpus();
    let mut files: Vec<(&str, Vec<u8>, u64)> = vec![
        ("wav 16 bit", wave(1, 2, 16, 100_000, None), ROUNDING),
        ("wav 24 bit", wave(1, 2, 24, 100_000, None), ROUNDING),
        ("wav float", wave(3, 1, 32, 100_000, None), ROUNDING),
        (
            "wav never closed",
            wave(1, 2, 16, 100_000, Some(0)),
            ROUNDING,
        ),
        (
            "wav of a program that died",
            {
                let mut f = wave(1, 2, 16, 100_000, Some(0));
                f[4..8].copy_from_slice(&36u32.to_le_bytes());
                f
            },
            ROUNDING,
        ),
        ("wav to a pipe", wave(1, 2, 16, 100_000, Some(!0)), ROUNDING),
        ("wav cut", half(wave(1, 2, 16, 100_000, None)), ROUNDING),
        ("aiff", aiff(100_000), ROUNDING),
        ("aiff cut", half(aiff(100_000)), ROUNDING),
        ("flac", flac(0, 60 * 4410), ROUNDING),
        ("flac tagged", tagged(flac(0, 60 * 4410)), ROUNDING),
        ("flac no total", flac(0, 0), ROUNDING),
        ("flac tagged no total", tagged(flac(0, 0)), ROUNDING),
        ("flac joined late", flac(20, 0), ROUNDING),
        ("flac cut", flac(20, 60 * 4410), ROUNDING),
        ("flac cut short", half(flac(0, 60 * 4410)), ROUNDING),
        ("ogg flac", ogg_flac(0, 60 * 4410), ROUNDING),
        ("ogg flac no total", ogg_flac(0, 0), ROUNDING),
        ("ogg flac joined late", ogg_flac(20, 0), ROUNDING),
        ("vorbis", vorbis_at(0), ROUNDING),
        ("vorbis shifted", vorbis_at(5_000_000), ROUNDING),
        (
            "vorbis after another stream",
            [
                vorbis::page(2, 0, 99, 0, &[b"fishead\0\x03\0\0\0"]),
                vorbis_at(0),
            ]
            .concat(),
            ROUNDING,
        ),
        ("vorbis cut", half(vorbis_at(0)), ROUNDING),
        (
            "vorbis joined late",
            joined_late(&vorbis_at(0), 2, 20, 9_000_000),
            ROUNDING,
        ),
        (
            "vorbis, first pages lost",
            joined_late(&vorbis_at(0), 2, 20, 0),
            ROUNDING,
        ),
        (
            "vorbis chain",
            [vorbis_at(0), vorbis::mux(&vs, 8, 4, 0, None)].concat(),
            ROUNDING,
        ),
        ("opus", opus(500, 50, 0), ROUNDING),
        ("opus short pages", opus(50, 1, 0), ROUNDING),
        ("opus shifted", opus(500, 50, 48_000 * 600), ROUNDING),
        ("opus shifted short", opus(50, 1, 48_000 * 600), ROUNDING),
        ("opus cut", half(opus(500, 50, 0)), ROUNDING),
        (
            "opus joined late",
            joined_late(&opus(500, 50, 0), 2, 3, 48_000 * 60),
            ROUNDING,
        ),
        (
            "opus, first pages lost",
            joined_late(&opus(500, 50, 0), 2, 3, 0),
            ROUNDING,
        ),
        (
            "opus chain",
            [opus(500, 50, 0), opus(100, 50, 0)].concat(),
            ROUNDING,
        ),
        ("alac, no movie length", alac(&Mp4Opts::default()), ROUNDING),
        (
            "alac",
            movie_length(alac(&Mp4Opts::default()), 25 * 4096 * 1000 / 44_100),
            ROUNDING,
        ),
        (
            "alac, movie length unknown",
            movie_length(alac(&Mp4Opts::default()), !0),
            ROUNDING,
        ),
        ("alac in fragments", fragments(5), ROUNDING),
        // Some writers put the first fragment's length there.
        (
            "alac in fragments, one counted",
            movie_length(fragments(5), 464),
            ROUNDING,
        ),
        (
            "alac cut",
            half(movie_length(
                alac(&Mp4Opts::default()),
                25 * 4096 * 1000 / 44_100,
            )),
            ROUNDING,
        ),
        (
            "caf",
            {
                let (cfg, packets) = alac_packets();
                lj_codec_alac::testenc::caf(&cfg, &packets, 25 * 4096, 0, 0)
            },
            ROUNDING,
        ),
        ("alac file", fixture("alac-16.m4a"), ROUNDING),
        ("aac file", fixture("aac-lc.m4a"), PADDING),
        (
            "aac, no movie length",
            movie_length(fixture("aac-lc.m4a"), 0),
            ROUNDING,
        ),
        ("aac he file", fixture("aac-he.m4a"), PADDING),
        ("aac he v2 file", fixture("aac-he-v2.m4a"), PADDING),
        (
            "aac adts",
            lj_codec_aac::testenc::adts(&lj_codec_aac::testenc::stream(120, 5, Some(50))),
            ROUNDING,
        ),
        ("vorbis file", fixture("vorbis.ogg"), ROUNDING),
        ("opus file", fixture("opus-music.opus"), ROUNDING),
        ("mp3 file", fixture("mp3-128.mp3"), 0),
        ("mp3 vbr file", fixture("mp3-v0.mp3"), 0),
        ("mp3 no count", mp3(300), ESTIMATE),
        ("mp3 no count tagged", tagged(mp3(300)), ESTIMATE),
        ("mp3 counted", mp3_counted(300), ROUNDING),
        (
            "mp3 counted, cut short",
            half(mp3_with_bytes(300)),
            ROUNDING,
        ),
        ("mp3 file cut short", half(fixture("mp3-v0.mp3")), ROUNDING),
        (
            "mp3 counted, joined",
            [mp3_counted(300), mp3_counted(300)].concat(),
            ROUNDING,
        ),
        (
            "mp3 counted, joined to mono",
            [mp3_counted(300), mp3_mono(300)].concat(),
            ROUNDING,
        ),
        (
            "mp3 joined to another rate",
            [mp3(300), mp3_48k(300)].concat(),
            ROUNDING,
        ),
        ("matroska", matroska(Some(2_000_000_000)), ROUNDING),
        ("matroska, no duration", matroska(None), ESTIMATE),
        ("matroska file", fixture("aac-he.mkv"), PADDING),
    ];
    files.extend(generated.into_iter().map(|(n, f)| (n, f, ROUNDING)));

    let dir = std::env::temp_dir().join(format!("lj-lengths-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut wrong = Vec::new();
    for (name, bytes, within) in &files {
        let (library, stated, played) = lengths(&dir, name, bytes);
        // The player takes the library's length where its reader states none.
        let player = stated.unwrap_or(library);
        if library == 0 || library.abs_diff(player) > *within || player.abs_diff(played) > *within {
            wrong.push(format!(
                "{name}: library {library}, player {stated:?}, played {played}"
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The cache of a version that counted a trailing tag as sound: the length it gave a song stays,
/// so its sound vector does too (it is known by path, size, date and exact length).
#[test]
fn a_song_measured_with_its_tag_keeps_its_length() {
    let root = std::env::temp_dir().join(format!("lj-lengths-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (music, cache) = (root.join("music"), root.join("cache"));
    std::fs::create_dir_all(&music).unwrap();
    let mut song = mp3(5000);
    let mut tag = b"TAG".to_vec();
    tag.resize(128, 0);
    song.extend(tag);
    std::fs::write(music.join("a.mp3"), &song).unwrap();
    let folders = [music];
    let scan = || {
        let r = lj_core::library::scan(&folders, &cache, &OwnTagReader, &mut |_| {});
        r.tracks[0].duration_ms
    };
    let now = scan();
    let before = song.len() as u64 * 8 * 1000 / 128_000;
    assert_eq!(now + 8, before);
    let file = std::fs::read_dir(&cache).unwrap().next().unwrap().unwrap();
    let text = std::fs::read_to_string(file.path()).unwrap();
    let older = text
        .replace(
            &format!("\"duration_ms\":{now}"),
            &format!("\"duration_ms\":{before}"),
        )
        .replace(",\"read_anew\":true", "");
    assert_ne!(older, text);
    std::fs::write(file.path(), older).unwrap();
    assert_eq!((scan(), scan()), (before, before));
    let _ = std::fs::remove_dir_all(&root);
}
