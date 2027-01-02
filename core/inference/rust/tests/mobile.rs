// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use lj_infer::{Model, Options, Session, TensorView};
use lj_infer_mobile::*;
use std::{ffi::c_void, fs, path::PathBuf, ptr};

fn asset(name: &str) -> Vec<u8> {
    let base = std::env::var_os("LJ_INFER_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../androidApp/src/main/assets/ml")
        });
    fs::read(base.join(format!("{name}.onnx"))).expect("bundled graph")
}

struct Handle(*mut c_void);
impl Handle {
    fn open(bytes: &[u8], kind: i32) -> Self {
        let raw = unsafe { lj_infer_open(bytes.as_ptr(), bytes.len(), kind) };
        assert!(!raw.is_null());
        Handle(raw)
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { lj_infer_close(self.0) }
    }
}

fn exact(x: &[f32], y: &[f32]) {
    assert_eq!(x.len(), y.len());
    assert!(x.iter().any(|&v| v != 0.0));
    for (a, b) in x.iter().zip(y) {
        assert!(a.is_finite());
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

#[test]
fn rejects_incompatible_and_empty_assets() {
    let text = asset("text_encoder");
    unsafe {
        assert!(lj_infer_open(ptr::null(), 0, 1).is_null());
        assert!(lj_infer_open(text.as_ptr(), text.len(), 9).is_null());
        assert!(lj_infer_open(text.as_ptr(), text.len(), 1).is_null());
        assert!(lj_infer_open_audio_parallel(text.as_ptr(), text.len()).is_null());
        assert!(lj_infer_open(text.as_ptr(), 3, 2).is_null());
        lj_infer_close(ptr::null_mut());
    }
}

#[test]
fn audio_parallel_matches_single_after_asset_release() {
    // Android and iOS may resume subsequent work on a different caller thread.
    fn supports_dispatch<T: Send + Sync>() {}
    supports_dispatch::<std::sync::Mutex<lj_infer::OwnedSession>>();
    let (one, two) = {
        let data = asset("mnv4_audio");
        let one = Handle::open(&data, 1);
        let two = Handle(unsafe { lj_infer_open_audio_parallel(data.as_ptr(), data.len()) });
        assert!(!two.0.is_null());
        (one, two)
    };
    let mut a = vec![f32::NAN; 384];
    let mut b = a.clone();
    let mut wave = vec![0.0; 320000];
    for seed in [42, 314, 7] {
        for (i, v) in wave.iter_mut().enumerate() {
            *v = ((i * seed % 511) as f32 - 255.) / 1024.;
        }
        unsafe {
            assert!(lj_infer_audio(one.0, wave.as_ptr(), a.as_mut_ptr()));
            assert!(lj_infer_audio(two.0, wave.as_ptr(), b.as_mut_ptr()));
        }
        exact(&a, &b);
        b.fill(f32::NAN);
        unsafe { assert!(lj_infer_audio_serial(two.0, wave.as_ptr(), b.as_mut_ptr())) }
        exact(&a, &b);
    }
    wave[35] = f32::NAN;
    unsafe { assert!(!lj_infer_audio(two.0, wave.as_ptr(), b.as_mut_ptr())) }
    exact(&a, &b);
}

#[test]
fn text_lengths_masks_and_type_ids_match_the_graph() {
    let data = asset("text_encoder");
    let handle = Handle::open(&data, 2);
    let graph = Model::from_bytes(&data).unwrap();
    let mut oracle = Session::new(&graph, Options { threads: 1 });
    for count in [1, 48, 2, 17, 32, 5, 48] {
        let ids: Vec<_> = (0..count).map(|i| (101 + i * 47) as i64).collect();
        let shape = [1, count];
        let expected = oracle
            .run(&[
                ("input_ids", TensorView::i64(&shape, &ids)),
                ("attention_mask", TensorView::i64(&shape, &vec![1; count])),
                ("token_type_ids", TensorView::i64(&shape, &vec![0; count])),
            ])
            .unwrap();
        let mut out = vec![f32::NAN; count * 384];
        unsafe {
            assert!(lj_infer_text(
                handle.0,
                ids.as_ptr(),
                count,
                out.as_mut_ptr()
            ));
        }
        exact(expected[0].1.as_f32().unwrap(), &out);
    }
}

#[test]
fn semantic_batches_keep_every_row() {
    let data = asset("universal_semantic_head");
    let handle = Handle::open(&data, 3);
    let graph = Model::from_bytes(&data).unwrap();
    let mut oracle = Session::new(&graph, Options { threads: 1 });
    for rows in [1, 2, 128, 3, 129, 4096] {
        let input: Vec<_> = (0..rows * 384)
            .map(|i| ((i % 101) as f32 - 50.) / 64.)
            .collect();
        let expected = oracle
            .run(&[("embedding", TensorView::f32(&[rows, 384], &input))])
            .unwrap();
        let mut scores = vec![f32::NAN; rows * 27];
        unsafe {
            assert!(lj_infer_semantic(
                handle.0,
                input.as_ptr(),
                rows,
                scores.as_mut_ptr()
            ));
        }
        exact(expected[0].1.as_f32().unwrap(), &scores);
    }
}

#[test]
fn failures_never_write_the_caller_buffer() {
    let text = Handle::open(&asset("text_encoder"), 2);
    let head = Handle::open(&asset("universal_semantic_head"), 3);
    let mut out = vec![-999.; 384 * 49];
    let input = vec![f32::INFINITY; 384];
    let ids = [-1; 49];
    let dst = out.as_mut_ptr();
    unsafe {
        assert!(!lj_infer_audio(ptr::null_mut(), ptr::null(), dst));
        assert!(!lj_infer_text(text.0, ptr::null(), 1, dst));
        assert!(!lj_infer_text(text.0, ids.as_ptr(), 1, dst));
        assert!(!lj_infer_text(text.0, ids.as_ptr(), 0, dst));
        assert!(!lj_infer_text(text.0, ids.as_ptr(), 49, dst));
        assert!(!lj_infer_text(head.0, ids.as_ptr(), 1, dst));
        assert!(!lj_infer_semantic(head.0, input.as_ptr(), 1, dst));
        assert!(!lj_infer_semantic(head.0, ptr::null(), 0, dst));
        assert!(!lj_infer_semantic(head.0, ptr::null(), usize::MAX, dst));
    }
    assert!(out.into_iter().all(|v| v == -999.));
}
