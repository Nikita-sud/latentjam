// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map layout against the Kotlin app's output on the stand libraries, bit for bit.
//!
//! `LJ_LAYOUT_GOLDEN` names a folder written by a Kotlin host test
//! (`desktop/tools/phone-outputs/run.sh <dir> layout` makes it as `<dir>/layout`; one subfolder per library):
//! the fused library-mix rows the engine hands the Map (`rows.f32`, `rows.ids`, `meta.txt`), the
//! production layout (`LibraryLayoutRefresh.build` with nothing stored: `layout.xy.f32`,
//! `layout.state` for the refreshable sizes), its IndexStore entries (`layout.store.txt`), the
//! checkpoints (PCA reduction, P, positions after 1, 251 and 1000 iterations), a warm start
//! (`warm_a`/`warm_b`) and, on the Barnes-Hut sizes, a refresh (`refresh_c`/`refresh_d`); plus
//! `math/exp_ln.bin` (the JVM's `exp`, `StrictMath.exp` and `ln` bits). The test is
//! ignored: run it with that folder and `-- --ignored`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use lj_map::kt::barnes_hut_tsne;
use lj_map::kt::fdlibm;
use lj_map::kt::layout_progress::{no_progress, Control};
use lj_map::kt::library_layout::{self, LayoutPoint};
use lj_map::kt::library_layout_refresh;
use lj_map::kt::library_layout_store;
use lj_map::kt::library_vector_fusion::LibraryVectorSource;
use lj_map::kt::library_vector_rows::LibraryVectorRows;
use lj_map::kt::map_refresh_state::map_refresh_state_codec;
use lj_map::kt::{sampled_tsne, tsne};

