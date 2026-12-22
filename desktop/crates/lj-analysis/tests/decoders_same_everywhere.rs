// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The decoders give the same samples on every machine: whole files, and what follows a seek,
//! have the digests written down here, which were taken on an Apple Silicon Mac. The decoders'
//! own tests compare their quick parts with plain ones on one machine; this compares machines,
//! file to samples.
//!
//! The files are made-up sound (`decoders/song.py`) coded by `decoders/make.sh`. The digests are
//! of every sample's bits, so a difference no one could hear fails too. That can come from the
//! system's C library, which the lossy decoders ask for sines, powers and exponentials: a failure
//! says whether its functions gave other numbers here, and how far the samples are.
//! After a change that is meant to move the samples, take the new numbers from the failed test.
//! Never take other numbers for one system: find out first what differs there.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use lj_analysis::audio::decode;
use lj_core::{Decoder, SeekWarmup};

struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn floats(&mut self, values: &[f32]) {
        for v in values {
            self.bytes(&v.to_bits().to_le_bytes());
        }
    }
}

/// What a file gives.
#[derive(PartialEq)]
struct Sound {
    name: &'static str,
    /// Digest of the file's own bytes: another one means another file, not another decoder.
    file: u64,
    rate: u32,
    channels: u16,
    /// Of the whole file.
    frames: usize,
    /// Every sample of the whole file.
    whole: u64,
    /// Every sample after each of three seeks on one decoder, with playback's warm-up.
    seeks: u64,
    /// The same with the analysis' warm-up (another one for AAC only).
    seeks_of_the_analysis: u64,
    /// The bits of a few samples of the whole file, from its start to its end: they tell how
    /// large a difference is.
    few: [u32; 12],
}

/// Everything from where the decoder is to the end.
fn rest(decoder: &mut dyn Decoder, what: &str) -> Vec<f32> {
    let channels = usize::from(decoder.format().channels);
    let (mut all, mut block) = (Vec::new(), Vec::new());
    loop {
        let frames = decoder
            .read(&mut block)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        if frames == 0 {
            return all;
        }
        assert_eq!(block.len(), frames * channels, "{what}: whole frames");
        all.extend_from_slice(&block);
    }
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/decoders")
}

