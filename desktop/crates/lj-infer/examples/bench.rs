// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Speed measurement for `desktop/tools/infer-bench`: one model, one input shape, one thread count;
//! prints one JSON line that the bench driver reads (the same fields as its ONNX Runtime twin,
//! `desktop/tools/infer-bench/bench_ort.py`).
//!
//! ```text
//! cargo run --release -p lj-infer --example bench -- MODEL.onnx [--batch B] [--seq S] [--threads N]
//!     [--iters N] [--warmup N] [--cold] [--profile N] [--gcc]
//! ```
//!
//! * warm (default): load, `--warmup` untimed runs, then `--iters` timed runs: wall time of each run,
//!   process CPU time (user + system, all threads) over the timed runs, peak resident memory.
//! * `--cold`: load the model, make a session, run once, print the times from `main` on; the
//!   process start itself is timed by the driver.
//! * `--profile N`: N traced runs; time per operator type and per node (averaged), and the untimed
//!   median of N plain runs next to it so the tracing overhead shows.
//!
//! Inputs are synthetic (no files): a 440 Hz sine at half scale for the audio waveform, token ids
//! `[CLS] 100.. [SEP]` with a full attention mask for the text encoder, a fixed pattern for the
//! head. Standard library only; CPU time and peak memory come from the operating system through a
//! few declared C functions.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use lj_infer::{Contraction, DType, Dim, Model, Options, Session, Tensor, TensorView};

// ---------------------------------------------------------------- process CPU time and peak RSS

#[cfg(unix)]
mod os {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    extern "C" {
        fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
        fn getrusage(who: i32, usage: *mut [i64; 18]) -> i32;
    }
    #[cfg(target_os = "macos")]
    const CLOCK_PROCESS_CPUTIME_ID: i32 = 12;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_PROCESS_CPUTIME_ID: i32 = 2;

    /// User + system CPU seconds of the whole process (every thread).
    pub fn cpu_seconds() -> f64 {
        let mut ts = Timespec { sec: 0, nsec: 0 };
        // SAFETY: a valid out pointer to a C `struct timespec` (two 64-bit fields on 64-bit targets).
        unsafe { clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
        ts.sec as f64 + ts.nsec as f64 * 1e-9
    }

    /// Peak resident set size in KiB. On Linux `VmHWM` of `/proc/self/status`: `ru_maxrss` there
    /// keeps the high-water mark from before `exec`, i.e. of the forked parent (a 2 MiB process
    /// started from a Python driver reported 10 MiB). Otherwise `getrusage`: `struct rusage` on
    /// 64-bit Linux and macOS is two 16-byte `timeval`s, then `ru_maxrss` as a `long` (KiB on
    /// Linux, bytes on macOS), then 13 more longs.
    pub fn peak_rss_kib() -> f64 {
        if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
            if let Some(v) = s
                .lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
            {
                return v;
            }
        }
        let mut ru = [0i64; 18];
        // SAFETY: a buffer at least as large as `struct rusage` (144 bytes) on these targets.
        unsafe { getrusage(0, &mut ru) };
        if cfg!(target_os = "macos") {
            ru[4] as f64 / 1024.0
        } else {
            ru[4] as f64
        }
    }
}

#[cfg(windows)]
mod os {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            p: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(p: isize, c: *mut MemoryCounters, cb: u32) -> i32;
    }
    fn ft(t: &FileTime) -> f64 {
        (((t.high as u64) << 32) | t.low as u64) as f64 * 1e-7
    }
    pub fn cpu_seconds() -> f64 {
        let (mut c, mut e, mut k, mut u) = Default::default();
        // SAFETY: valid out pointers; the pseudo handle needs no closing.
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
        ft(&k) + ft(&u)
    }
    pub fn peak_rss_kib() -> f64 {
        let mut m = MemoryCounters {
            cb: std::mem::size_of::<MemoryCounters>() as u32,
            ..Default::default()
        };
        // SAFETY: a valid out pointer with its size.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb) };
        m.peak_working_set as f64 / 1024.0
    }
}

// ---------------------------------------------------------------- inputs

fn view(t: &Tensor) -> TensorView<'_> {
    match &t.data {
        lj_infer::Data::F32(v) => TensorView::f32(&t.shape, v),
        lj_infer::Data::I64(v) => TensorView::i64(&t.shape, v),
        lj_infer::Data::I32(v) => TensorView::i32(&t.shape, v),
        lj_infer::Data::U8(v) => TensorView::u8(&t.shape, v),
        lj_infer::Data::I8(v) => TensorView::i8(&t.shape, v),
        lj_infer::Data::Bool(v) => TensorView::bool(&t.shape, v),
        lj_infer::Data::F16(_) => panic!("float16 input"),
    }
}

