// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! lj-map against the app's C++ core, run as the reference program built by tests/ref/build.sh.
//!
//! `LJMAP_REF=/path/to/ljmap_ref cargo test -p lj-map --release --test reference
//!  -- --include-ignored --nocapture`. The tests are ignored without it.
//! `LJMAP_REF_GNU` (the libstdc++ build) adds a report of what libstdc++ would change.

mod common;

use common::data;
use lj_map::mt19937::Mt19937_64;
use lj_map::{knn, tsne, MapParams};
use std::path::{Path, PathBuf};
use std::process::Command;

fn reference() -> PathBuf {
    PathBuf::from(std::env::var_os("LJMAP_REF").expect("LJMAP_REF is not set"))
}

/// A test's own folder, gone when the test ends, a failed one too.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("ljmap-ref-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn run(bin: &Path, args: &[&str]) -> String {
    let out = Command::new(bin)
        .args(args)
        .output()
        .expect("run the reference");
    assert!(
        out.status.success(),
        "{bin:?} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn lists_bytes(lists: &knn::NeighborList) -> Vec<u8> {
    let mut out = Vec::new();
    for l in lists {
        out.extend_from_slice(&(l.len() as u32).to_le_bytes());
        for &(j, v) in l {
            out.extend_from_slice(&j.to_le_bytes());
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

fn parse_lists(bytes: &[u8]) -> knn::NeighborList {
    let mut lists = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let count = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        at += 4;
        let mut l = Vec::with_capacity(count);
        for _ in 0..count {
            let j = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let v = f32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap());
            l.push((j, v));
            at += 8;
        }
        lists.push(l);
    }
    lists
}

struct Case {
    kind: &'static str,
    n: usize,
    dim: usize,
    seed: u64,
}

fn input(dir: &Path, c: &Case) -> (PathBuf, Vec<f32>) {
    let rows = data::by_name(c.kind, c.n, c.dim, c.seed).unwrap();
    let path = dir.join(format!("{}-{}-{}-{}.bin", c.kind, c.n, c.dim, c.seed));
    data::write_matrix(&path, &rows, c.n, c.dim).unwrap();
    (path, rows)
}

/// One `embed` snapshot: iteration, KL, coordinates.
struct Snap {
    iteration: u32,
    kl: f32,
    y: Vec<f32>,
}

fn parse_snaps(bytes: &[u8], n: usize) -> Vec<Snap> {
    let size = 8 + n * 8;
    bytes
        .chunks_exact(size)
        .map(|c| Snap {
            iteration: u32::from_le_bytes(c[0..4].try_into().unwrap()),
            kl: f32::from_le_bytes(c[4..8].try_into().unwrap()),
            y: floats(&c[8..]),
        })
        .collect()
}

fn rust_snaps(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    iters: usize,
    snaps: &[usize],
) -> Vec<Snap> {
    let params = MapParams {
        neighbors: k,
        iterations: iters,
        ..MapParams::default()
    };
    let mut status = lj_map::prepare(rows, n, dim, &params).unwrap();
    let mut y = lj_map::start_positions(n, None, params.seed);
    let mut out = Vec::new();
    for iteration in 1..=iters {
        status.run(&mut y, iteration);
        if snaps.contains(&iteration) {
            out.push(Snap {
                iteration: iteration as u32,
                kl: status.cost(&y),
                y: y.clone(),
            });
        }
    }
    out
}

/// Fraction of each point's `k` nearest neighbours in layout `a` that are also among its `k`
/// nearest in layout `b` (brute force, ties by index).
fn knn_overlap(a: &[f32], b: &[f32], n: usize, k: usize) -> f64 {
    let near = |y: &[f32], i: usize| -> Vec<usize> {
        let mut d: Vec<(f32, usize)> = (0..n)
            .filter(|&j| j != i)
            .map(|j| {
                (
                    (y[2 * i] - y[2 * j]).powi(2) + (y[2 * i + 1] - y[2 * j + 1]).powi(2),
                    j,
                )
            })
            .collect();
        d.sort_by(|x, y| x.partial_cmp(y).unwrap());
        d.into_iter().take(k).map(|x| x.1).collect()
    };
    let mut hit = 0usize;
    for i in 0..n {
        let na = near(a, i);
        let nb = near(b, i);
        hit += na.iter().filter(|j| nb.contains(j)).count();
    }
    hit as f64 / (n * k) as f64
}

fn compare_snaps(label: &str, ours: &[Snap], theirs: &[Snap], n: usize) {
    assert_eq!(ours.len(), theirs.len(), "{label}: snapshot count");
    for (o, t) in ours.iter().zip(theirs) {
        assert_eq!(o.iteration, t.iteration);
        let differing =
            o.y.iter()
                .zip(&t.y)
                .filter(|(a, b)| a.to_bits() != b.to_bits())
                .count();
        if differing > 0 || o.kl.to_bits() != t.kl.to_bits() {
            let max =
                o.y.iter()
                    .zip(&t.y)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0f32, f32::max);
            let overlap = knn_overlap(&o.y, &t.y, n.min(3000), 10.min(n - 1));
            panic!(
                "{label}: iteration {} differs: {differing} of {} coordinates, max |diff| {max}, \
                 KL rust {} C++ {}, 10-NN overlap {overlap:.4}",
                o.iteration,
                o.y.len(),
                o.kl,
                t.kl
            );
        }
    }
}

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn rng_streams_match() {
    let bin = reference();
    let dir = scratch("rng");
    for (n, dim) in [(61u64, 50u64), (3000, 50), (1000, 7), (20_000, 50)] {
        let out = dir.join("rng.bin");
        run(
            &bin,
            &[
                "rng",
                out.to_str().unwrap(),
                &n.to_string(),
                &dim.to_string(),
                "2000",
            ],
        );
        let bytes = std::fs::read(&out).unwrap();
        let mut rng = Mt19937_64::new(1_234_567_890u64.wrapping_mul(n).wrapping_add(dim));
        for c in bytes[..2000 * 8].as_chunks::<8>().0 {
            assert_eq!(u64::from_le_bytes(*c), rng.next_u64());
        }
        let start = floats(&bytes[2000 * 8..]);
        let ours = lj_map::start_positions(n as usize, None, MapParams::default().seed);
        assert!(start
            .iter()
            .zip(&ours)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
        assert_eq!(start.len(), ours.len());
    }
}

const KNN_CASES: &[Case] = &[
    Case {
        kind: "sphere",
        n: 61,
        dim: 50,
        seed: 1,
    },
    Case {
        kind: "sphere",
        n: 2000,
        dim: 50,
        seed: 2,
    },
    Case {
        kind: "clusters",
        n: 3000,
        dim: 50,
        seed: 3,
    },
    Case {
        kind: "clusters",
        n: 1500,
        dim: 8,
        seed: 4,
    },
    Case {
        kind: "duplicates",
        n: 1200,
        dim: 20,
        seed: 5,
    },
    Case {
        kind: "lattice",
        n: 800,
        dim: 3,
        seed: 6,
    },
    Case {
        kind: "lattice",
        n: 500,
        dim: 2,
        seed: 7,
    },
    Case {
        kind: "identical",
        n: 100,
        dim: 4,
        seed: 0,
    },
];

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn neighbours_and_affinities_match() {
    let bin = reference();
    let gnu = std::env::var_os("LJMAP_REF_GNU").map(PathBuf::from);
    let dir = scratch("knn");
    for c in KNN_CASES {
        let (path, rows) = input(&dir, c);
        for k in [60usize, 15, 1] {
            if k >= c.n {
                continue;
            }
            let ks = k.to_string();
            let label = format!("{} n={} dim={} k={k}", c.kind, c.n, c.dim);
            let mut lists = lj_map::nearest_neighbors(&rows, c.n, c.dim, k, 1).unwrap();
            let threaded = lj_map::nearest_neighbors(&rows, c.n, c.dim, k, 5).unwrap();
            assert_eq!(lists, threaded, "{label}: threads");
            let out = dir.join("knn.bin");
            run(
                &bin,
                &[
                    "knn",
                    path.to_str().unwrap(),
                    out.to_str().unwrap(),
                    "--k",
                    &ks,
                ],
            );
            let theirs = std::fs::read(&out).unwrap();
            assert!(theirs == lists_bytes(&lists), "{label}: neighbours differ");
            if let Some(gnu) = &gnu {
                run(
                    gnu,
                    &[
                        "knn",
                        path.to_str().unwrap(),
                        out.to_str().unwrap(),
                        "--k",
                        &ks,
                    ],
                );
                let g = parse_lists(&std::fs::read(&out).unwrap());
                let rows_differ = g.iter().zip(&lists).filter(|(a, b)| a != b).count();
                let sets_differ = g
                    .iter()
                    .zip(&lists)
                    .filter(|(a, b)| {
                        let mut x: Vec<u32> = a.iter().map(|e| e.0).collect();
                        let mut y: Vec<u32> = b.iter().map(|e| e.0).collect();
                        x.sort();
                        y.sort();
                        x != y
                    })
                    .count();
                println!("libstdc++ vs libc++ {label}: {rows_differ} rows ordered differently, {sets_differ} with a different neighbour set");
            }
            if k < 3 {
                continue;
            }
            let perp = lists[0].len() as f32 / 3.0;
            tsne::gaussian::compute_gaussian_perplexity(&mut lists, perp, 1);
            run(
                &bin,
                &[
                    "gauss",
                    path.to_str().unwrap(),
                    out.to_str().unwrap(),
                    "--k",
                    &ks,
                ],
            );
            assert!(
                std::fs::read(&out).unwrap() == lists_bytes(&lists),
                "{label}: affinities differ"
            );
            tsne::symmetrize::symmetrize_matrix(&mut lists);
            run(
                &bin,
                &[
                    "affin",
                    path.to_str().unwrap(),
                    out.to_str().unwrap(),
                    "--k",
                    &ks,
                ],
            );
            assert!(
                std::fs::read(&out).unwrap() == lists_bytes(&lists),
                "{label}: symmetrized affinities differ"
            );
        }
    }
}

fn embed_case(bin: &Path, dir: &Path, c: &Case, k: usize, iters: usize, snaps: &[usize]) {
    let (path, rows) = input(dir, c);
    let out = dir.join("embed.bin");
    let snap_arg = snaps
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let note = run(
        bin,
        &[
            "embed",
            path.to_str().unwrap(),
            out.to_str().unwrap(),
            "--k",
            &k.to_string(),
            "--iters",
            &iters.to_string(),
            "--snap",
            &snap_arg,
        ],
    );
    let theirs = parse_snaps(&std::fs::read(&out).unwrap(), c.n);
    let ours = rust_snaps(&rows, c.n, c.dim, k, iters, snaps);
    let label = format!("{} n={} dim={} k={k}", c.kind, c.n, c.dim);
    compare_snaps(&label, &ours, &theirs, c.n);
    let last = ours.last().unwrap();
    println!(
        "{label}: bit-identical at iterations {snaps:?}, final KL {} ({})",
        last.kl,
        note.trim()
    );
}

const SNAPS: &[usize] = &[1, 2, 10, 50, 250, 251, 500, 1000];

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn layouts_are_bit_identical() {
    let bin = reference();
    let dir = scratch("embed");
    let cases = [
        Case {
            kind: "clusters",
            n: 61,
            dim: 50,
            seed: 11,
        },
        Case {
            kind: "clusters",
            n: 500,
            dim: 50,
            seed: 12,
        },
        Case {
            kind: "clusters",
            n: 3000,
            dim: 50,
            seed: 13,
        },
        Case {
            kind: "sphere",
            n: 1000,
            dim: 50,
            seed: 14,
        },
        Case {
            kind: "sphere",
            n: 2500,
            dim: 50,
            seed: 15,
        },
        Case {
            kind: "duplicates",
            n: 1500,
            dim: 30,
            seed: 16,
        },
        Case {
            kind: "lattice",
            n: 700,
            dim: 3,
            seed: 17,
        },
        Case {
            kind: "identical",
            n: 150,
            dim: 5,
            seed: 0,
        },
        Case {
            kind: "clusters",
            n: 2000,
            dim: 7,
            seed: 18,
        },
    ];
    for c in &cases {
        embed_case(&bin, &dir, c, 60, 1000, SNAPS);
    }
    // Below the app's 61 rows (the app uses its Kotlin exact t-SNE there): k = n - 1.
    for n in [3usize, 4, 5, 10, 31, 60] {
        let c = Case {
            kind: "clusters",
            n,
            dim: 6,
            seed: n as u64,
        };
        embed_case(&bin, &dir, &c, n - 1, 1000, &[1, 10, 1000]);
    }
}

#[test]
#[ignore = "slow: 10k and 20k rows; needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn large_layouts_are_bit_identical() {
    let bin = reference();
    let dir = scratch("large");
    for c in [
        Case {
            kind: "clusters",
            n: 10_000,
            dim: 50,
            seed: 21,
        },
        Case {
            kind: "sphere",
            n: 10_000,
            dim: 50,
            seed: 22,
        },
        Case {
            kind: "duplicates",
            n: 20_000,
            dim: 50,
            seed: 23,
        },
    ] {
        embed_case(&bin, &dir, &c, 60, 1000, &[1, 10, 50, 250, 1000]);
    }
}

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn app_entry_point_matches_and_cpp_is_thread_independent() {
    let bin = reference();
    let dir = scratch("real");
    let c = Case {
        kind: "clusters",
        n: 1200,
        dim: 50,
        seed: 31,
    };
    let (path, rows) = input(&dir, &c);
    let p = path.to_str().unwrap();
    // LjMapEmbed itself, cold and warm, against ljmap_embed.
    let cold = dir.join("cold.bin");
    run(&bin, &["real", p, cold.to_str().unwrap()]);
    let cold_bytes = std::fs::read(&cold).unwrap();
    assert_eq!(i32::from_le_bytes(cold_bytes[..4].try_into().unwrap()), 0);
    let theirs = floats(&cold_bytes[4..]);
    let mut ours = vec![0f32; c.n * 2];
    assert_eq!(
        lj_map::ljmap_embed(&rows, c.n as i32, c.dim as i32, None, &mut ours, None),
        0
    );
    assert!(
        theirs
            .iter()
            .zip(&ours)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "cold start differs"
    );

    // Warm start from a scaled copy of the result.
    let warm: Vec<f32> = ours.iter().map(|v| v * 0.1).collect();
    let warm_path = dir.join("warm-in.bin");
    data::write_matrix(&warm_path, &warm, c.n, 2).unwrap();
    let warm_out = dir.join("warm.bin");
    run(
        &bin,
        &[
            "real",
            p,
            warm_out.to_str().unwrap(),
            warm_path.to_str().unwrap(),
        ],
    );
    let theirs = floats(&std::fs::read(&warm_out).unwrap()[4..]);
    let mut ours_warm = vec![0f32; c.n * 2];
    assert_eq!(
        lj_map::ljmap_embed(
            &rows,
            c.n as i32,
            c.dim as i32,
            Some(&warm),
            &mut ours_warm,
            None
        ),
        0
    );
    assert!(
        theirs
            .iter()
            .zip(&ours_warm)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "warm start differs"
    );

    // The C++ with several threads (qdtsne num_threads) gives its one-thread result.
    let one = dir.join("t1.bin");
    run(
        &bin,
        &[
            "embed",
            p,
            one.to_str().unwrap(),
            "--threads",
            "1",
            "--nokl",
        ],
    );
    let one = std::fs::read(&one).unwrap();
    assert!(floats(&one[8..])
        .iter()
        .zip(&theirs_cold(&cold_bytes))
        .all(|(a, b)| a.to_bits() == b.to_bits()));
    for t in [2usize, 4, 8] {
        let o = dir.join(format!("t{t}.bin"));
        run(
            &bin,
            &[
                "embed",
                p,
                o.to_str().unwrap(),
                "--threads",
                &t.to_string(),
                "--nokl",
            ],
        );
        assert!(
            std::fs::read(&o).unwrap() == one,
            "C++ with {t} threads differs from 1 thread"
        );
        let params = MapParams {
            threads: t,
            ..MapParams::default()
        };
        let r = lj_map::embed(&rows, c.n, c.dim, None, &params, &mut |_| true).unwrap();
        assert!(
            r.iter().zip(&ours).all(|(a, b)| a.to_bits() == b.to_bits()),
            "Rust with {t} threads differs"
        );
    }
    println!(
        "LjMapEmbed == ljmap_embed (cold and warm); C++ and Rust identical at 1, 2, 4, 8 threads"
    );
}

