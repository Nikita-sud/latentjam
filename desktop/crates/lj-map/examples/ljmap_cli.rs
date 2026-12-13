// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Rust side of tests/ref/ljmap_ref.cc: the same commands and file formats, so outputs can
//! be compared byte for byte with `cmp`, and timed / measured (peak RSS) the same way.
//!
//!   ljmap_cli gen KIND N DIM SEED OUT     KIND: clusters | sphere | duplicates | lattice | identical
//!   ljmap_cli embed IN OUT [--k K] [--threads T] [--iters N] [--snap a,b] [--init FILE] [--nokl]
//!   ljmap_cli knn|gauss|affin IN OUT [--k K]
//!   ljmap_cli real IN OUT [INITIAL]       ljmap_embed (the LjMapEmbed contract)

#[path = "../tests/common/data.rs"]
mod data;

use lj_map::{knn, tsne, MapParams};
use std::io::Write;
use std::path::Path;
use std::time::Instant;

struct Args {
    k: usize,
    threads: usize,
    iters: usize,
    snaps: Vec<usize>,
    init: Option<String>,
    kl: bool,
}

fn parse(rest: &[String]) -> Args {
    let mut a = Args {
        k: 60,
        threads: 1,
        iters: 1000,
        snaps: Vec::new(),
        init: None,
        kl: true,
    };
    let mut i = 0;
    while i < rest.len() {
        let next = |i: &mut usize| {
            *i += 1;
            rest.get(*i)
                .cloned()
                .unwrap_or_else(|| fail("missing option value"))
        };
        match rest[i].as_str() {
            "--k" => a.k = next(&mut i).parse().unwrap_or_else(|_| fail("bad --k")),
            "--threads" => {
                a.threads = next(&mut i)
                    .parse()
                    .unwrap_or_else(|_| fail("bad --threads"))
            }
            "--iters" => a.iters = next(&mut i).parse().unwrap_or_else(|_| fail("bad --iters")),
            "--init" => a.init = Some(next(&mut i)),
            "--nokl" => a.kl = false,
            "--snap" => {
                a.snaps = next(&mut i)
                    .split(',')
                    .map(|s| s.parse().unwrap_or_else(|_| fail("bad --snap")))
                    .collect()
            }
            other => fail(&format!("unknown option {other}")),
        }
        i += 1;
    }
    if a.snaps.is_empty() {
        a.snaps.push(a.iters);
    }
    a
}

fn fail(why: &str) -> ! {
    eprintln!("ljmap_cli: {why}");
    std::process::exit(8)
}

fn read(path: &str) -> (Vec<f32>, usize, usize) {
    data::read_matrix(Path::new(path)).unwrap_or_else(|e| fail(&format!("{path}: {e}")))
}

fn write_lists(path: &str, lists: &knn::NeighborList) {
    let mut out = Vec::new();
    for l in lists {
        out.extend_from_slice(&(l.len() as u32).to_le_bytes());
        for &(j, v) in l {
            out.extend_from_slice(&j.to_le_bytes());
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    std::fs::write(path, out).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        fail("usage: see the doc comment of examples/ljmap_cli.rs");
    }
    match args[1].as_str() {
        "gen" if args.len() == 7 => {
            let n: usize = args[3].parse().unwrap_or_else(|_| fail("bad N"));
            let dim: usize = args[4].parse().unwrap_or_else(|_| fail("bad DIM"));
            let seed: u64 = args[5].parse().unwrap_or_else(|_| fail("bad SEED"));
            let rows =
                data::by_name(&args[2], n, dim, seed).unwrap_or_else(|| fail("unknown kind"));
            data::write_matrix(Path::new(&args[6]), &rows, n, dim)
                .unwrap_or_else(|e| fail(&e.to_string()));
        }
        "embed" if args.len() >= 4 => {
            let (rows, n, dim) = read(&args[2]);
            let a = parse(&args[4..]);
            let warm = a.init.as_deref().map(|p| read(p).0);
            let params = MapParams {
                neighbors: a.k,
                threads: a.threads,
                iterations: a.iters,
                ..MapParams::default()
            };
            let t0 = Instant::now();
            let lists = lj_map::nearest_neighbors(&rows, n, dim, a.k, a.threads)
                .unwrap_or_else(|e| fail(&e.to_string()));
            let t1 = Instant::now();
            let opts = tsne::TsneOptions {
                theta: params.theta,
                max_iterations: params.iterations,
                early_exaggeration_iterations: params.early_exaggeration_iterations,
                exaggeration_factor: params.exaggeration_factor,
                momentum_switch_iterations: params.momentum_switch_iterations,
                start_momentum: params.start_momentum,
                final_momentum: params.final_momentum,
                eta: params.eta,
                max_depth: params.max_depth,
                num_threads: params.threads.max(1),
            };
            let mut status =
                tsne::initialize(lists, opts).unwrap_or_else(|_| fail("out of memory"));
            let t2 = Instant::now();
            let mut y = lj_map::start_positions(n, warm.as_deref(), params.seed);
            let mut out = Vec::new();
            let mut next = 0;
            let mut spent_kl = 0f64;
            for iteration in 1..=a.iters {
                status.run(&mut y, iteration);
                while next < a.snaps.len() && a.snaps[next] == iteration {
                    let k0 = Instant::now();
                    let kl = if a.kl { status.cost(&y) } else { 0.0 };
                    spent_kl += k0.elapsed().as_secs_f64();
                    out.extend_from_slice(&(iteration as u32).to_le_bytes());
                    out.extend_from_slice(&kl.to_le_bytes());
                    for v in &y {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    next += 1;
                }
            }
            let t3 = Instant::now();
            std::fs::write(&args[3], out).unwrap_or_else(|e| fail(&e.to_string()));
            eprintln!(
                "knn {:.3} affinities {:.3} optimise {:.3} total {:.3} s (estimate {} MB)",
                (t1 - t0).as_secs_f64(),
                (t2 - t1).as_secs_f64(),
                (t3 - t2).as_secs_f64() - spent_kl,
                (t3 - t0).as_secs_f64() - spent_kl,
                lj_map::working_bytes(n, dim, a.k, a.threads) / 1_000_000
            );
        }
        cmd @ ("knn" | "gauss" | "affin") if args.len() >= 4 => {
            let (rows, n, dim) = read(&args[2]);
            let a = parse(&args[4..]);
            let mut lists = lj_map::nearest_neighbors(&rows, n, dim, a.k, 1)
                .unwrap_or_else(|e| fail(&e.to_string()));
            if cmd != "knn" {
                let perp = lists.first().map_or(20.0, |l| l.len() as f32 / 3.0);
                tsne::gaussian::compute_gaussian_perplexity(&mut lists, perp, 1);
            }
            if cmd == "affin" {
                tsne::symmetrize::symmetrize_matrix(&mut lists);
            }
            write_lists(&args[3], &lists);
        }
        "real" if args.len() >= 4 => {
            let (rows, n, dim) = read(&args[2]);
            let warm = args.get(4).map(|p| read(p).0);
            let mut y = vec![0f32; n * 2];
            let status =
                lj_map::ljmap_embed(&rows, n as i32, dim as i32, warm.as_deref(), &mut y, None);
            let mut out = Vec::new();
            out.extend_from_slice(&status.to_le_bytes());
            for v in &y {
                out.extend_from_slice(&v.to_le_bytes());
            }
            std::fs::File::create(&args[3])
                .and_then(|mut f| f.write_all(&out))
                .unwrap_or_else(|e| fail(&e.to_string()));
        }
        _ => fail("bad arguments"),
    }
}