fn f32s(path: &Path) -> Vec<f32> {
    fs::read(path)
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn i32s(path: &Path) -> Vec<i32> {
    fs::read(path)
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect()
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

/// Equal / total and the largest absolute difference of each compared array.
#[derive(Default)]
struct Tally {
    rows: Vec<(String, usize, usize, f64)>,
}

impl Tally {
    fn floats(&mut self, what: &str, ours: &[f32], theirs: &[f32]) {
        let n = ours.len().max(theirs.len());
        let mut same = 0;
        let mut max = 0.0f64;
        for i in 0..n {
            match (ours.get(i), theirs.get(i)) {
                (Some(a), Some(b)) if a.to_bits() == b.to_bits() => same += 1,
                (Some(a), Some(b)) => max = max.max((f64::from(*a) - f64::from(*b)).abs()),
                _ => max = f64::INFINITY,
            }
        }
        self.rows.push((what.to_string(), same, n, max));
    }

    fn exact<T: PartialEq>(&mut self, what: &str, ours: &[T], theirs: &[T]) {
        let n = ours.len().max(theirs.len());
        let same = (0..n)
            .filter(|&i| ours.get(i).is_some() && ours.get(i) == theirs.get(i))
            .count();
        self.rows.push((
            what.to_string(),
            same,
            n,
            if same == n { 0.0 } else { f64::NAN },
        ));
    }

    fn failures(&self) -> usize {
        self.rows.iter().filter(|r| r.1 != r.2).count()
    }

    fn print(&self, lib: &str) {
        for (what, same, total, max) in &self.rows {
            eprintln!("{lib:22} {what:28} {same:>9} / {total:<9} max|diff| {max:e}");
        }
    }
}

struct Rows {
    ids: Vec<String>,
    matrix: Vec<f32>,
    dim: usize,
    source: LibraryVectorSource,
    fingerprint: i64,
}

impl Rows {
    fn load(dir: &Path, name: &str) -> Rows {
        let meta = fs::read_to_string(dir.join(format!("{name}.meta"))).unwrap();
        let mut parts = meta.split_whitespace();
        let dim: usize = parts.next().unwrap().parse().unwrap();
        let source = LibraryVectorSource::from_name(parts.next().unwrap()).unwrap();
        let fingerprint: i64 = parts.next().unwrap().parse().unwrap();
        Rows {
            ids: lines(&dir.join(format!("{name}.ids"))),
            matrix: f32s(&dir.join(format!("{name}.f32"))),
            dim,
            source,
            fingerprint,
        }
    }

    fn rows(&self) -> LibraryVectorRows<'_> {
        let dim = self.dim;
        let matrix = &self.matrix;
        LibraryVectorRows::new(
            self.ids.clone(),
            dim,
            self.source,
            self.fingerprint,
            move |start, count, out: &mut [f32]| {
                out[..count * dim].copy_from_slice(&matrix[start * dim..(start + count) * dim]);
            },
            || true,
        )
    }
}

fn xy(points: &[LayoutPoint]) -> (Vec<String>, Vec<f32>) {
    (
        points.iter().map(|p| p.track_id.clone()).collect(),
        points.iter().flat_map(|p| [p.x, p.y]).collect(),
    )
}

fn check_points(t: &mut Tally, dir: &Path, name: &str, points: &[LayoutPoint]) {
    let (ids, coords) = xy(points);
    t.exact(
        &format!("{name} ids"),
        &ids,
        &lines(&dir.join(format!("{name}.ids"))),
    );
    t.floats(
        &format!("{name} xy"),
        &coords,
        &f32s(&dir.join(format!("{name}.xy.f32"))),
    );
}

fn previous_of(points: &[LayoutPoint]) -> HashMap<String, [f32; 2]> {
    points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn check_math(t: &mut Tally, dir: &Path) {
    let bytes = fs::read(dir.join("exp_ln.bin")).unwrap();
    let words: Vec<u64> = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_le_bytes(*c))
        .collect();
    let (mut ours_exp, mut jvm_exp, mut strict_exp, mut ours_ln, mut jvm_ln) =
        (vec![], vec![], vec![], vec![], vec![]);
    for w in words.as_chunks::<4>().0 {
        let x = f64::from_bits(w[0]);
        ours_exp.push(fdlibm::exp(x).to_bits());
        jvm_exp.push(w[1]);
        strict_exp.push(w[2]);
        ours_ln.push(fdlibm::log(if x > 0.0 { x } else { -x + 1e-3 }).to_bits());
        jvm_ln.push(w[3]);
    }
    t.exact("exp vs Math.exp", &ours_exp, &jvm_exp);
    t.exact("exp vs StrictMath.exp", &ours_exp, &strict_exp);
    t.exact("log vs Math.log", &ours_ln, &jvm_ln);
}

fn check_library(dir: &Path) -> Tally {
    let mut t = Tally::default();
    let rows = Rows::load(dir, "rows");
    let n = rows.ids.len();
    let dim = rows.dim;
    let meta = fs::read_to_string(dir.join("meta.txt")).unwrap();
    let input_version = meta
        .lines()
        .find_map(|l| l.strip_prefix("inputVersion="))
        .unwrap()
        .to_string();
    assert_eq!(
        input_version,
        lj_map::kt::map_rebuild::refresh_input_version(rows.source, dim)
    );

    // The production path: LibraryLayoutRefresh.build with nothing stored.
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress);
    let built = library_layout_refresh::build(
        &mut rows.rows(),
        &HashMap::new(),
        &input_version,
        &mut control,
        i64::MAX,
    )
    .unwrap()
    .unwrap();
    check_points(&mut t, dir, "layout", &built.points);
    let state_file = dir.join("layout.state");
    match &built.snapshot {
        Some(snapshot) => t.exact(
            "layout state bytes",
            &map_refresh_state_codec::encode(snapshot).unwrap(),
            &fs::read(&state_file).unwrap(),
        ),
        None => t.exact("layout state absent", &[state_file.exists()], &[false]),
    }

    // The IndexStore entries.
    let stored = lines(&dir.join("layout.store.txt"));
    let entries =
        library_layout_store::layout_entries(&built.points, Some(rows.fingerprint)).unwrap();
    let ours: Vec<String> = std::iter::once(library_layout::cache_version().to_string())
        .chain(entries.iter().map(|(k, v)| {
            format!(
                "{} {:x} {:x}",
                hex(k.as_bytes()),
                v[0].to_bits(),
                v[1].to_bits()
            )
        }))
        .collect();
    t.exact("store entries", &ours, &stored);

    // Checkpoints.
    let mut source = |row: usize, out: &mut [f32]| {
        out[..dim].copy_from_slice(&rows.matrix[row * dim..(row + 1) * dim])
    };
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress);
    let reduced = sampled_tsne::reduce(
        &mut source,
        n,
        dim,
        None,
        library_layout::COMPONENTS,
        0x1A_7E27,
        None,
        &mut control,
    )
    .unwrap();
    t.floats("reduced", &reduced, &f32s(&dir.join("reduced.f32")));
    let k = reduced.len() / n;
    let exact = n <= library_layout::EXACT_MAX_TRACKS;
    let embed = |active: &mut dyn FnMut() -> bool| -> Vec<f32> {
        if exact {
            tsne::embed(&reduced, n, k, 0x1A_7E27, None, active)
        } else {
            barnes_hut_tsne::embed(&reduced, n, k, 0x1A_7E27, None, active)
        }
    };
    if exact {
        t.floats(
            "P",
            &tsne::affinities(&reduced, n, k, &mut || true),
            &f32s(&dir.join("p.f32")),
        );
    } else {
        let kk = (n - 1).min(barnes_hut_tsne::NEIGHBORS);
        let nb = barnes_hut_tsne::nearest_neighbours(&reduced, n, k, kk, &mut || true).unwrap();
        t.exact(
            "neighbour index",
            &nb.index,
            &i32s(&dir.join("nb_index.i32")),
        );
        t.floats(
            "neighbour distance",
            &nb.distance,
            &f32s(&dir.join("nb_distance.f32")),
        );
        let p = barnes_hut_tsne::joint_probabilities(&nb, n, kk, &mut || true).unwrap();
        let start: Vec<i32> = p.start.iter().map(|&s| s as i32).collect();
        t.exact("P start", &start, &i32s(&dir.join("p_start.i32")));
        t.exact("P column", &p.column, &i32s(&dir.join("p_column.i32")));
        t.floats("P value", &p.value, &f32s(&dir.join("p_value.f32")));
    }
    let mut polls = 0usize;
    embed(&mut || {
        polls += 1;
        true
    });
    let before = polls - tsne::ITERATIONS;
    let kotlin_polls = fs::read_to_string(dir.join("polls.txt")).unwrap();
    t.exact(
        "polls",
        &[format!("total={polls}\nbefore={before}\n")],
        &[kotlin_polls],
    );
    for done in [1usize, 251, tsne::ITERATIONS] {
        let mut count = 0usize;
        let y = embed(&mut || {
            count += 1;
            count <= before + done
        });
        t.floats(
            &format!("y after {done}"),
            &y,
            &f32s(&dir.join(format!("y{done}.f32"))),
        );
    }

    // Warm start.
    let a = Rows::load(dir, "warm_a_rows");
    let b = Rows::load(dir, "warm_b_rows");
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress);
    let warm_a = library_layout::compute(&mut a.rows(), &HashMap::new(), &mut control, i64::MAX)
        .unwrap()
        .unwrap();
    check_points(&mut t, dir, "warm_a", &warm_a);
    let warm_b =
        library_layout::compute(&mut b.rows(), &previous_of(&warm_a), &mut control, i64::MAX)
            .unwrap()
            .unwrap();
    check_points(&mut t, dir, "warm_b", &warm_b);

    // Refresh.
    if library_layout_refresh::refreshable(n) {
        let c = Rows::load(dir, "refresh_c_rows");
        let d = Rows::load(dir, "refresh_d_rows");
        let built_c = library_layout_refresh::build(
            &mut c.rows(),
            &HashMap::new(),
            &input_version,
            &mut control,
            i64::MAX,
        )
        .unwrap()
        .unwrap();
        check_points(&mut t, dir, "refresh_c", &built_c.points);
        let c_bytes = map_refresh_state_codec::encode(built_c.snapshot.as_ref().unwrap()).unwrap();
        t.exact(
            "refresh_c state bytes",
            &c_bytes,
            &fs::read(dir.join("refresh_c.state")).unwrap(),
        );
        let state = map_refresh_state_codec::read(c_bytes).unwrap();
        let refreshed = library_layout_refresh::refresh(
            &mut d.rows(),
            &previous_of(&built_c.points),
            &state,
            &input_version,
            &mut control,
            false,
            None,
        )
        .unwrap();
        let summary = fs::read_to_string(dir.join("refresh_d.txt")).unwrap();
        match refreshed {
            None => t.exact("refresh_d", &["null\n".to_string()], &[summary]),
            Some(r) => {
                t.exact(
                    "refresh_d summary",
                    &[format!(
                        "refreshed={}\nchanged={}\nstale={}\n",
                        r.refreshed, r.changed_since_full, r.stale
                    )],
                    &[summary],
                );
                check_points(&mut t, dir, "refresh_d", &r.points);
                t.exact(
                    "refresh_d state bytes",
                    &map_refresh_state_codec::encode(r.snapshot.as_ref().unwrap()).unwrap(),
                    &fs::read(dir.join("refresh_d.state")).unwrap(),
                );
            }
        }
    }
    t
}

#[test]
#[ignore = "needs LJ_LAYOUT_GOLDEN, outputs of the Kotlin app"]
fn layouts_equal_the_kotlin_apps_on_the_stand_libraries() {
    let root = std::env::var_os("LJ_LAYOUT_GOLDEN").expect("LJ_LAYOUT_GOLDEN is not set");
    let root = PathBuf::from(root);
    let mut failures = 0;
    if root.join("math").is_dir() {
        let mut t = Tally::default();
        check_math(&mut t, &root.join("math"));
        t.print("math");
        // Reported, not asserted: which JVM exp the layout matches is read from the layouts.
    }
    let mut libs: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("meta.txt").is_file())
        .collect();
    libs.sort();
    assert!(!libs.is_empty(), "no libraries in {}", root.display());
    for lib in libs {
        let started = std::time::Instant::now();
        let t = check_library(&lib);
        let name = lib.file_name().unwrap().to_string_lossy().to_string();
        t.print(&name);
        eprintln!("{name}: {:.1} s", started.elapsed().as_secs_f64());
        failures += t.failures();
    }
    assert_eq!(failures, 0, "comparisons with differences");
}
