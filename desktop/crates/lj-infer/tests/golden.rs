// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Against ONNX Runtime 1.26 (the golden data of `desktop/tools/infer-golden`, env `LJ_INFER_GOLDEN`):
//! every model output of every case, every node output of the traced cases (per operator), thread
//! count independence, and timings. Skips with a note when `LJ_INFER_GOLDEN` is unset.
//!
//! The goldens come from the Linux pip wheel (a GCC build), so every model here is loaded with
//! [`Contraction::Gcc`]; the app's default, [`Contraction::Clang`], is the phone's arithmetic and
//! differs from these goldens in ReduceL2, MatMulIntegerToFloat and SkipLayerNormalization.

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::{diff, Case, Diff};
use lj_infer::{Contraction, Data, Model, Options, Session, Tensor, TensorView};

const MODELS: [&str; 3] = ["mnv4_audio", "text_encoder", "universal_semantic_head"];

fn view(t: &Tensor) -> TensorView<'_> {
    match &t.data {
        Data::F32(v) => TensorView::f32(&t.shape, v),
        Data::I64(v) => TensorView::i64(&t.shape, v),
        Data::I32(v) => TensorView::i32(&t.shape, v),
        Data::U8(v) => TensorView::u8(&t.shape, v),
        Data::I8(v) => TensorView::i8(&t.shape, v),
        Data::Bool(v) => TensorView::bool(&t.shape, v),
        Data::F16(_) => panic!("float16 input"),
    }
}

