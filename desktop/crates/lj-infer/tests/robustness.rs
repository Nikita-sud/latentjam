// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Bad models and bad inputs give errors, never panics or absurd allocations: truncated and
//! corrupted model bytes, unknown operators and attributes, tensors that claim more data than
//! they carry, and inputs with the wrong names, types or shapes (text longer than 64 tokens).
//! Uses the shipped models (env `LJ_INFER_MODELS` or the repository's assets folder) and small
//! hand-encoded graphs; needs no golden data.

mod common;

use lj_infer::{DType, Dim, Error, Model, Options, Session, Tensor, TensorView};

// ---- a tiny protobuf writer for hand-made models ----

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn field_varint(out: &mut Vec<u8>, field: u32, v: u64) {
    varint(out, u64::from(field) << 3);
    varint(out, v);
}

fn field_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    varint(out, (u64::from(field) << 3) | 2);
    varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A float tensor value info with fixed dims.
fn value_info(name: &str, dims: &[u64]) -> Vec<u8> {
    let mut shape = Vec::new();
    for &d in dims {
        let mut dim = Vec::new();
        field_varint(&mut dim, 1, d);
        field_bytes(&mut shape, 1, &dim);
    }
    let mut tensor_type = Vec::new();
    field_varint(&mut tensor_type, 1, 1); // FLOAT
    field_bytes(&mut tensor_type, 2, &shape);
    let mut ty = Vec::new();
    field_bytes(&mut ty, 1, &tensor_type);
    let mut vi = Vec::new();
    field_bytes(&mut vi, 1, name.as_bytes());
    field_bytes(&mut vi, 2, &ty);
    vi
}

fn node(op: &str, inputs: &[&str], outputs: &[&str], attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut n = Vec::new();
    for i in inputs {
        field_bytes(&mut n, 1, i.as_bytes());
    }
    for o in outputs {
        field_bytes(&mut n, 2, o.as_bytes());
    }
    field_bytes(&mut n, 3, b"n0");
    field_bytes(&mut n, 4, op.as_bytes());
    for a in attrs {
        field_bytes(&mut n, 5, a);
    }
    n
}

fn int_attr(name: &str, v: u64) -> Vec<u8> {
    let mut a = Vec::new();
    field_bytes(&mut a, 1, name.as_bytes());
    field_varint(&mut a, 3, v);
    field_varint(&mut a, 20, 2); // INT
    a
}

fn float_initializer(name: &str, dims: &[u64], raw: &[u8]) -> Vec<u8> {
    let mut t = Vec::new();
    for &d in dims {
        field_varint(&mut t, 1, d);
    }
    field_varint(&mut t, 2, 1); // FLOAT
    field_bytes(&mut t, 8, name.as_bytes());
    field_bytes(&mut t, 9, raw);
    t
}

/// A model with one node `op(x[, w]) -> y`, x and y of shape [4].
fn model_bytes(op_node: Vec<u8>, initializers: &[Vec<u8>]) -> Vec<u8> {
    let mut g = Vec::new();
    field_bytes(&mut g, 1, &op_node);
    field_bytes(&mut g, 2, b"g");
    for t in initializers {
        field_bytes(&mut g, 5, t);
    }
    field_bytes(&mut g, 11, &value_info("x", &[4]));
    field_bytes(&mut g, 12, &value_info("y", &[4]));
    let mut opset = Vec::new();
    field_bytes(&mut opset, 1, b"");
    field_varint(&mut opset, 2, 17);
    let mut m = Vec::new();
    field_varint(&mut m, 1, 8);
    field_bytes(&mut m, 8, &opset);
    field_bytes(&mut m, 7, &g);
    m
}

fn ints_attr(name: &str, v: &[u64]) -> Vec<u8> {
    let mut a = Vec::new();
    field_bytes(&mut a, 1, name.as_bytes());
    for &x in v {
        field_varint(&mut a, 8, x);
    }
    field_varint(&mut a, 20, 7); // INTS
    a
}

fn uint8_initializer(name: &str, dims: &[u64], raw: &[u8]) -> Vec<u8> {
    let mut t = Vec::new();
    for &d in dims {
        field_varint(&mut t, 1, d);
    }
    field_varint(&mut t, 2, 2); // UINT8
    field_bytes(&mut t, 8, name.as_bytes());
    field_bytes(&mut t, 9, raw);
    t
}

