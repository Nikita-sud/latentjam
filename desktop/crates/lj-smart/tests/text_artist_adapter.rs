// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistAdapterTest.kt (core/smart commonTest, `smart.text`).

mod text_support;

use lj_smart::text::adapter::gelu;
use lj_smart::text::ArtistAdapter;
use text_support::{cq_adapter, identity_adapter};

fn close(want: f32, got: f32, tolerance: f32) {
    assert!((want - got).abs() <= tolerance, "{want} vs {got}");
}

#[test]
fn gelu_is_the_tanh_form_training_uses() {
    close(0.841192, gelu(1.0), 1e-5);
    close(-0.158808, gelu(-1.0), 1e-5);
    assert_eq!(gelu(0.0), 0.0);
}

#[test]
fn the_residual_layers_map_a_text_vector_to_a_unit_descriptor() {
    // W1 = W2 = identity, biases zero: out = normalize(x + gelu(x)).
    let adapter = ArtistAdapter::parse(&identity_adapter(2)).expect("adapter");
    let out = adapter.descriptor(&[1.0, -1.0]).expect("descriptor");
    let a = 1f32 + gelu(1.0);
    let b = -1f32 + gelu(-1.0);
    let norm = ((a * a + b * b) as f64).sqrt() as f32;
    close(a / norm, out[0], 1e-4);
    close(b / norm, out[1], 1e-4);
    assert!(
        adapter.descriptor(&[1.0, 0.0, 0.0]).is_none(),
        "another input width is not this adapter's"
    );
}

#[test]
fn corrupt_or_truncated_or_newer_assets_are_rejected() {
    let good = identity_adapter(2);
    assert!(ArtistAdapter::parse(&good[..good.len() - 1]).is_none());
    let mut bad = good.clone();
    bad[0] = b'X';
    assert!(ArtistAdapter::parse(&bad).is_none());
    let mut newer = good.clone();
    newer[8] = 2;
    assert!(ArtistAdapter::parse(&newer).is_none());
    assert!(ArtistAdapter::parse(&[]).is_none());
}

#[test]
fn cq_weights_rebuild_through_the_hadamard_rotation() {
    let adapter = ArtistAdapter::parse(&cq_adapter()).expect("adapter");
    let mut x = [0f32; 32];
    x[0] = 1.0;
    let c = 3f32 * 32f32.sqrt();
    let v = c / 32f32 * gelu(c);
    let norm = ((1f32 + v) * (1f32 + v) + 31f32 * v * v).sqrt();
    let out = adapter.descriptor(&x).expect("descriptor");
    close((1f32 + v) / norm, out[0], 1e-4);
    for value in &out[1..] {
        close(v / norm, *value, 1e-4);
    }
}

#[test]
fn corrupt_cq_adapters_are_rejected() {
    let good = cq_adapter();
    assert!(ArtistAdapter::parse(&good).is_some());
    assert!(ArtistAdapter::parse(&good[..good.len() - 1]).is_none());
    let with = |at: usize, value: u8| {
        let mut b = good.clone();
        b[at] = value;
        b
    };
    assert!(
        ArtistAdapter::parse(&with(16, 3)).is_none(),
        "3-bit codes do not pack into bytes evenly"
    );
    assert!(
        ArtistAdapter::parse(&with(17, 24)).is_none(),
        "the group must be a power of two"
    );
    assert!(
        ArtistAdapter::parse(&with(18, 5)).is_none(),
        "the level count must be 2^bits"
    );
}
