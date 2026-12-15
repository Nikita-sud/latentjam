// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The three shipped models on generated inputs, their output bits reduced to one number each.
//!
//! The numbers below were taken on aarch64, once per [`Contraction`]: `Gcc`, where every output of
//! the golden set is bit-identical to ONNX Runtime 1.26's Linux wheel, and `Clang`, the phone's
//! arithmetic (the app's default). The golden set itself is too large for the repository, so this
//! test is what tells another processor family (x86-64 with or without AVX2) that its arithmetic
//! gives the same bits. It needs only the model files of the repository.

mod common;

use lj_infer::{Contraction, Data, Model, Options, Session, Tensor, TensorView};

/// xorshift64*: the same stream on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A float in [-1, 1) made from 24 random bits, so no rounding is involved.
    fn unit(&mut self) -> f32 {
        ((self.next() >> 40) as i64 - (1 << 23)) as f32 / (1u32 << 23) as f32
    }
}

fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= u64::from(*b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

fn fingerprint(outputs: &[(String, Tensor)]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for (name, t) in outputs {
        fnv(&mut h, name.as_bytes());
        for d in &t.shape {
            fnv(&mut h, &(*d as u64).to_le_bytes());
        }
        match &t.data {
            Data::F32(v) => v
                .iter()
                .for_each(|x| fnv(&mut h, &x.to_bits().to_le_bytes())),
            Data::I64(v) => v.iter().for_each(|x| fnv(&mut h, &x.to_le_bytes())),
            other => panic!("{name}: unexpected output type {:?}", other.dtype()),
        }
    }
    h
}

fn load(model: &str, c: Contraction) -> Model {
    let p = common::models_dir().join(format!("{model}.onnx"));
    Model::load_with(&p, c).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn audio(seed: u64, c: Contraction) -> u64 {
    let m = load("mnv4_audio", c);
    let name = m.inputs()[0].name.clone();
    let mut rng = Rng(seed);
    // Ten seconds at 32 kHz: a 500 Hz triangle wave under noise, at a level music has. Only exact
    // operations are used (no sin() from the platform's maths library), so every machine feeds
    // the model the same input bits.
    let wave: Vec<f32> = (0..320_000u32)
        .map(|i| {
            let phase = (i % 64) as f32 / 64.0;
            let tri = if phase < 0.5 {
                4.0 * phase - 1.0
            } else {
                3.0 - 4.0 * phase
            };
            0.25 * tri + 0.125 * rng.unit()
        })
        .collect();
    let shape = [1usize, 320_000];
    let mut s = Session::new(&m, Options { threads: 2 });
    let out = s
        .run(&[(name.as_str(), TensorView::f32(&shape, &wave))])
        .expect("audio run");
    fingerprint(&out)
}

fn text(batch: usize, len: usize, seed: u64, c: Contraction) -> u64 {
    let m = load("text_encoder", c);
    let mut rng = Rng(seed);
    let ids: Vec<i64> = (0..batch * len)
        .map(|_| 5 + (rng.next() % 2000) as i64)
        .collect();
    // The last quarter of every row is padding, as short strings in a batch are.
    let mask: Vec<i64> = (0..batch * len)
        .map(|i| i64::from(i % len < len - len / 4))
        .collect();
    let types = vec![0i64; batch * len];
    let shape = [batch, len];
    let mut s = Session::new(&m, Options { threads: 2 });
    let out = s
        .run(&[
            ("input_ids", TensorView::i64(&shape, &ids)),
            ("attention_mask", TensorView::i64(&shape, &mask)),
            ("token_type_ids", TensorView::i64(&shape, &types)),
        ])
        .expect("text run");
    fingerprint(&out)
}

fn head(batch: usize, seed: u64, c: Contraction) -> u64 {
    let m = load("universal_semantic_head", c);
    let mut rng = Rng(seed);
    let v: Vec<f32> = (0..batch * 960).map(|_| rng.unit() * 0.1).collect();
    let shape = [batch, 960];
    let mut s = Session::new(&m, Options { threads: 1 });
    let out = s
        .run(&[("embedding", TensorView::f32(&shape, &v))])
        .expect("head run");
    fingerprint(&out)
}

fn check(c: Contraction, want: [u64; 7]) {
    let got = [
        ("audio seed 1", audio(1, c)),
        ("audio seed 2", audio(0x9E37_79B9_7F4A_7C15, c)),
        ("text 1x16", text(1, 16, 3, c)),
        ("text 1x48", text(1, 48, 4, c)),
        ("text 4x64", text(4, 64, 5, c)),
        ("head 1", head(1, 6, c)),
        ("head 16", head(16, 7, c)),
    ];
    let mut bad = Vec::new();
    for ((name, g), w) in got.iter().zip(want) {
        println!("{c:?} {name}: {g:#018x}");
        if *g != w {
            bad.push(format!(
                "{c:?} {name}: got {g:#018x}, the aarch64 value is {w:#018x}"
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "output bits differ from aarch64:\n{}",
        bad.join("\n")
    );
}

#[test]
fn output_bits_are_the_same_on_every_processor() {
    check(Contraction::Gcc, WANT_GCC);
    check(Contraction::Clang, WANT_CLANG);
}

/// `Gcc`: the values this test held before the phone's arithmetic became the default.
const WANT_GCC: [u64; 7] = [
    0x542c_ec14_e49d_11ba,
    0x1c6c_778c_aaed_16bd,
    0xf15e_47e9_1bb0_878f,
    0x159d_8222_f644_6767,
    0x43df_a657_d1e1_e3ff,
    0x8f02_0a66_c9d5_c39a,
    0x6950_852f_04e8_0c18,
];

/// `Clang`, the phone's arithmetic. The two audio inputs happen to give a ReduceL2 sum that both
/// roundings agree on.
const WANT_CLANG: [u64; 7] = [
    0x542c_ec14_e49d_11ba,
    0x1c6c_778c_aaed_16bd,
    0x39fa_e0b9_f12f_2775,
    0xf962_bc25_6ddc_a4f3,
    0xcf1c_dc3a_d0bd_7b46,
    0x1d07_6834_6d39_16e0,
    0x9782_ee69_9783_2e35,
];