/// The same inputs `bench_ort.py` builds: dynamic dimension 0 = batch, any later one = seq.
fn synthetic(model: &Model, batch: usize, seq: usize) -> Vec<(String, Tensor)> {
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
                    Dim::Dynamic(_) if k == 0 => batch,
                    Dim::Dynamic(_) => seq,
                })
                .collect();
            let n: usize = shape.iter().product();
            let t = match i.dtype {
                Some(DType::F32) if n > 100_000 => Tensor::from_f32(
                    shape,
                    (0..n)
                        .map(|k| {
                            let p = (k % 32000) as f64 / 32000.0;
                            ((p * 440.0 * std::f64::consts::TAU).sin() * 0.5) as f32
                        })
                        .collect(),
                ),
                Some(DType::F32) => Tensor::from_f32(
                    shape,
                    (0..n)
                        .map(|k| ((k * 7919 % 1000) as f32 / 1000.0) - 0.5)
                        .collect(),
                ),
                Some(DType::I64) if i.name == "input_ids" => {
                    let s = *shape.last().unwrap_or(&1);
                    Tensor::from_i64(
                        shape,
                        (0..n)
                            .map(|k| {
                                if k % s == 0 {
                                    2
                                } else if k % s == s - 1 {
                                    3
                                } else {
                                    100 + (k as i64 * 37) % 11000
                                }
                            })
                            .collect(),
                    )
                }
                Some(DType::I64) if i.name == "attention_mask" => {
                    Tensor::from_i64(shape, vec![1; n])
                }
                Some(DType::I64) => Tensor::from_i64(shape, vec![0; n]),
                d => panic!("no synthetic input for {:?} {d:?}", i.name),
            }
            .expect("input");
            (i.name, t)
        })
        .collect()
}

// ---------------------------------------------------------------- JSON (numbers and plain strings)

