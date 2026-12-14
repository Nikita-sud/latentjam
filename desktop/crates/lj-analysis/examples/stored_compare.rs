// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Reads a sound-vector file the phone app wrote (`smart_index.<version>.bin`) with this crate's
//! store, recomputes each row's vector from the corpus file it names, and compares.
//!
//! ```text
//! cargo run --release -p lj-analysis --example stored_compare -- <smart_index file> <corpus dir>
//! ```
//!
//! The duration is the desktop decoder's (the file does not record the phone's), so a row whose
//! windows the phone placed elsewhere differs for that reason alone. Per format: rows, rows whose
//! stored halves are equal bit for bit, and the cosine between the stored and recomputed rows.

use std::collections::BTreeMap;
use std::path::Path;

use lj_analysis::audio::decode::probe_duration_ms;
use lj_analysis::audio::{AudioModel, AUDIO_MODEL_VERSION};
use lj_analysis::index::VectorTable;
use lj_analysis::store::{FileStore, IndexStore};

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for (x, y) in a.iter().zip(b) {
        ab += f64::from(*x) * f64::from(*y);
        aa += f64::from(*x) * f64::from(*x);
        bb += f64::from(*y) * f64::from(*y);
    }
    ab / (aa.sqrt() * bb.sqrt())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: stored_compare <smart_index file> <corpus dir>");
        std::process::exit(2);
    }
    let file = Path::new(&args[1]);
    let corpus = Path::new(&args[2]);
    let mut store = FileStore::new(
        file.parent().unwrap(),
        &file.file_name().unwrap().to_string_lossy(),
        true,
    );
    let snapshot = store
        .load_snapshot(AUDIO_MODEL_VERSION)
        .expect("readable")
        .expect("a snapshot of this version");
    println!(
        "rows={} failures={}",
        snapshot.rows.len(),
        snapshot.failed.len()
    );
    let model =
        AudioModel::load(&lj_analysis::assets::models_dir().join(lj_analysis::assets::AUDIO_MODEL))
            .expect("audio model");
    let mut session = model.session();
    let mut by_format: BTreeMap<String, (usize, usize, Vec<f64>)> = BTreeMap::new();
    for row in &snapshot.rows {
        let name = row.id.rsplit('/').next().unwrap_or(&row.id).to_string();
        let path = corpus.join(&name);
        if !path.is_file() {
            continue;
        }
        let format = match name.split_once('_') {
            Some(("tx", rest)) => rest.split_once('.').map_or("", |(_, f)| f).to_string(),
            Some((p, _)) => format!("{p}.{}", name.rsplit('.').next().unwrap_or("")),
            None => name.clone(),
        };
        let duration = probe_duration_ms(&path).ok().flatten().map(|d| d as i64);
        let Ok(Ok(v)) = session.embed(&path, duration, &mut || true) else {
            println!("{name}\tours=failed");
            continue;
        };
        let mut table = VectorTable::new(v.len(), true);
        table.upsert("x", &v).unwrap();
        let ours = table.vector("x").unwrap();
        let equal = ours == row.vector;
        let c = cosine(&ours, &row.vector);
        println!("{name}\tequal={equal}\tcos={c:.6}");
        let e = by_format.entry(format).or_default();
        e.0 += 1;
        e.1 += usize::from(equal);
        e.2.push(c);
    }
    println!("\nformat\trows\tbit_equal\tcos_min\tcos_median");
    for (format, (n, eq, mut cs)) in by_format {
        cs.sort_by(f64::total_cmp);
        println!("{format}\t{n}\t{eq}\t{:.5}\t{:.5}", cs[0], cs[cs.len() / 2]);
    }
}