fn decode(name: &'static str) -> Sound {
    let path = folder().join(name);
    let mut file = Fnv::new();
    file.bytes(&std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}")));
    let open = || {
        let opened = decode::open(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        opened.unwrap_or_else(|| panic!("{name}: no decoder")).0
    };

    let mut decoder = open();
    let format = decoder.format();
    let samples = rest(decoder.as_mut(), name);
    let frames = samples.len() / usize::from(format.channels);
    let mut whole = Fnv::new();
    whole.floats(&samples);
    let few = std::array::from_fn(|i| samples[(samples.len() - 1) * (2 * i + 1) / 24].to_bits());

    let ms = frames as u64 * 1000 / u64::from(format.sample_rate);
    // Forward, back, and close to the end; none on a border of blocks.
    let after_seeks = |warmup: SeekWarmup| {
        let mut decoder = open();
        decoder.set_seek_warmup(warmup);
        let mut digest = Fnv::new();
        for target in [ms * 2 / 5 + 3, ms / 7 + 1, ms - 90] {
            let what = format!("{name} from {target} ms");
            let landed = decoder
                .seek(target)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let samples = rest(decoder.as_mut(), &what);
            assert!(!samples.is_empty(), "{what}: sound to the end");
            digest.bytes(&landed.to_le_bytes());
            digest.bytes(&(samples.len() as u64).to_le_bytes());
            digest.floats(&samples);
        }
        digest.0
    };
    Sound {
        name,
        file: file.0,
        rate: format.sample_rate,
        channels: format.channels,
        frames,
        whole: whole.0,
        seeks: after_seeks(SeekWarmup::Full),
        seeks_of_the_analysis: after_seeks(SeekWarmup::Frozen),
        few,
    }
}

/// Digests of what the system's C library gives for arguments like those of the decoders' tables.
/// They judge nothing: a failure names those that are not the Mac's.
fn c_library() -> Vec<(&'static str, u64)> {
    fn f64s(f: impl Fn(f64) -> f64) -> u64 {
        let mut digest = Fnv::new();
        for i in 0..20_000 {
            digest.bytes(
                &f(std::hint::black_box(f64::from(i)))
                    .to_bits()
                    .to_le_bytes(),
            );
        }
        digest.0
    }
    fn f32s(f: impl Fn(f32) -> f32) -> u64 {
        let mut digest = Fnv::new();
        for i in 0..20_000 {
            digest.floats(&[f(std::hint::black_box(i as f32))]);
        }
        digest.0
    }
    let turn = std::f64::consts::PI / 4096.0;
    vec![
        ("sin", f64s(|x| (turn * (x + 0.5)).sin())),
        ("cos", f64s(|x| (turn * (x + 0.5)).cos())),
        ("atan", f64s(|x| (x * 0.00074).atan())),
        ("exp", f64s(|x| (-x * 0.001).exp())),
        ("log2", f64s(|x| ((x + 1.0) / 32.0).log2())),
        ("cbrt", f64s(f64::cbrt)),
        ("pow 4/3", f64s(|x| x.powf(4.0 / 3.0))),
        ("pow of 2", f64s(|x| 2f64.powf((x - 10_000.0) / 64.0))),
        ("pow of 10", f64s(|x| 10f64.powf((x - 10_000.0) / 400.0))),
        ("exp2f", f32s(|x| ((x - 10_000.0) / 128.0).exp2())),
    ]
}

/// As the tables below are written.
fn row(s: &Sound) -> String {
    let few: Vec<String> = s.few.iter().map(|b| format!("{b:#010x}")).collect();
    format!(
        "    Sound {{\n        name: {:?},\n        file: {:#018x},\n        rate: {},\n        \
         channels: {},\n        frames: {},\n        whole: {:#018x},\n        \
         seeks: {:#018x},\n        seeks_of_the_analysis: {:#018x},\n        few: [{}],\n    }},\n",
        s.name,
        s.file,
        s.rate,
        s.channels,
        s.frames,
        s.whole,
        s.seeks,
        s.seeks_of_the_analysis,
        few.join(", ")
    )
}

/// What of `got` is not as it was written down.
fn differences(got: &Sound, want: &Sound) -> String {
    let mut told = format!("{}:", got.name);
    if got.file != want.file {
        told += " the file itself is another;";
    }
    for (part, same) in [
        (
            "the format",
            (got.rate, got.channels) == (want.rate, want.channels),
        ),
        ("the length", got.frames == want.frames),
        ("the whole file", got.whole == want.whole),
        ("after seeks", got.seeks == want.seeks),
        (
            "after the analysis' seeks",
            got.seeks_of_the_analysis == want.seeks_of_the_analysis,
        ),
    ] {
        if !same {
            told += &format!(" {part};");
        }
    }
    let apart: Vec<f32> = (got.few.iter().zip(&want.few))
        .filter(|(g, w)| g != w)
        .map(|(&g, &w)| (f32::from_bits(g) - f32::from_bits(w)).abs())
        .collect();
    let most = apart.iter().fold(0f32, |a, &b| a.max(b));
    told + &format!(
        " {} of the {} samples kept here differ, by {most:e} at most ({:.4} steps of 16 bits)\n",
        apart.len(),
        want.few.len(),
        most * 32768.0
    )
}

#[test]
fn the_decoders_give_the_same_samples_on_every_machine() {
    let got: Vec<Sound> = std::thread::scope(|threads| {
        let running: Vec<_> = (EXPECTED.iter())
            .map(|want| threads.spawn(|| decode(want.name)))
            .collect();
        (running.into_iter())
            .map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    if got == EXPECTED {
        return;
    }
    let mut told = String::new();
    for (got, want) in got.iter().zip(EXPECTED).filter(|(g, w)| g != w) {
        told += &differences(got, want);
    }
    let library = c_library();
    let other: Vec<&str> = (library.iter().zip(C_LIBRARY))
        .filter(|(got, mac)| got != mac)
        .map(|(got, _)| got.0)
        .collect();
    let _ = writeln!(
        told,
        "functions of the C library unlike the Mac's: {other:?}"
    );
    let rows: String = got.iter().map(row).collect();
    panic!("{told}\nwhat this machine gives:\n{rows}\n{library:#018x?}");
}

/// Every file in the folder is one the test above reads, and every kind of file is there.
#[test]
fn no_file_is_left_out() {
    let mut there: Vec<String> = std::fs::read_dir(folder())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.starts_with('.') && !n.ends_with(".sh") && !n.ends_with(".py"))
        .collect();
    there.sort();
    let mut read: Vec<&str> = EXPECTED.iter().map(|s| s.name).collect();
    read.sort_unstable();
    assert_eq!(there, read);
}

/// The C library of macOS 27.2 on Apple Silicon.
const C_LIBRARY: &[(&str, u64)] = &[
    ("sin", 0x06d5_3984_ef4d_cfa2),
    ("cos", 0x73a6_e9ef_6dcd_0879),
    ("atan", 0xc05f_0e16_2115_bddd),
    ("exp", 0x1926_cd28_2fd2_bea0),
    ("log2", 0x3c72_37d7_5220_4cce),
    ("cbrt", 0x3c3f_3b8d_e224_2215),
    ("pow 4/3", 0x69e0_e0e1_aad1_5fc1),
    ("pow of 2", 0x94d8_f1ac_00c6_8bd7),
    ("pow of 10", 0xe849_1730_cd14_13c6),
    ("exp2f", 0xfa82_a66a_500b_f66d),
];

const EXPECTED: &[Sound] = &[
    Sound {
        name: "aac-he-v2.m4a",
        file: 0xaaf4_69bd_5698_b190,
        rate: 44100,
        channels: 2,
        frames: 113662,
        whole: 0xbad8_2f30_dd2d_3454,
        seeks: 0x2881_0fe8_3a0e_1d65,
        seeks_of_the_analysis: 0x7f68_69bf_29a2_f61c,
        few: [
            0xba28_4d2c,
            0x3b89_34da,
            0xbbaa_a920,
            0x3ad7_2137,
            0x3c82_255d,
            0xba3c_bde7,
            0xbbee_44c9,
            0xbaa9_8150,
            0x3b96_7fe0,
            0x3bb7_b91b,
            0x3ab5_f9cb,
            0xbddf_b9cb,
        ],
    },
    Sound {
        name: "aac-he.m4a",
        file: 0x315c_a432_7b17_435b,
        rate: 44100,
        channels: 2,
        frames: 113662,
        whole: 0xb9ac_912a_f7aa_75b0,
        seeks: 0x9409_0077_5334_a5fc,
        seeks_of_the_analysis: 0x9409_0077_5334_a5fc,
        few: [
            0xbb70_e015,
            0x3b8c_80fa,
            0xbbbc_70e4,
            0x3b1c_833a,
            0x3c80_b503,
            0xba08_792d,
            0xbbf6_a469,
            0xbb06_2740,
            0x3b85_3d11,
            0x3a86_4dc8,
            0x3b68_dbd6,
            0xbd76_5099,
        ],
    },
    Sound {
        name: "aac-he.mkv",
        file: 0x1100_7cd8_bb6b_c24b,
        rate: 44100,
        channels: 2,
        frames: 116736,
        whole: 0x749b_cd31_df04_dbbc,
        seeks: 0x7dc9_de0a_ff9c_42e0,
        seeks_of_the_analysis: 0x7dc9_de0a_ff9c_42e0,
        few: [
            0x396d_3338,
            0xb936_48e3,
            0xbcc0_b310,
            0x3973_acc0,
            0x3c0e_30a8,
            0x38c4_05ae,
            0xbab1_77d6,
            0x3b08_323e,
            0x3b73_10f2,
            0x3960_3d6f,
            0xbb35_e52f,
            0x3d5a_3fba,
        ],
    },
    Sound {
        name: "aac-lc.m4a",
        file: 0x477f_d503_6fe4_f6ac,
        rate: 44100,
        channels: 2,
        frames: 110592,
        whole: 0x8c64_b8ec_9131_8e24,
        seeks: 0xfa1a_3a60_649b_2075,
        seeks_of_the_analysis: 0xfa1a_3a60_649b_2075,
        few: [
            0x3c3d_9248,
            0xba5e_174a,
            0x3b82_e370,
            0xbb2d_1567,
            0xbc38_95e0,
            0xbaa6_954d,
            0xba03_1aa4,
            0xba56_fcbe,
            0x3b78_4571,
            0x3b2a_3a79,
            0x3bcf_2631,
            0x3e07_74d4,
        ],
    },
    Sound {
        name: "alac-16.m4a",
        file: 0xf7b1_63c1_5821_6c6a,
        rate: 44100,
        channels: 2,
        frames: 44100,
        whole: 0xd1d4_7e17_13db_c8c5,
        seeks: 0x6734_d3b2_4c07_f86f,
        seeks_of_the_analysis: 0x6734_d3b2_4c07_f86f,
        few: [
            0x3d63_e000,
            0xbb68_0000,
            0xbba1_0000,
            0x3b8c_0000,
            0xbaa0_0000,
            0x39c0_0000,
            0x3be6_0000,
            0x3b38_0000,
            0xbb50_0000,
            0x3b30_0000,
            0x3ba2_0000,
            0xbbce_0000,
        ],
    },
    Sound {
        name: "alac-24.m4a",
        file: 0x0f32_12e9_3dd2_3c83,
        rate: 44100,
        channels: 2,
        frames: 44100,
        whole: 0xd28d_3be5_4b7e_b929,
        seeks: 0x2101_cb17_8f4d_8f13,
        seeks_of_the_analysis: 0x2101_cb17_8f4d_8f13,
        few: [
            0x3d63_d6e0,
            0xbb68_3800,
            0xbba1_3100,
            0x3b8b_b600,
            0xba9f_d800,
            0x39b8_0000,
            0x3be5_b000,
            0x3b37_f800,
            0xbb4f_be00,
            0x3b30_9c00,
            0x3ba1_ba00,
            0xbbcd_8800,
        ],
    },
    Sound {
        name: "flac-16.flac",
        file: 0xcf8b_e943_8fc9_0431,
        rate: 44100,
        channels: 2,
        frames: 44100,
        whole: 0xd1d4_7e17_13db_c8c5,
        seeks: 0x6734_d3b2_4c07_f86f,
        seeks_of_the_analysis: 0x6734_d3b2_4c07_f86f,
        few: [
            0x3d63_e000,
            0xbb68_0000,
            0xbba1_0000,
            0x3b8c_0000,
            0xbaa0_0000,
            0x39c0_0000,
            0x3be6_0000,
            0x3b38_0000,
            0xbb50_0000,
            0x3b30_0000,
            0x3ba2_0000,
            0xbbce_0000,
        ],
    },
    Sound {
        name: "flac-24.flac",
        file: 0x3caa_1e3d_92db_8bcf,
        rate: 44100,
        channels: 2,
        frames: 44100,
        whole: 0xd28d_3be5_4b7e_b929,
        seeks: 0x2101_cb17_8f4d_8f13,
        seeks_of_the_analysis: 0x2101_cb17_8f4d_8f13,
        few: [
            0x3d63_d6e0,
            0xbb68_3800,
            0xbba1_3100,
            0x3b8b_b600,
            0xba9f_d800,
            0x39b8_0000,
            0x3be5_b000,
            0x3b37_f800,
            0xbb4f_be00,
            0x3b30_9c00,
            0x3ba1_ba00,
            0xbbcd_8800,
        ],
    },
    Sound {
        name: "mp3-128.mp3",
        file: 0x1467_98de_bc42_2a32,
        rate: 44100,
        channels: 2,
        frames: 110250,
        whole: 0xb04b_843c_2dab_eaaf,
        seeks: 0xe858_25b1_c4d2_a71b,
        seeks_of_the_analysis: 0xe858_25b1_c4d2_a71b,
        few: [
            0xbb12_6c25,
            0x39de_053d,
            0xba11_bf73,
            0x3b9c_3b6e,
            0x3b60_4023,
            0x3b78_8e79,
            0xbc4d_5ea9,
            0xb9fd_86ca,
            0x3bb9_e720,
            0x3af6_3322,
            0xbbb8_d3d4,
            0x3bd4_59a8,
        ],
    },
    Sound {
        name: "mp3-mono-48k.mp3",
        file: 0xd154_2c24_8b81_a2b0,
        rate: 48000,
        channels: 1,
        frames: 120000,
        whole: 0x0312_b36e_2b97_a550,
        seeks: 0xf9a6_7e30_170a_ea5f,
        seeks_of_the_analysis: 0xf9a6_7e30_170a_ea5f,
        few: [
            0xbb77_16ef,
            0x3ab8_60d8,
            0xba7d_a8e0,
            0x3b5b_a51a,
            0x3aff_b862,
            0x3b5c_6628,
            0xbc42_1b6c,
            0x39a6_5cc6,
            0x3bd2_740b,
            0x3b02_ca1d,
            0xbb9a_a5f5,
            0xba97_2b0c,
        ],
    },
    Sound {
        name: "mp3-v0.mp3",
        file: 0x04fa_d2e1_633f_78ae,
        rate: 44100,
        channels: 2,
        frames: 110250,
        whole: 0xa8c5_f1d8_bb94_2f75,
        seeks: 0x9071_abaa_f01d_83c4,
        seeks_of_the_analysis: 0x9071_abaa_f01d_83c4,
        few: [
            0xba3e_3ed5,
            0x3a32_ce72,
            0xbb50_cc75,
            0x3b8b_6902,
            0x3b99_e341,
            0x3b8f_869e,
            0xbc2c_9a04,
            0xba16_616d,
            0x3bba_c85e,
            0x3b18_8bb2,
            0xbbd0_605f,
            0x3bd3_1241,
        ],
    },
    Sound {
        name: "opus-music.opus",
        file: 0xa007_6217_f2e6_0ab7,
        rate: 48000,
        channels: 2,
        frames: 120000,
        whole: 0xf0d5_1dcf_1747_03e9,
        seeks: 0xe350_74c3_cf8c_1397,
        seeks_of_the_analysis: 0xe350_74c3_cf8c_1397,
        few: [
            0xbb2d_d4e0,
            0x3aa3_75e3,
            0xbb47_1442,
            0x3b82_1246,
            0x3b91_447d,
            0x3bd6_9032,
            0xbc58_540b,
            0x39a5_1688,
            0x3bb7_9c4a,
            0x3a89_6c9d,
            0xbb03_e300,
            0xbb0b_861f,
        ],
    },
    Sound {
        name: "opus-speech-low.opus",
        file: 0x80c1_1f59_13c2_a44f,
        rate: 48000,
        channels: 1,
        frames: 120000,
        whole: 0x05dc_a572_8d97_a289,
        seeks: 0x4419_eb8d_3e11_56d0,
        seeks_of_the_analysis: 0x4419_eb8d_3e11_56d0,
        few: [
            0xbda1_a000,
            0xbcad_4000,
            0xbeb2_b000,
            0xbb58_0000,
            0xbe2c_b800,
            0x3cba_8000,
            0x3bb2_0000,
            0x3d41_0000,
            0x3bb5_0000,
            0xbdfd_4000,
            0xbc12_0000,
            0xbdeb_5000,
        ],
    },
    Sound {
        name: "opus-speech.opus",
        file: 0x7ec9_cef7_5db3_a3fc,
        rate: 48000,
        channels: 1,
        frames: 120000,
        whole: 0xd617_198e_b6cd_69a5,
        seeks: 0xd52a_a68d_7681_a491,
        seeks_of_the_analysis: 0xd52a_a68d_7681_a491,
        few: [
            0xbd52_dd59,
            0x3d17_3128,
            0xbeb4_1922,
            0x3bf4_7256,
            0xbe33_50b6,
            0x3b96_6846,
            0xbb01_2ce6,
            0xbc31_7868,
            0xbcaa_d724,
            0xbe47_e825,
            0x3d1b_42cb,
            0xbdb4_5fe1,
        ],
    },
    Sound {
        name: "vorbis.ogg",
        file: 0x10e4_de70_cef3_5199,
        rate: 44100,
        channels: 2,
        frames: 110250,
        whole: 0xe993_f8a5_12e0_c8cd,
        seeks: 0xa4e5_4ffc_b80e_516a,
        seeks_of_the_analysis: 0xa4e5_4ffc_b80e_516a,
        few: [
            0x39b2_d6c0,
            0x3a28_999f,
            0xba5f_4126,
            0x3b5b_8114,
            0x3b7e_3bcc,
            0x3b49_66a4,
            0xbc4b_b6ef,
            0x3a22_42ca,
            0x3b9a_2c32,
            0x3b2d_d89c,
            0xbbcc_8c6d,
            0x3b95_6995,
        ],
    },
];