/// A model of several nodes; inputs and outputs are float.
fn graph_bytes(
    nodes: &[Vec<u8>],
    initializers: &[Vec<u8>],
    inputs: &[(&str, &[u64])],
    outputs: &[(&str, &[u64])],
) -> Vec<u8> {
    let mut g = Vec::new();
    for n in nodes {
        field_bytes(&mut g, 1, n);
    }
    field_bytes(&mut g, 2, b"g");
    for t in initializers {
        field_bytes(&mut g, 5, t);
    }
    for (name, dims) in inputs {
        field_bytes(&mut g, 11, &value_info(name, dims));
    }
    for (name, dims) in outputs {
        field_bytes(&mut g, 12, &value_info(name, dims));
    }
    let mut opset = Vec::new();
    field_bytes(&mut opset, 1, b"");
    field_varint(&mut opset, 2, 17);
    let mut m = Vec::new();
    field_varint(&mut m, 1, 8);
    field_bytes(&mut m, 8, &opset);
    field_bytes(&mut m, 7, &g);
    m
}

/// Two dense layers whose products run in the other order than their quantisations: each is a
/// chain of its own, and both have to run as one (a traced run goes node by node).
#[test]
fn dense_layers_in_crossed_order_run() {
    let quantize = |x: &str, i: usize| {
        let o = ["q", "s", "z"].map(|n| format!("{n}{i}"));
        node("DynamicQuantizeLinear", &[x], &[&o[0], &o[1], &o[2]], &[])
    };
    let layer = |i: usize| {
        let v = |n: &str| format!("{n}{i}");
        let (q, z, s) = (v("q"), v("z"), v("s"));
        let (p, f, y) = (v("p"), v("f"), v("y"));
        [
            node("MatMulInteger", &[&q, "w", &z, "zw"], &[&p], &[]),
            node("Cast", &[&p], &[&f], &[int_attr("to", 1)]),
            node("Mul", &[&f, &s], &[&y], &[]),
        ]
    };
    let mut nodes = vec![quantize("a", 1), quantize("b", 2)];
    nodes.extend(layer(2));
    nodes.extend(layer(1));
    let w = uint8_initializer("w", &[4, 3], &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    let zw = uint8_initializer("zw", &[], &[6]);
    let bytes = graph_bytes(
        &nodes,
        &[w, zw],
        &[("a", &[2, 4]), ("b", &[2, 4])],
        &[("y1", &[2, 3]), ("y2", &[2, 3])],
    );
    let model = Model::from_bytes(&bytes).expect("model");
    let a = [0.5, -1.0, 2.0, 0.25, 1.0, -0.75, 0.0, 3.0];
    let b = [-4.0, 1.5, 0.125, 2.0, -0.5, 6.0, 1.0, -1.0];
    let inputs = [
        ("a", TensorView::f32(&[2, 4], &a)),
        ("b", TensorView::f32(&[2, 4], &b)),
    ];
    let mut s = Session::new(&model, Options::default());
    let want = s.run_traced(&inputs, &mut |_| {}).expect("traced run");
    let got = s.run(&inputs).expect("run");
    for ((name, g), (_, w)) in got.iter().zip(&want) {
        assert_eq!(g.shape, w.shape, "{name}");
        assert_eq!(g.as_f32().unwrap(), w.as_f32().unwrap(), "{name}");
    }
}

/// A one-element factor of rank 5 makes attention's scores rank 5, which the last `Transpose`
/// refuses, whether the operators run together or one by one.
#[test]
fn attention_with_a_factor_of_higher_rank_fails_the_same_way() {
    let perm = |p: &[u64]| [ints_attr("perm", p)];
    let nodes = [
        node("Transpose", &["q"], &["tq"], &perm(&[0, 2, 1, 3])),
        node("Transpose", &["k"], &["tk"], &perm(&[0, 2, 3, 1])),
        node("MatMul", &["tq", "tk"], &["dots"], &[]),
        node("Mul", &["dots", "factor"], &["scores"], &[]),
        node("Softmax", &["scores"], &["p"], &[int_attr("axis", 3)]),
        node("Transpose", &["v"], &["tv"], &perm(&[0, 2, 1, 3])),
        node("MatMul", &["p", "tv"], &["heads"], &[]),
        node("Transpose", &["heads"], &["y"], &perm(&[0, 2, 1, 3])),
    ];
    let x: Vec<f32> = (0..8).map(|i| i as f32 * 0.25 - 1.0).collect();
    let dims: &[u64] = &[1, 2, 2, 2];
    let mut results = Vec::new();
    for factor in [&[1, 1, 1, 1][..], &[1, 1, 1, 1, 1]] {
        let bytes = graph_bytes(
            &nodes,
            &[float_initializer("factor", factor, &0.5f32.to_le_bytes())],
            &[("q", dims), ("k", dims), ("v", dims)],
            &[("y", dims)],
        );
        let model = Model::from_bytes(&bytes).expect("model");
        let inputs = ["q", "k", "v"].map(|n| (n, TensorView::f32(&[1, 2, 2, 2], &x)));
        let mut s = Session::new(&model, Options::default());
        let bits = |r: lj_infer::Result<lj_infer::Outputs>| {
            r.map(|o| o[0].1.as_f32().unwrap().to_vec())
                .map_err(|e| e.to_string())
        };
        let want = bits(s.run_traced(&inputs, &mut |_| {}));
        assert_eq!(bits(s.run(&inputs)), want, "factor of shape {factor:?}");
        results.push(want.is_ok());
    }
    // (axis 3 is not the last one of rank 5 either)
    assert_eq!(results, [true, false]);
}

#[test]
fn hand_made_graph_runs() {
    let model = Model::from_bytes(&model_bytes(node("Relu", &["x"], &["y"], &[]), &[]))
        .expect("relu model");
    let mut s = Session::new(&model, Options::default());
    let out = s
        .run(&[("x", TensorView::f32(&[4], &[-1.0, 2.0, -0.0, 3.5]))])
        .expect("run");
    assert_eq!(out[0].1.as_f32().unwrap(), &[0.0, 2.0, 0.0, 3.5]);
}

/// The product of a `2 x 0` and a `0 x 3` matrix is a sum of nothing.
#[test]
fn a_product_over_nothing_is_zero() {
    let bytes = graph_bytes(
        &[node("MatMul", &["a", "b"], &["y"], &[])],
        &[],
        &[("a", &[2, 0]), ("b", &[0, 3])],
        &[("y", &[2, 3])],
    );
    let model = Model::from_bytes(&bytes).expect("model");
    for threads in [1, 4] {
        let out = Session::new(&model, Options { threads })
            .run(&[
                ("a", TensorView::f32(&[2, 0], &[])),
                ("b", TensorView::f32(&[0, 3], &[])),
            ])
            .expect("run");
        assert_eq!(out[0].1.shape, [2, 3]);
        assert_eq!(out[0].1.as_f32().unwrap(), &[0.0; 6]);
    }
}

#[test]
fn unknown_operator_is_named_at_load() {
    let err =
        Model::from_bytes(&model_bytes(node("FooBarOp", &["x"], &["y"], &[]), &[])).unwrap_err();
    assert!(matches!(err, Error::Unsupported(_)), "{err:?}");
    assert!(err.to_string().contains("FooBarOp"), "{err}");
}

#[test]
fn unknown_attribute_is_named_at_load() {
    let err = Model::from_bytes(&model_bytes(
        node("Relu", &["x"], &["y"], &[int_attr("bogus_attr", 3)]),
        &[],
    ))
    .unwrap_err();
    assert!(matches!(err, Error::Unsupported(_)), "{err:?}");
    assert!(err.to_string().contains("bogus_attr"), "{err}");
}

#[test]
fn tensors_claiming_more_than_they_carry_are_rejected() {
    // 2^40 floats declared, 4 bytes present: must fail without trying to allocate 4 TiB.
    for dims in [
        vec![1u64 << 40],
        vec![1 << 31, 1 << 31, 1 << 31],
        vec![u64::MAX >> 1],
        vec![4, 0, 1 << 62],
    ] {
        let bytes = model_bytes(
            node("Add", &["x", "w"], &["y"], &[]),
            &[float_initializer("w", &dims, &[0, 0, 128, 63])],
        );
        // (with a zero dim: zero elements but 4 bytes of data, still a mismatch)
        assert!(Model::from_bytes(&bytes).is_err(), "dims {dims:?} loaded");
    }
}

fn shipped(name: &str) -> Vec<u8> {
    let p = common::models_dir().join(format!("{name}.onnx"));
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn truncated_models_fail_cleanly() {
    for name in ["universal_semantic_head", "text_encoder", "mnv4_audio"] {
        let bytes = shipped(name);
        let n = bytes.len();
        let mut cuts: Vec<usize> = (0..256).collect();
        cuts.extend((1..200).map(|i| n * i / 200));
        cuts.extend([n - 1, n - 2, n - 7]);
        for cut in cuts {
            if cut >= n {
                continue;
            }
            match Model::from_bytes(&bytes[..cut]) {
                Err(_) => {}
                Ok(_) => panic!("{name} cut at {cut} of {n} loaded"),
            }
        }
    }
}

/// Valid inputs for a model: batch 1, sequence `seq`.
fn inputs_for(model: &Model, seq: usize) -> Vec<(String, Tensor)> {
    model
        .inputs()
        .into_iter()
        .map(|i| {
            let dims = i.shape.clone().unwrap_or_default();
            let shape: Vec<usize> = dims
                .iter()
                .enumerate()
                .map(|(k, d)| match d {
                    Dim::Fixed(f) => *f,
                    Dim::Dynamic(_) => {
                        if k == 0 {
                            1
                        } else {
                            seq
                        }
                    }
                })
                .collect();
            let n: usize = shape.iter().product();
            let t = match i.dtype {
                Some(DType::F32) => Tensor::from_f32(
                    shape,
                    (0..n)
                        .map(|k| ((k * 7919 % 1000) as f32 / 1000.0) - 0.5)
                        .collect(),
                ),
                Some(DType::I64) if i.name == "input_ids" => Tensor::from_i64(
                    shape,
                    (0..n).map(|k| 100 + (k as i64 * 37) % 11000).collect(),
                ),
                Some(DType::I64) if i.name == "attention_mask" => {
                    Tensor::from_i64(shape, vec![1; n])
                }
                Some(DType::I64) => Tensor::from_i64(shape, vec![0; n]),
                d => panic!("no input for {:?} {d:?}", i.name),
            }
            .expect("input");
            (i.name, t)
        })
        .collect()
}

fn views(ins: &[(String, Tensor)]) -> Vec<(&str, TensorView<'_>)> {
    ins.iter()
        .map(|(n, t)| {
            let v = match &t.data {
                lj_infer::Data::F32(v) => TensorView::f32(&t.shape, v),
                lj_infer::Data::I64(v) => TensorView::i64(&t.shape, v),
                _ => unreachable!(),
            };
            (n.as_str(), v)
        })
        .collect()
}

#[test]
fn corrupted_models_never_panic() {
    // Deterministic byte flips; a flip may still load (e.g. inside weights) and then must run or
    // fail with an error.
    let mut state = 0x2545_f491_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for (name, tries) in [("universal_semantic_head", 300), ("text_encoder", 120)] {
        let bytes = shipped(name);
        let reference = Model::from_bytes(&bytes).expect("clean model");
        let ins = inputs_for(&reference, 8);
        let (mut loaded, mut ran) = (0, 0);
        for t in 0..tries {
            let mut b = bytes.clone();
            let flips = 1 + (t % 4);
            for _ in 0..flips {
                // bias towards the structure at the start of the file
                let pos = if next() % 2 == 0 {
                    (next() % 4096.min(b.len() as u64)) as usize
                } else {
                    (next() % b.len() as u64) as usize
                };
                b[pos] ^= 1 << (next() % 8);
            }
            if let Ok(m) = Model::from_bytes(&b) {
                loaded += 1;
                let mut s = Session::new(&m, Options::default());
                if s.run(&views(&ins)).is_ok() {
                    ran += 1;
                }
            }
        }
        eprintln!("{name}: {tries} corrupted copies, {loaded} loaded, {ran} ran");
    }
}

#[test]
fn wrong_inputs_are_errors() {
    let text = Model::from_bytes(&shipped("text_encoder")).expect("text model");
    let mut s = Session::new(&text, Options::default());
    // valid first
    let ok = inputs_for(&text, 8);
    s.run(&views(&ok)).expect("valid text input");
    // 64 tokens is the limit; 65 must be an error, not a panic
    let ok64 = inputs_for(&text, 64);
    s.run(&views(&ok64)).expect("64 tokens");
    for seq in [65, 66, 128, 513] {
        let long = inputs_for(&text, seq);
        let e = s.run(&views(&long)).unwrap_err();
        eprintln!("seq {seq}: {e}");
        match &e {
            lj_infer::Error::Input(m) => assert!(
                m.contains("input_ids")
                    && m.contains("64 positions")
                    && m.contains(&seq.to_string()),
                "{m}"
            ),
            other => panic!("seq {seq}: expected an input error, got {other:?}"),
        }
    }
    // the session still works after errors
    s.run(&views(&ok)).expect("valid text input after errors");

    let ids = ok[0].1.as_i64().unwrap().to_vec();
    let ids_f: Vec<f32> = ids.iter().map(|&v| v as f32).collect();
    let shape = ok[0].1.shape.clone();
    let mut bad = views(&ok);
    // wrong dtype
    bad[0].1 = TensorView::f32(&shape, &ids_f);
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // wrong rank
    let flat = [ids.len()];
    let mut bad = views(&ok);
    bad[0].1 = TensorView::i64(&flat, &ids);
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // shape and data length disagree
    let mut bad = views(&ok);
    let short = &ids[..ids.len() - 1];
    bad[0].1 = TensorView::i64(&shape, short);
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // missing input
    let bad = views(&ok)[1..].to_vec();
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // unknown input
    let mut bad = views(&ok);
    bad.push(("no_such_input", TensorView::i64(&shape, &ids)));
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // duplicate input
    let mut bad = views(&ok);
    bad.push((bad[0].0, TensorView::i64(&shape, &ids)));
    assert!(matches!(s.run(&bad), Err(Error::Input(_))));
    // batch mismatch between inputs
    let two = inputs_for(&text, 8);
    let ids2: Vec<i64> = ids.iter().chain(&ids).copied().collect();
    let shape2 = [2, shape[1]];
    let mut bad = views(&two);
    bad[0].1 = TensorView::i64(&shape2, &ids2);
    assert!(s.run(&bad).is_err());
    s.run(&views(&ok)).expect("valid text input after errors");

    // audio: the window has a fixed length
    let audio = Model::from_bytes(&shipped("mnv4_audio")).expect("audio model");
    let mut s = Session::new(&audio, Options::default());
    let name = audio.inputs()[0].name.clone();
    for len in [0usize, 1, 31_999, 320_001] {
        let v = vec![0.0f32; len];
        let sh = [1, len];
        assert!(
            s.run(&[(name.as_str(), TensorView::f32(&sh, &v))]).is_err(),
            "audio length {len}"
        );
    }
    let v = vec![0.0f32; 320_000];
    let sh = [1, 320_000];
    let out = s
        .run(&[(name.as_str(), TensorView::f32(&sh, &v))])
        .expect("silent window");
    assert!(out
        .iter()
        .all(|(_, t)| t.as_f32().is_none_or(|v| v.iter().all(|x| x.is_finite()))));
}

#[test]
fn file_errors() {
    assert!(matches!(
        Model::load("/nonexistent/lj-infer/model.onnx"),
        Err(Error::Io(_))
    ));
    assert!(Model::from_bytes(&[]).is_err());
    assert!(Model::from_bytes(b"not a model at all").is_err());
}

#[test]
fn text_model_position_limit_comes_from_the_graph() {
    let text = Model::from_bytes(&shipped("text_encoder")).expect("text model");
    assert_eq!(text.input_limits(), vec![("input_ids".to_string(), 1, 64)]);
    let head = Model::from_bytes(&shipped("universal_semantic_head")).expect("head");
    assert!(head.input_limits().is_empty());
}