fn jstr(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn jnums(v: &[f64]) -> String {
    let s: Vec<String> = v.iter().map(|x| format!("{x:.6}")).collect();
    format!("[{}]", s.join(","))
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if s.is_empty() {
        f64::NAN
    } else {
        s[s.len() / 2]
    }
}

fn main() {
    let t_main = Instant::now();
    let unix = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    };
    let main_unix = unix();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut model_path = None;
    let (mut batch, mut seq, mut threads) = (1usize, 48usize, 1usize);
    let (mut iters, mut warmup, mut profile) = (30usize, 3usize, 0usize);
    let mut cold = false;
    let mut contraction = Contraction::Clang;
    let mut it = args.iter();
    let num = |s: Option<&String>, f: &str| -> usize {
        s.and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("{f} N"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--batch" => batch = num(it.next(), "--batch"),
            "--seq" => seq = num(it.next(), "--seq"),
            "--threads" => threads = num(it.next(), "--threads"),
            "--iters" => iters = num(it.next(), "--iters"),
            "--warmup" => warmup = num(it.next(), "--warmup"),
            "--profile" => profile = num(it.next(), "--profile"),
            "--cold" => cold = true,
            "--gcc" => contraction = Contraction::Gcc,
            p => model_path = Some(PathBuf::from(p)),
        }
    }
    let model_path = model_path.expect("usage: bench MODEL.onnx [--batch B] [--seq S] [--threads N] [--iters N] [--warmup N] [--cold] [--profile N] [--gcc]");

    let t0 = Instant::now();
    let model = Model::load_with(&model_path, contraction)
        .unwrap_or_else(|e| panic!("{}: {e}", model_path.display()));
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;
    let inputs = synthetic(&model, batch, seq);
    let views: Vec<(&str, TensorView)> =
        inputs.iter().map(|(n, t)| (n.as_str(), view(t))).collect();
    let t1 = Instant::now();
    let mut s = Session::new(&model, Options { threads });
    let session_ms = t1.elapsed().as_secs_f64() * 1e3;
    let t2 = Instant::now();
    let out = s.run(&views).expect("run");
    let first_ms = t2.elapsed().as_secs_f64() * 1e3;
    let first_unix = unix();
    let total_ms = t_main.elapsed().as_secs_f64() * 1e3;
    let out0: Vec<f64> = match out.first().map(|o| &o.1.data) {
        Some(lj_infer::Data::F32(v)) => v.iter().take(3).map(|&x| x as f64).collect(),
        _ => vec![],
    };
    let head = format!(
        "\"engine\":\"lj\",\"model\":{},\"batch\":{batch},\"seq\":{seq},\"threads\":{threads},\"contraction\":{},\"features\":{}",
        jstr(&model_path.file_stem().unwrap_or_default().to_string_lossy()),
        jstr(&format!("{contraction:?}")),
        jstr(&format!("{:?}", lj_infer::features())),
    );
    if cold {
        println!(
            "{{{head},\"mode\":\"cold\",\"load_ms\":{load_ms:.4},\"session_ms\":{session_ms:.4},\"first_ms\":{first_ms:.4},\"main_to_first_ms\":{total_ms:.4},\"main_start_unix\":{main_unix:.6},\"first_unix\":{first_unix:.6},\"cpu_ms\":{:.4},\"peak_rss_kib\":{:.0},\"out0\":{}}}",
            os::cpu_seconds() * 1e3,
            os::peak_rss_kib(),
            jnums(&out0)
        );
        return;
    }
    drop(out);
    for _ in 0..warmup {
        std::hint::black_box(s.run(&views).expect("run"));
    }
    if profile > 0 {
        let mut plain = Vec::with_capacity(profile);
        let mut traced = Vec::with_capacity(profile);
        let mut per_op: BTreeMap<&'static str, (f64, usize)> = BTreeMap::new();
        let mut per_node: Vec<(String, &'static str, Vec<usize>, f64)> = Vec::new();
        for r in 0..profile {
            let t = Instant::now();
            std::hint::black_box(s.run(&views).expect("run"));
            plain.push(t.elapsed().as_secs_f64() * 1e3);
            let mut k = 0usize;
            let mut sum_us = 0.0;
            let t = Instant::now();
            let o = s
                .run_traced(&views, &mut |e| {
                    let x = per_op.entry(e.op).or_default();
                    x.0 += e.micros;
                    x.1 += 1;
                    sum_us += e.micros;
                    if r == 0 {
                        per_node.push((
                            e.node.to_string(),
                            e.op,
                            e.outputs
                                .first()
                                .map(|o| o.1.shape.clone())
                                .unwrap_or_default(),
                            0.0,
                        ));
                    }
                    per_node[k].3 += e.micros;
                    k += 1;
                })
                .expect("run");
            traced.push((t.elapsed().as_secs_f64() * 1e3, sum_us / 1e3));
            std::hint::black_box(o);
        }
        let n = profile as f64;
        let ops: Vec<String> = per_op
            .iter()
            .map(|(op, (us, calls))| {
                format!("[{},{:.6},{}]", jstr(op), us / 1e3 / n, calls / profile)
            })
            .collect();
        let nodes: Vec<String> = per_node
            .iter()
            .map(|(name, op, shape, us)| {
                format!(
                    "[{},{},{},{:.6}]",
                    jstr(name),
                    jstr(op),
                    jstr(&format!("{shape:?}")),
                    us / 1e3 / n
                )
            })
            .collect();
        let tw: Vec<f64> = traced.iter().map(|t| t.0).collect();
        let ts: Vec<f64> = traced.iter().map(|t| t.1).collect();
        println!(
            "{{{head},\"mode\":\"profile\",\"runs\":{profile},\"plain_median_ms\":{:.6},\"traced_median_ms\":{:.6},\"node_sum_median_ms\":{:.6},\"ops\":[{}],\"nodes\":[{}]}}",
            median(&plain),
            median(&tw),
            median(&ts),
            ops.join(","),
            nodes.join(",")
        );
        return;
    }
    let mut wall = Vec::with_capacity(iters);
    let c0 = os::cpu_seconds();
    let w0 = Instant::now();
    for _ in 0..iters {
        let t = Instant::now();
        let o = s.run(&views).expect("run");
        wall.push(t.elapsed().as_secs_f64() * 1e3);
        std::hint::black_box(o);
    }
    let loop_ms = w0.elapsed().as_secs_f64() * 1e3;
    let cpu_ms = (os::cpu_seconds() - c0) * 1e3;
    println!(
        "{{{head},\"mode\":\"warm\",\"load_ms\":{load_ms:.4},\"first_ms\":{first_ms:.4},\"iters\":{iters},\"wall_ms\":{},\"loop_wall_ms\":{loop_ms:.4},\"loop_cpu_ms\":{cpu_ms:.4},\"peak_rss_kib\":{:.0},\"out0\":{}}}",
        jnums(&wall),
        os::peak_rss_kib(),
        jnums(&out0)
    );
}