fn load(model: &str) -> Model {
    let p = common::models_dir().join(format!("{model}.onnx"));
    Model::load_with(&p, Contraction::Gcc).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn inputs(case: &Case) -> Vec<(String, Tensor)> {
    case.of_kind("input")
        .iter()
        .map(|e| (e.name.clone(), common::read_npy(&e.file)))
        .collect()
}

fn run_case(s: &mut Session, case: &Case) -> Vec<(String, Tensor)> {
    let ins = inputs(case);
    let views: Vec<(&str, TensorView)> = ins.iter().map(|(n, t)| (n.as_str(), view(t))).collect();
    s.run(&views)
        .unwrap_or_else(|e| panic!("{}: {e}", case.name))
}

fn fmt(d: &Diff) -> String {
    format!(
        "max_abs {:.3e} rms {:.3e} cos {:.9} differ {}/{}",
        d.max_abs, d.rms, d.cosine, d.differing, d.n
    )
}

/// Worst observed difference of each model's output over all cases, measured on aarch64 with
/// dotprod (the golden machine's class). Every output was bit-identical there; the bound for a
/// float output is kept at zero, so any change in arithmetic shows up here.
const OUTPUT_BOUND: [(&str, f64); 3] = [
    ("mnv4_audio", 0.0),
    ("text_encoder", 0.0),
    ("universal_semantic_head", 0.0),
];

#[test]
#[ignore = "needs LJ_INFER_GOLDEN, the ONNX Runtime tensors desktop/tools/infer-golden/run.sh makes"]
fn outputs_match_onnx_runtime() {
    let Some(root) = common::golden_root("outputs_match_onnx_runtime") else {
        return;
    };
    let mut failures = Vec::new();
    for model in MODELS {
        let m = load(model);
        let mut s = Session::new(&m, Options::default());
        let mut worst = Diff {
            cosine: 1.0,
            shape_ok: true,
            ..Diff::default()
        };
        let mut bitwise = 0usize;
        let all = common::cases(&root, model);
        for case in &all {
            let out = run_case(&mut s, case);
            for e in case.of_kind("output") {
                let want = common::read_npy(&e.file);
                let got = &out
                    .iter()
                    .find(|(n, _)| *n == e.name)
                    .unwrap_or_else(|| panic!("{model}/{}: no output {}", case.name, e.name))
                    .1;
                let d = diff(got, &want);
                if d.bitwise() {
                    bitwise += 1;
                } else {
                    println!("{model}/{} {}: {}", case.name, e.name, fmt(&d));
                }
                worst.max_abs = worst.max_abs.max(d.max_abs);
                worst.rms = worst.rms.max(d.rms);
                worst.cosine = worst.cosine.min(d.cosine);
                worst.differing += d.differing;
                worst.shape_ok &= d.shape_ok;
                let bound = OUTPUT_BOUND
                    .iter()
                    .find(|(n, _)| *n == model)
                    .map(|b| b.1)
                    .unwrap_or(0.0);
                if !d.shape_ok || d.max_abs > bound {
                    failures.push(format!("{model}/{} {}: {}", case.name, e.name, fmt(&d)));
                }
            }
        }
        println!(
            "{model}: {} cases, {bitwise} outputs bit-identical; worst {}",
            all.len(),
            fmt(&worst)
        );
    }
    assert!(failures.is_empty(), "outputs off: {failures:#?}");
}

#[derive(Default)]
struct OpStat {
    count: usize,
    bitwise: usize,
    max_abs: f64,
    max_rms: f64,
    min_cos: f64,
}

/// Runs a traced case and compares every value present in both the trace and `reference`
/// (`index.tsv` lines of kind `node`, or the optimised graph's trace).
fn compare_nodes(
    m: &Model,
    case: &Case,
    reference: &Case,
    table: &mut BTreeMap<String, OpStat>,
    notes: &mut Vec<String>,
) {
    let ins = inputs(case);
    let views: Vec<(&str, TensorView)> = ins.iter().map(|(n, t)| (n.as_str(), view(t))).collect();
    let mut s = Session::new(m, Options::default());
    let mut got: Vec<(String, &'static str, Tensor)> = Vec::new();
    s.run_traced(&views, &mut |e| {
        for (n, t) in e.outputs {
            got.push((n.to_string(), e.op, (*t).clone()));
        }
    })
    .unwrap();
    let refs: BTreeMap<&str, &common::Entry> = reference
        .entries
        .iter()
        .filter(|e| e.kind == "node" || e.kind == "output")
        .map(|e| (e.name.as_str(), e))
        .collect();
    for (name, op, t) in &got {
        let Some(e) = refs.get(name.as_str()) else {
            continue;
        };
        let want = common::read_npy(&e.file);
        let mut d = diff(t, &want);
        if !d.shape_ok
            && t.len() == 1
            && want.len() == 1
            && t.dtype() == want.dtype()
            && (t.shape.is_empty() || want.shape.is_empty())
        {
            // ORT's optimised graph writes a few scalars as [1] (its rewritten nodes); values compared as they are
            d.shape_ok = true;
        }
        let st = table.entry(op.to_string()).or_insert(OpStat {
            min_cos: 1.0,
            ..OpStat::default()
        });
        st.count += 1;
        if d.bitwise() {
            st.bitwise += 1;
        } else if notes.len() < 40 {
            let shapes = if d.shape_ok {
                String::new()
            } else {
                format!(
                    " [got {:?} {:?}, want {:?} {:?}]",
                    t.dtype(),
                    t.shape,
                    want.dtype(),
                    want.shape
                )
            };
            notes.push(format!(
                "  {} {name} ({op}): {}{shapes}",
                case.name,
                fmt(&d)
            ));
        }
        st.max_abs = st.max_abs.max(d.max_abs);
        st.max_rms = st.max_rms.max(d.rms);
        st.min_cos = st.min_cos.min(d.cosine);
    }
}

fn print_table(title: &str, table: &BTreeMap<String, OpStat>) {
    println!("{title}");
    println!(
        "  {:<30} {:>6} {:>8} {:>11} {:>11} {:>13}",
        "operator", "values", "bitwise", "max_abs", "worst_rms", "worst_cos"
    );
    for (op, s) in table {
        println!(
            "  {op:<30} {:>6} {:>8} {:>11.3e} {:>11.3e} {:>13.9}",
            s.count, s.bitwise, s.max_abs, s.max_rms, s.min_cos
        );
    }
}

#[test]
#[ignore = "needs LJ_INFER_GOLDEN, the ONNX Runtime tensors desktop/tools/infer-golden/run.sh makes"]
fn node_outputs_per_operator() {
    let Some(root) = common::golden_root("node_outputs_per_operator") else {
        return;
    };
    let mut failures = Vec::new();
    for model in MODELS {
        let m = load(model);
        let traced: Vec<Case> = common::cases(&root, model)
            .into_iter()
            .filter(|c| c.entries.iter().any(|e| e.kind == "node"))
            .collect();
        // vs the unoptimised graph (ORT_DISABLE_ALL) node by node
        let mut table = BTreeMap::new();
        let mut notes = Vec::new();
        for c in &traced {
            compare_nodes(&m, c, c, &mut table, &mut notes);
        }
        print_table(
            &format!(
                "{model}: vs ORT unoptimised graph, {} traced cases",
                traced.len()
            ),
            &table,
        );
        for n in &notes {
            println!("{n}");
        }
        // vs ORT's optimised graph (what ORT_ENABLE_ALL runs), where it differs
        let opt = root.join("_optimized");
        let mut opt_table = BTreeMap::new();
        let mut opt_notes = Vec::new();
        if opt.join(model).join("cases.tsv").exists() {
            for oc in common::cases(&opt, model) {
                if let Some(c) = traced.iter().find(|c| c.name == oc.name) {
                    compare_nodes(&m, c, &oc, &mut opt_table, &mut opt_notes);
                }
            }
            print_table(
                &format!("{model}: vs ORT optimised graph (ORT_ENABLE_ALL) traces"),
                &opt_table,
            );
            for n in &opt_notes {
                println!("{n}");
            }
        }
        // Integer operators must be bit-exact where compared against the graph ORT really runs.
        let reference = if opt_table.is_empty() {
            &table
        } else {
            &opt_table
        };
        for (op, s) in reference {
            let integer = [
                "QLinearConv",
                "QLinearAdd",
                "Q4Conv1x1",
                "QuantizeLinear",
                "DequantizeLinear",
                "DynamicQuantizeLinear",
                "MatMulInteger",
                "MatMulIntegerToFloat(fused)",
                "GatherBlockQuantized",
            ]
            .contains(&op.as_str());
            if integer && s.bitwise != s.count {
                failures.push(format!(
                    "{model} {op}: {} of {} values bit-identical",
                    s.bitwise, s.count
                ));
            }
        }
        if model == "mnv4_audio" {
            // ORT leaves the audio graph as it is: every node must match.
            for (op, s) in &table {
                if s.bitwise != s.count {
                    failures.push(format!(
                        "{model} {op}: {} of {} values bit-identical",
                        s.bitwise, s.count
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "needs LJ_INFER_GOLDEN, the ONNX Runtime tensors desktop/tools/infer-golden/run.sh makes"]
fn thread_count_does_not_change_results() {
    let Some(root) = common::golden_root("thread_count_does_not_change_results") else {
        return;
    };
    for model in MODELS {
        let m = load(model);
        let all = common::cases(&root, model);
        let picks: Vec<&Case> = all.iter().step_by((all.len() / 5).max(1)).collect();
        let mut one = Session::new(&m, Options { threads: 1 });
        for t in [2, 3, 4, 8] {
            let mut s = Session::new(&m, Options { threads: t });
            for c in &picks {
                let a = run_case(&mut one, c);
                let b = run_case(&mut s, c);
                for ((n, x), (_, y)) in a.iter().zip(&b) {
                    assert!(
                        diff(x, y).bitwise(),
                        "{model}/{} {n}: {t} threads differ from 1",
                        c.name
                    );
                }
            }
        }
        println!(
            "{model}: {} cases identical at 1, 2, 3, 4 and 8 threads",
            picks.len()
        );
    }
}

fn time_case(m: &Model, case: &Case, threads: usize, iters: usize) -> f64 {
    let mut s = Session::new(m, Options { threads });
    let ins = inputs(case);
    let views: Vec<(&str, TensorView)> = ins.iter().map(|(n, t)| (n.as_str(), view(t))).collect();
    s.run(&views).unwrap();
    let mut v = Vec::new();
    for _ in 0..iters {
        let t = Instant::now();
        std::hint::black_box(s.run(&views).unwrap());
        v.push(t.elapsed().as_secs_f64() * 1e3);
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

#[test]
#[ignore = "needs LJ_INFER_GOLDEN, the ONNX Runtime tensors desktop/tools/infer-golden/run.sh makes"]
fn speed_report() {
    let Some(root) = common::golden_root("speed_report") else {
        return;
    };
    if cfg!(debug_assertions) {
        println!("note: speed_report times a debug build; run with --release for real numbers");
    }
    let rows: [(&str, &str, &str); 6] = [
        (
            "mnv4_audio",
            "music_00",
            "audio window 10 s (ORT intra-1: 15.2 ms)",
        ),
        (
            "text_encoder",
            "b1_s16_cls_sep",
            "text b1 s16 (ORT: 0.28 ms)",
        ),
        (
            "text_encoder",
            "b1_s48_cls_sep",
            "text b1 s48 (ORT: 0.82 ms)",
        ),
        (
            "text_encoder",
            "b1_s64_cls_sep",
            "text b1 s64 (ORT: 1.11 ms)",
        ),
        (
            "text_encoder",
            "b16_s48_nopad",
            "text b16 s48 (ORT: 12.5 ms)",
        ),
        (
            "universal_semantic_head",
            "unit_b1",
            "head b1 (ORT: ~0.005 ms)",
        ),
    ];
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(1);
    for (model, case, label) in rows {
        let m = load(model);
        let Some(c) = common::cases(&root, model)
            .into_iter()
            .find(|c| c.name == case)
        else {
            println!("{label}: case {case} not in the golden data");
            continue;
        };
        let iters = if model == "mnv4_audio" { 10 } else { 50 };
        let t1 = time_case(&m, &c, 1, iters);
        let tn = time_case(&m, &c, threads, iters);
        println!(
            "{label}: {t1:.3} ms at 1 thread, {tn:.3} ms at {threads} threads (median of {iters})"
        );
    }
}