fn theirs_cold(bytes: &[u8]) -> Vec<f32> {
    floats(&bytes[4..])
}

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn cancellation_points_match() {
    let bin = reference();
    let dir = scratch("cancel");
    let c = Case {
        kind: "sphere",
        n: 61,
        dim: 7,
        seed: 41,
    };
    let (path, rows) = input(&dir, &c);
    let n = c.n;
    for limit in [
        0usize,
        1,
        2,
        30,
        n,
        n + 1,
        n + 2,
        n + 20,
        n + 2 + 999,
        n + 2 + 1000,
        n + 2 + 1001,
    ] {
        let line = run(
            &bin,
            &["cancel", path.to_str().unwrap(), &limit.to_string()],
        );
        let parts: Vec<i64> = line
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let mut calls = 0usize;
        let mut active = || {
            calls += 1;
            calls <= limit
        };
        let mut out = vec![123f32; n * 2];
        let status = lj_map::ljmap_embed(
            &rows,
            n as i32,
            c.dim as i32,
            None,
            &mut out,
            Some(&mut active),
        );
        let untouched = out.iter().all(|&v| v == 123.0);
        assert_eq!(
            (status as i64, calls as i64, i64::from(untouched)),
            (parts[0], parts[1], parts[2]),
            "limit {limit}"
        );
    }
}

#[test]
#[ignore = "needs LJMAP_REF, the C++ built by tests/ref/build.sh"]
fn degenerate_inputs_match() {
    let bin = reference();
    let dir = scratch("degenerate");
    let mut cases: Vec<(&str, Vec<f32>, usize, usize)> = vec![
        ("zeros", vec![0f32; 61 * 7], 61, 7),
        ("identical", data::identical(200, 3), 200, 3),
        ("one column", data::sphere(300, 1, 3), 300, 1),
        (
            "ljmap_test rows",
            (0..61 * 7).map(|i| (i * 19 % 23) as f32 / 23.0).collect(),
            61,
            7,
        ),
    ];
    let mut huge = data::sphere(100, 3, 4);
    huge[0] = 3e38;
    huge[3] = -3e38;
    cases.push(("overflowing distances", huge, 100, 3));
    let mut tiny = data::sphere(100, 3, 5);
    for v in &mut tiny {
        *v *= 1e-30;
    }
    cases.push(("subnormal-scale rows", tiny, 100, 3));
    for (name, rows, n, dim) in cases {
        let path = dir.join("in.bin");
        data::write_matrix(&path, &rows, n, dim).unwrap();
        let out = dir.join("out.bin");
        run(
            &bin,
            &["real", path.to_str().unwrap(), out.to_str().unwrap()],
        );
        let bytes = std::fs::read(&out).unwrap();
        let status = i32::from_le_bytes(bytes[..4].try_into().unwrap());
        let theirs = floats(&bytes[4..]);
        let mut ours = vec![0f32; n * 2];
        let our_status = lj_map::ljmap_embed(&rows, n as i32, dim as i32, None, &mut ours, None);
        assert_eq!(our_status, status, "{name}: status");
        assert!(
            theirs
                .iter()
                .zip(&ours)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "{name}: output"
        );
        println!("{name}: both status {status}");
    }
}
