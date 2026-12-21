// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Ports of FileIndexStoreTest.kt, HalfIndexStoreTest.kt, VersionedIndexStoreTest.kt and
// SegmentedIndexStoreTest.kt. The phone's segmented tests compare against a frozen copy of the
// 0.9.3 single-file store (oracle093/FileIndexStore093.kt); here the oracle is this crate's own
// single-file store, whose format the half-fixture byte hash pins to the phone's.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::*;
use crate::half;
use crate::kotlin_random::KotlinRandom;
use crate::testutil::TempDir;
use crate::text::TEXT_INDEX_VERSION;

fn row(id: &str, vector: &[f32], identity: Option<&str>) -> StoredRow {
    StoredRow {
        id: id.to_string(),
        vector: vector.to_vec(),
        identity: identity.map(str::to_string),
    }
}

fn snap(rows: Vec<StoredRow>, failed: &[(&str, &str)]) -> Snapshot {
    Snapshot {
        rows,
        failed: failed
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}

fn header(out: &mut Vec<u8>, dim: i32, count: i32, format: i32) {
    out.extend_from_slice(&FILE_MAGIC.to_be_bytes());
    out.extend_from_slice(&format.to_be_bytes());
    if format == 1 {
        out.extend_from_slice(&5u16.to_be_bytes());
        out.extend_from_slice(b"model");
    } else {
        out.extend_from_slice(&5i32.to_be_bytes());
        out.extend_from_slice(b"model");
    }
    out.extend_from_slice(&dim.to_be_bytes());
    out.extend_from_slice(&count.to_be_bytes());
}

fn v2_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as i32).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn f32be(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_bits().to_be_bytes());
}

const FILE_NAME: &str = "smart_index.bin";

// FileIndexStoreTest

#[test]
fn finite_snapshot_round_trips() {
    let dir = TempDir::new("finite");
    let mut store = FileStore::new(dir.path(), FILE_NAME, false);
    let s = snap(
        vec![row("one", &[1.0, 2.0], None), row("two", &[3.0, 4.0], None)],
        &[],
    );
    store.save_snapshot("model", &s).unwrap();
    let loaded = store.load_snapshot("model").unwrap().unwrap();
    assert_eq!(loaded, s);
}

#[test]
fn identities_and_opaque_long_ids_round_trip_without_delimiter_collisions() {
    let dir = TempDir::new("opaque");
    let mut store = FileStore::new(dir.path(), FILE_NAME, false);
    let id = format!("opaque|,\u{0}:{}", "x".repeat(70_000));
    let failed_id = format!("failed|,\u{0}:{}", "y".repeat(70_000));
    let s = Snapshot {
        rows: vec![row(&id, &[1.0, 2.0], Some("audio-v1|5:a|b:c|3:x,y"))],
        failed: vec![(failed_id, "audio-v1|failure-content-identity".into())],
    };
    store.save_snapshot("model", &s).unwrap();
    assert_eq!(store.load_snapshot("model").unwrap().unwrap(), s);
}

#[test]
fn v2_identity_snapshot_remains_readable_without_failure_metadata() {
    let dir = TempDir::new("v2");
    let mut b = Vec::new();
    header(&mut b, 2, 1, 2);
    v2_string(&mut b, "v2");
    f32be(&mut b, 1.0);
    f32be(&mut b, 0.0);
    v2_string(&mut b, "audio-v1|old-identity");
    fs::write(dir.path().join(FILE_NAME), &b).unwrap();
    let loaded = FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.row("v2").unwrap().identity.as_deref(),
        Some("audio-v1|old-identity")
    );
    assert!(loaded.failed.is_empty());
}

#[test]
fn legacy_vector_only_snapshot_loads_without_identity_metadata() {
    let dir = TempDir::new("v1");
    let mut b = Vec::new();
    header(&mut b, 2, 1, 1);
    b.extend_from_slice(&6u16.to_be_bytes());
    b.extend_from_slice(b"legacy");
    f32be(&mut b, 1.0);
    f32be(&mut b, 0.0);
    fs::write(dir.path().join(FILE_NAME), &b).unwrap();
    let loaded = FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.rows.len(), 1);
    assert_eq!(loaded.rows[0].id, "legacy");
    assert!(loaded.rows[0].identity.is_none());
}

#[test]
fn modified_utf8_reads_javas_null_and_surrogate_pairs() {
    let dir = TempDir::new("mutf8");
    let mut b = Vec::new();
    header(&mut b, 1, 1, 1);
    // "a", U+0000 as C0 80, U+1F600 as the CESU-8 surrogate pair ED A0 BD ED B8 80.
    let id = [b'a', 0xC0, 0x80, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80];
    b.extend_from_slice(&(id.len() as u16).to_be_bytes());
    b.extend_from_slice(&id);
    f32be(&mut b, 1.0);
    fs::write(dir.path().join(FILE_NAME), &b).unwrap();
    let loaded = FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.rows[0].id, "a\u{0}\u{1F600}");
}

fn write_header_only(dir: &Path, dim: i32, count: i32) {
    let mut b = Vec::new();
    header(&mut b, dim, count, 2);
    fs::write(dir.join(FILE_NAME), &b).unwrap();
}

#[test]
fn oversized_dimension_is_rejected_before_allocation() {
    let dir = TempDir::new("dim");
    write_header_only(dir.path(), MAX_DIMENSION + 1, 1);
    assert!(FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .is_none());
}

#[test]
fn non_finite_rows_are_not_restored() {
    let dir = TempDir::new("nan");
    let mut b = Vec::new();
    header(&mut b, 2, 2, 2);
    v2_string(&mut b, "bad");
    f32be(&mut b, f32::NAN);
    f32be(&mut b, 0.0);
    b.extend_from_slice(&(-1i32).to_be_bytes());
    v2_string(&mut b, "good");
    f32be(&mut b, 1.0);
    f32be(&mut b, 0.0);
    b.extend_from_slice(&(-1i32).to_be_bytes());
    fs::write(dir.path().join(FILE_NAME), &b).unwrap();
    let loaded = FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded
            .rows
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["good"]
    );
}

#[test]
fn trailing_bytes_invalidate_snapshot() {
    let dir = TempDir::new("trailing");
    let mut b = Vec::new();
    header(&mut b, 2, 0, 2);
    b.push(1);
    fs::write(dir.path().join(FILE_NAME), &b).unwrap();
    assert!(FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .is_none());
}

#[test]
fn save_rejects_non_finite_vectors() {
    let dir = TempDir::new("save-nan");
    let mut store = FileStore::new(dir.path(), FILE_NAME, false);
    let r = store.save_snapshot(
        "model",
        &snap(vec![row("bad", &[f32::NEG_INFINITY], None)], &[]),
    );
    assert!(matches!(r, Err(SaveError::Invalid(_))));
}

#[test]
fn snapshot_size_envelope_matches_the_64_mib_boundary() {
    assert_eq!(MAX_SNAPSHOT_BYTES, 64 * 1024 * 1024);
}

#[test]
fn file_larger_than_the_snapshot_envelope_is_rejected_before_decoding() {
    let dir = TempDir::new("sparse");
    let f = fs::File::create(dir.path().join(FILE_NAME)).unwrap();
    f.set_len(MAX_SNAPSHOT_BYTES as u64 + 1).unwrap();
    drop(f);
    assert!(FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .is_none());
}

#[test]
fn row_header_must_fit_the_declared_file_before_any_vector_loop() {
    let dir = TempDir::new("rows");
    write_header_only(dir.path(), MAX_DIMENSION, 5000);
    assert!(FileStore::new(dir.path(), FILE_NAME, false)
        .load_snapshot("model")
        .unwrap()
        .is_none());
}

#[test]
fn save_uses_the_same_size_envelope_and_preserves_the_previous_snapshot_on_rejection() {
    let dir = TempDir::new("envelope");
    let mut store = FileStore::with_limit(dir.path(), "small-envelope.bin", 48, false);
    store
        .save_snapshot("model", &snap(vec![row("one", &[1.0], None)], &[]))
        .unwrap();
    let identity = "x".repeat(20);
    let r = store.save_snapshot(
        "model",
        &snap(vec![row("one", &[1.0], Some(&identity))], &[]),
    );
    assert!(matches!(r, Err(SaveError::Invalid(_))));
    let loaded = store.load_snapshot("model").unwrap().unwrap();
    assert_eq!(loaded.rows, vec![row("one", &[1.0], None)]);
}

#[test]
fn a_truncated_file_is_still_no_snapshot() {
    let dir = TempDir::new("truncated");
    let mut store = FileStore::new(dir.path(), FILE_NAME, false);
    store
        .save_snapshot("model", &snap(vec![row("one", &[1.0, 2.0], None)], &[]))
        .unwrap();
    let path = dir.path().join(FILE_NAME);
    let b = fs::read(&path).unwrap();
    fs::write(&path, &b[..b.len() - 3]).unwrap();
    assert!(store.load_snapshot("model").unwrap().is_none());
}

#[test]
fn another_model_version_or_a_duplicate_id_is_no_snapshot() {
    let dir = TempDir::new("version");
    let mut store = FileStore::new(dir.path(), FILE_NAME, true);
    store
        .save_snapshot("model", &snap(vec![row("one", &[1.0], None)], &[]))
        .unwrap();
    assert!(store.load_snapshot("other").unwrap().is_none());
    assert!(store
        .save_snapshot(
            "model",
            &snap(vec![row("a", &[1.0], None), row("a", &[2.0], None)], &[])
        )
        .is_err());
    assert!(store
        .save_snapshot("model", &snap(vec![row("a", &[1.0], None)], &[("a", "x")]))
        .is_err());
}

// HalfIndexStoreTest

fn vectors(n: usize, dim: usize, seed: i32) -> Vec<(String, Vec<f32>)> {
    let mut random = KotlinRandom::new(seed);
    (0..n)
        .map(|i| {
            let v = (0..dim)
                .map(|_| (random.next_double() * 2.0 - 1.0) as f32 * 0.06)
                .collect();
            (format!("t{i}"), v)
        })
        .collect()
}

fn half_snapshot(n: usize) -> Snapshot {
    Snapshot {
        rows: vectors(n, 960, 1)
            .into_iter()
            .map(|(id, v)| {
                let identity = format!("audio|{id}");
                StoredRow {
                    id,
                    vector: v,
                    identity: Some(identity),
                }
            })
            .collect(),
        failed: vec![("failed".into(), "audio|failed".into())],
    }
}

fn version_of(path: &Path) -> i32 {
    let b = fs::read(path).unwrap();
    i32::from_be_bytes(b[4..8].try_into().unwrap())
}

fn rounded(v: &[f32]) -> Vec<f32> {
    v.iter().map(|&x| half::round(x)).collect()
}

#[test]
fn halves_round_trip_at_half_the_size() {
    let dir = TempDir::new("halves");
    let original = half_snapshot(50);
    FileStore::new(dir.path(), "floats.bin", false)
        .save_snapshot("model", &original)
        .unwrap();
    let mut halves = FileStore::new(dir.path(), "halves.bin", true);
    halves.save_snapshot("model", &original).unwrap();
    let floats = fs::metadata(dir.path().join("floats.bin")).unwrap().len();
    let halves_len = fs::metadata(dir.path().join("halves.bin")).unwrap().len();
    assert_eq!(4, version_of(&dir.path().join("halves.bin")));
    assert!((halves_len as f64) < floats as f64 * 0.55);
    let loaded = halves.load_snapshot("model").unwrap().unwrap();
    for (a, b) in original.rows.iter().zip(&loaded.rows) {
        assert_eq!(a.id, b.id);
        assert_eq!(rounded(&a.vector), b.vector);
        assert_eq!(a.identity, b.identity);
    }
    assert_eq!(original.failed, loaded.failed);
}

#[test]
fn a_float_file_is_rewritten_as_halves_on_its_first_streamed_load() {
    let dir = TempDir::new("migrate");
    let original = half_snapshot(120);
    let path = dir.path().join("index.bin");
    FileStore::new(dir.path(), "index.bin", false)
        .save_snapshot("model", &original)
        .unwrap();
    let before = fs::metadata(&path).unwrap().len();
    let mut store = FileStore::new(dir.path(), "index.bin", true);
    let mut rows = HashMap::new();
    let failed = store
        .load_rows("model", &mut |id, v, _| {
            rows.insert(id, v);
        })
        .unwrap()
        .unwrap();
    for r in &original.rows {
        assert_eq!(r.vector, rows[&r.id]);
    }
    assert_eq!(original.failed, failed);
    assert_eq!(4, version_of(&path));
    assert!((fs::metadata(&path).unwrap().len() as f64) < before as f64 * 0.55);
    assert!(fs::read_dir(dir.path()).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".half")));
    let again = store.load_snapshot("model").unwrap().unwrap();
    for (a, b) in original.rows.iter().zip(&again.rows) {
        assert_eq!(rounded(&a.vector), b.vector);
        assert_eq!(a.identity, b.identity);
    }
}

#[test]
fn a_float_file_is_rewritten_on_a_snapshot_load_too() {
    let dir = TempDir::new("migrate2");
    FileStore::new(dir.path(), "index.bin", false)
        .save_snapshot("model", &half_snapshot(10))
        .unwrap();
    FileStore::new(dir.path(), "index.bin", true)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(4, version_of(&dir.path().join("index.bin")));
}

#[test]
fn a_migration_that_cannot_be_staged_leaves_the_float_file_as_it_was() {
    let dir = TempDir::new("staged");
    let original = half_snapshot(20);
    FileStore::new(dir.path(), "index.bin", false)
        .save_snapshot("model", &original)
        .unwrap();
    let bytes = fs::read(dir.path().join("index.bin")).unwrap();
    fs::create_dir_all(dir.path().join("index.bin.half").join("x")).unwrap();
    let loaded = FileStore::new(dir.path(), "index.bin", true)
        .load_snapshot("model")
        .unwrap()
        .unwrap();
    assert_eq!(bytes, fs::read(dir.path().join("index.bin")).unwrap());
    assert_eq!(loaded.rows.len(), original.rows.len());
}

#[test]
fn a_float_store_keeps_writing_floats() {
    let dir = TempDir::new("text");
    let mut store = FileStore::new(dir.path(), "text.bin", false);
    store.save_snapshot("model", &half_snapshot(5)).unwrap();
    store.load_snapshot("model").unwrap().unwrap();
    assert_eq!(3, version_of(&dir.path().join("text.bin")));
}

#[test]
fn a_half_file_is_left_alone() {
    let dir = TempDir::new("alone");
    let mut store = FileStore::new(dir.path(), "index.bin", true);
    store.save_snapshot("model", &half_snapshot(5)).unwrap();
    let bytes = fs::read(dir.path().join("index.bin")).unwrap();
    store.load_snapshot("model").unwrap().unwrap();
    assert_eq!(bytes, fs::read(dir.path().join("index.bin")).unwrap());
}

/// The fixed snapshot the phone (Android and iOS) encodes to bytes whose FNV-1a hash is pinned.
#[test]
fn halves_are_the_same_bytes_as_on_the_phone() {
    let dir = TempDir::new("fixture");
    let fixture = Snapshot {
        rows: vec![
            row("a", &[0.1, -0.25, 1.0 / 3.0], Some("audio|a")),
            row("b", &[1.0, 0.0, -0.5], None),
        ],
        failed: vec![("c".into(), "audio|c".into())],
    };
    FileStore::new(dir.path(), "fixture.bin", true)
        .save_snapshot("model", &fixture)
        .unwrap();
    let mut hash: i64 = -0x340d_631b_7bdd_dcdb;
    for b in fs::read(dir.path().join("fixture.bin")).unwrap() {
        hash = (hash ^ i64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    assert_eq!(8796708692808073593i64, hash);
}

// VersionedIndexStoreTest

type Files = Arc<Mutex<HashMap<String, (String, Vec<(String, Vec<f32>)>)>>>;

/// A file of `files` by name, holding one version's rows; `damaged_after` rows, then damage.
struct MemStore {
    files: Files,
    name: String,
    damaged_after: Option<usize>,
}

impl IndexStore for MemStore {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        let files = self.files.lock().unwrap();
        let Some((v, rows)) = files.get(&self.name) else {
            return Ok(None);
        };
        if v != version {
            return Ok(None);
        }
        for (i, (id, vector)) in rows.iter().enumerate() {
            if self.damaged_after == Some(i) {
                return Ok(None);
            }
            row(id.clone(), vector.clone(), None);
        }
        Ok(if self.damaged_after.is_some() {
            None
        } else {
            Some(Vec::new())
        })
    }

    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        let rows = snapshot
            .rows
            .iter()
            .map(|r| (r.id.clone(), r.vector.clone()))
            .collect();
        self.files
            .lock()
            .unwrap()
            .insert(self.name.clone(), (version.to_string(), rows));
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.files.lock().unwrap().remove(&self.name);
        Ok(())
    }
}

fn versioned(files: &Files, damaged_after: Option<usize>) -> VersionedStore {
    let files = files.clone();
    VersionedStore::new(
        "smart_index",
        Box::new(move |name| {
            Box::new(MemStore {
                files: files.clone(),
                name: name.to_string(),
                damaged_after,
            })
        }),
    )
}

fn one(x: f32) -> Snapshot {
    snap(vec![row("t", &[x], None)], &[])
}

fn first_value(s: Option<Snapshot>) -> f32 {
    s.unwrap().rows[0].vector[0]
}

#[test]
fn two_encoders_keep_their_own_vectors_and_the_legacy_file_is_adopted_then_retired() {
    let files: Files = Arc::default();
    files.lock().unwrap().insert(
        "smart_index.bin".into(),
        ("A".into(), vec![("t".into(), vec![1.0])]),
    );
    let mut store = versioned(&files, None);
    assert!(store.load_snapshot("B").unwrap().is_none());
    assert_eq!(1.0, first_value(store.load_snapshot("A").unwrap()));
    store.save_snapshot("A", &one(1.0)).unwrap();
    store.save_snapshot("B", &one(2.0)).unwrap();
    let keys: HashSet<String> = files.lock().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        HashSet::from([
            "smart_index.A.bin".to_string(),
            "smart_index.B.bin".to_string()
        ])
    );
    assert_eq!(2.0, first_value(store.load_snapshot("B").unwrap()));
    assert_eq!(1.0, first_value(store.load_snapshot("A").unwrap()));
    assert_eq!(
        "smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.bin",
        file_name_for("smart_index", "mnv4-960-clean-a0-fma-v1-p50q4aq")
    );
    assert_eq!(
        "smart_energy.semantic-energy-v1-x_y.bin",
        file_name_for("smart_energy", "semantic-energy-v1-x/y")
    );
    // Beyond the phone's test: a non-BMP character is two UTF-16 units, so two underscores; a
    // non-ASCII letter stays.
    assert_eq!("b.é__.bin", file_name_for("b", "é😀"));
}

#[test]
fn rows_stream_through_and_the_legacy_file_is_read_only_when_the_version_file_gave_nothing() {
    let files: Files = Arc::default();
    files.lock().unwrap().insert(
        "smart_index.bin".into(),
        ("A".into(), vec![("t".into(), vec![1.0])]),
    );
    let mut got = Vec::new();
    assert!(versioned(&files, None)
        .load_rows("A", &mut |_, v, _| got.push(v[0]))
        .unwrap()
        .is_some());
    assert_eq!(got, [1.0]);
    files.lock().unwrap().insert(
        "smart_index.A.bin".into(),
        (
            "A".into(),
            vec![("a".into(), vec![5.0]), ("b".into(), vec![6.0])],
        ),
    );
    got.clear();
    assert!(versioned(&files, Some(1))
        .load_rows("A", &mut |_, v, _| got.push(v[0]))
        .unwrap()
        .is_none());
    assert_eq!(got, [5.0]);
}

// SegmentedIndexStoreTest

const VERSION: &str = "v";

fn lister(dir: &Path) -> segmented::NameLister {
    let dir = dir.to_path_buf();
    Box::new(move || {
        Ok(fs::read_dir(&dir)?
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect())
    })
}

fn files_in(dir: &Path) -> segmented::SegmentFactory {
    let dir = dir.to_path_buf();
    Box::new(move |name| Box::new(FileStore::new(&dir, name, true)))
}

fn segmented_store(dir: &Path, rows: usize) -> SegmentedStore {
    SegmentedStore::with_limits(
        "smart_index.v.bin",
        files_in(dir),
        lister(dir),
        rows,
        SEGMENT_BYTES,
    )
}

/// What an engine adopts from a load: the first row of each id in delivery order, as halves, and
/// the failures not adopted.
#[derive(Debug, PartialEq)]
struct Restored {
    ids: Vec<String>,
    halves: Vec<Vec<u16>>,
    identities: Vec<Option<String>>,
    failures: Vec<(String, String)>,
}

fn restore(store: &mut dyn IndexStore) -> Option<Restored> {
    let mut r = Restored {
        ids: vec![],
        halves: vec![],
        identities: vec![],
        failures: vec![],
    };
    let mut seen = HashSet::new();
    let failed = store
        .load_rows(VERSION, &mut |id, vector, identity| {
            if seen.insert(id.clone()) {
                r.ids.push(id);
                r.halves
                    .push(vector.iter().map(|&x| half::to_half(x)).collect());
                r.identities.push(identity);
            }
        })
        .unwrap()?;
    r.failures = failed
        .into_iter()
        .filter(|(id, _)| !seen.contains(id))
        .collect();
    Some(r)
}

fn same(oracle: &Option<Restored>, actual: &Option<Restored>) -> bool {
    match (oracle, actual) {
        (None, a) => a.as_ref().is_none_or(|a| a.ids.is_empty()),
        (Some(o), None) => o.ids.is_empty() && o.failures.is_empty(),
        (Some(o), Some(a)) => o == a,
    }
}

#[track_caller]
fn assert_same(oracle: &Option<Restored>, actual: &Option<Restored>, step: &str) {
    assert!(same(oracle, actual), "{step}: {oracle:?} vs {actual:?}");
}

/// The index's order semantics: a replaced id keeps its place, a new one goes last.
#[derive(Default)]
struct Model {
    rows: Vec<(String, Vec<f32>)>,
    identities: HashMap<String, String>,
    failures: Vec<(String, String)>,
}

impl Model {
    fn snapshot(&self) -> Snapshot {
        let ids: HashSet<&str> = self.rows.iter().map(|r| r.0.as_str()).collect();
        Snapshot {
            rows: self
                .rows
                .iter()
                .map(|(id, v)| StoredRow {
                    id: id.clone(),
                    vector: v.clone(),
                    identity: Some(self.identities[id].clone()),
                })
                .collect(),
            failed: self
                .failures
                .iter()
                .filter(|(id, _)| !ids.contains(id.as_str()))
                .cloned()
                .collect(),
        }
    }

    fn has(&self, id: &str) -> bool {
        self.rows.iter().any(|r| r.0 == id)
    }

    fn remove_failure(&mut self, id: &str) {
        self.failures.retain(|f| f.0 != id);
    }
}

fn hex_long(random: &mut KotlinRandom) -> String {
    let hi = i64::from(random.next_int()) << 32;
    let lo = i64::from(random.next_int());
    format!("#d1:{:x}", hi.wrapping_add(lo) as u64)
}

fn list_bins(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".bin"))
        .collect();
    v.sort();
    v
}

#[test]
fn random_sequences_restore_what_the_single_file_store_restores() {
    const SEQUENCES: i32 = 200;
    const OPS: usize = 60;
    let root = TempDir::new("sequences");
    let dim = 16;
    for sequence in 0..SEQUENCES {
        let mut random = KotlinRandom::new(sequence);
        let dir = root.path().join(format!("seq{sequence}"));
        let oracle_dir = root.path().join(format!("oracle{sequence}"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&oracle_dir).unwrap();
        let mut oracle = FileStore::new(&oracle_dir, "smart_index.v.bin", true);
        let rows = 1 + random.next_int_until(6) as usize;
        let mut store = segmented_store(&dir, rows);
        let mut model = Model::default();
        let pool: Vec<String> = (0..40)
            .map(|i| format!("t{i}-{}", "x".repeat(random.next_int_until(3) as usize)))
            .collect();
        let vector = |random: &mut KotlinRandom| -> Vec<f32> {
            (0..dim).map(|_| random.next_float() * 2.0 - 1.0).collect()
        };
        for step in 0..OPS {
            let label = format!("sequence {sequence} step {step}");
            match random.next_int_until(12) {
                11 => {
                    let id = pool[random.next_int_until(pool.len() as i32) as usize].clone();
                    if !model.has(&id) {
                        let v = vector(&mut random);
                        model.rows.insert(0, (id.clone(), v));
                        model.remove_failure(&id);
                        let identity = hex_long(&mut random);
                        model.identities.insert(id, identity);
                    }
                }
                0..=2 => {
                    let id = pool[random.next_int_until(pool.len() as i32) as usize].clone();
                    if !model.has(&id) {
                        model.remove_failure(&id);
                        let v = vector(&mut random);
                        model.rows.push((id.clone(), v));
                        let identity = hex_long(&mut random);
                        model.identities.insert(id, identity);
                    }
                }
                3 => {
                    if !model.rows.is_empty() {
                        let i = random.next_int_until(model.rows.len() as i32) as usize;
                        model.rows[i].1 = vector(&mut random);
                        if random.next_boolean() {
                            let identity = hex_long(&mut random);
                            model.identities.insert(model.rows[i].0.clone(), identity);
                        }
                    }
                }
                4 => {
                    if !model.rows.is_empty() {
                        let i = random.next_int_until(model.rows.len() as i32) as usize;
                        model.rows.remove(i);
                    }
                }
                5 => {
                    let id = pool[random.next_int_until(pool.len() as i32) as usize].clone();
                    if !model.has(&id) {
                        let value = format!("failure-{}", random.next_int_until(9));
                        match model.failures.iter_mut().find(|f| f.0 == id) {
                            Some(f) => f.1 = value,
                            None => model.failures.push((id, value)),
                        }
                    }
                }
                6 => {
                    if !model.failures.is_empty() {
                        let i = random.next_int_until(model.failures.len() as i32) as usize;
                        model.failures.remove(i);
                    }
                }
                7 | 8 => {
                    let s = model.snapshot();
                    oracle.save_snapshot(VERSION, &s).unwrap();
                    store.save_snapshot(VERSION, &s).unwrap();
                }
                9 => {
                    let rows = 1 + random.next_int_until(6) as usize;
                    store = segmented_store(&dir, rows);
                    let actual = restore(&mut store);
                    assert_same(&restore(&mut oracle), &actual, &label);
                    if let Some(actual) = actual {
                        model.rows.clear();
                        for (i, id) in actual.ids.iter().enumerate() {
                            let v = actual.halves[i]
                                .iter()
                                .map(|&h| half::to_float(h))
                                .collect();
                            model.rows.push((id.clone(), v));
                            model
                                .identities
                                .insert(id.clone(), actual.identities[i].clone().unwrap());
                        }
                        model.failures = actual.failures.clone();
                    }
                }
                10 if random.next_int_until(8) == 0 => {
                    oracle.clear().unwrap();
                    store.clear().unwrap();
                    model.rows.clear();
                    model.failures.clear();
                    assert!(list_bins(&dir).is_empty(), "{label}: clear");
                }
                _ => {}
            }
        }
        let s = model.snapshot();
        oracle.save_snapshot(VERSION, &s).unwrap();
        store.save_snapshot(VERSION, &s).unwrap();
        assert_same(
            &restore(&mut oracle),
            &restore(&mut segmented_store(&dir, 5)),
            &format!("sequence {sequence} final"),
        );
    }
}

#[test]
fn only_changed_segments_are_written() {
    let dir = TempDir::new("changed");
    let mut store = segmented_store(dir.path(), 4);
    let mut rows: Vec<StoredRow> = (0..10)
        .map(|i| {
            let v: Vec<f32> = (0..8).map(|v| (i * 8 + v) as f32 / 100.0).collect();
            row(&format!("t{i}"), &v, Some(&format!("#d1:t{i}")))
        })
        .collect();
    store
        .save_snapshot(VERSION, &snap(rows.clone(), &[]))
        .unwrap();
    let contents = |dir: &Path| -> HashMap<String, Vec<u8>> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_name().to_string_lossy().contains(".s"))
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    };
    let before = contents(dir.path());
    assert_eq!(before.len(), 3);
    // Mark the files, so a rewrite (which would restore the real bytes) shows.
    for name in before.keys() {
        let path = dir.path().join(name);
        let mut b = fs::read(&path).unwrap();
        b.push(0);
        fs::write(&path, b).unwrap();
    }
    rows.push(row("t10", &[0.5; 8], Some("#d1:t10")));
    store.save_snapshot(VERSION, &snap(rows, &[])).unwrap();
    let after = contents(dir.path());
    for n in ["smart_index.v.s000000.bin", "smart_index.v.s000001.bin"] {
        assert_eq!(after[n].last(), Some(&0), "{n} untouched");
    }
    assert!(after.contains_key("smart_index.v.s000003.bin"));
    assert!(!after.contains_key("smart_index.v.s000002.bin"));
}

#[test]
fn a_single_file_of_an_earlier_build_is_read_then_segmented() {
    let dir = TempDir::new("single");
    let mut old = FileStore::new(dir.path(), "smart_index.v.bin", true);
    let rows: Vec<StoredRow> = (0..12)
        .map(|i| {
            let v: Vec<f32> = (0..8).map(|v| (i - v) as f32 / 50.0).collect();
            row(&format!("t{i}"), &v, Some(&format!("#d1:t{i}")))
        })
        .collect();
    let s = snap(rows, &[("bad", "f")]);
    old.save_snapshot(VERSION, &s).unwrap();
    let expected = restore(&mut old);
    let mut store = segmented_store(dir.path(), 5);
    assert_same(&expected, &restore(&mut store), "migration read");
    store.save_snapshot(VERSION, &s).unwrap();
    assert!(!dir.path().join("smart_index.v.bin").exists());
    let segment_files = list_bins(dir.path())
        .into_iter()
        .filter(|n| {
            n.starts_with("smart_index.v.s") && n.len() == "smart_index.v.s000000.bin".len()
        })
        .count();
    assert_eq!(4, segment_files);
    assert_same(
        &expected,
        &restore(&mut segmented_store(dir.path(), 5)),
        "after migration",
    );
}

#[test]
fn a_migration_cut_short_still_restores_every_row() {
    let dir = TempDir::new("cutshort");
    let rows: Vec<StoredRow> = (0..12)
        .map(|i| {
            let v: Vec<f32> = (0..8).map(|v| (i + v) as f32 / 70.0).collect();
            row(&format!("t{i}"), &v, Some(&format!("#d1:t{i}")))
        })
        .collect();
    FileStore::new(dir.path(), "smart_index.v.bin", true)
        .save_snapshot(VERSION, &snap(rows.clone(), &[]))
        .unwrap();
    FileStore::new(dir.path(), "smart_index.v.s000000.bin", true)
        .save_snapshot(VERSION, &snap(rows[..5].to_vec(), &[]))
        .unwrap();
    let restored = restore(&mut segmented_store(dir.path(), 5)).unwrap();
    assert_eq!(
        restored.ids,
        rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn a_damaged_segment_loses_only_its_rows() {
    let root = TempDir::new("damaged");
    for damage in ["truncated", "zeroed"] {
        let dir = root.path().join(damage);
        fs::create_dir_all(&dir).unwrap();
        let rows: Vec<StoredRow> = (0..12)
            .map(|i| {
                let v: Vec<f32> = (0..8).map(|v| (i + v) as f32 / 30.0).collect();
                row(&format!("t{i}"), &v, Some(&format!("#d1:t{i}")))
            })
            .collect();
        segmented_store(&dir, 4)
            .save_snapshot(VERSION, &snap(rows, &[]))
            .unwrap();
        let middle = dir.join("smart_index.v.s000001.bin");
        let mut b = fs::read(&middle).unwrap();
        if damage == "truncated" {
            b.truncate(b.len() / 2);
        } else {
            b[29..35].fill(0);
        }
        fs::write(&middle, b).unwrap();
        if damage == "zeroed" {
            assert!(FileStore::new(&dir, "smart_index.v.s000001.bin", true)
                .load_rows(VERSION, &mut |_, _, _| {})
                .unwrap()
                .is_some());
        }
        let restored = restore(&mut segmented_store(&dir, 4)).expect(damage);
        let expected: Vec<String> = (0..4).chain(8..12).map(|i| format!("t{i}")).collect();
        assert_eq!(restored.ids, expected, "{damage}");
    }
}

/// A file store whose writes and deletes stop working after `budget` of them.
struct Dying {
    inner: FileStore,
    budget: Arc<Mutex<i32>>,
}

impl Dying {
    fn spend(&self) -> std::io::Result<()> {
        let mut b = self.budget.lock().unwrap();
        *b -= 1;
        if *b < 0 {
            return Err(std::io::Error::other("killed"));
        }
        Ok(())
    }
}

impl IndexStore for Dying {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        self.inner.load_rows(version, row)
    }
    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        self.spend()?;
        self.inner.save_snapshot(version, snapshot)
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.spend()?;
        self.inner.clear()
    }
    fn retire(&mut self) -> std::io::Result<()> {
        // Kotlin's delegation: retire goes to the inner store's own retire, not through clear.
        self.inner.retire()
    }
}

fn dying_store(dir: &Path, budget: &Arc<Mutex<i32>>) -> SegmentedStore {
    let dir2 = dir.to_path_buf();
    let budget = budget.clone();
    SegmentedStore::with_limits(
        "smart_index.v.bin",
        Box::new(move |name| {
            Box::new(Dying {
                inner: FileStore::new(&dir2, name, true),
                budget: budget.clone(),
            })
        }),
        lister(dir),
        4,
        SEGMENT_BYTES,
    )
}

fn rows_of(range: std::ops::RangeInclusive<i32>, salt: i32) -> Vec<(String, Vec<f32>)> {
    range
        .map(|i| {
            let v = (0..8)
                .map(|v| ((i * 31 + v * 7 + salt) % 97) as f32 / 97.0)
                .collect();
            (format!("t{i}"), v)
        })
        .collect()
}

fn with_ids(
    rows: &[(String, Vec<f32>)],
    failed: &[(&str, &str)],
    suffix: impl Fn(&str) -> &'static str,
) -> Snapshot {
    Snapshot {
        rows: rows
            .iter()
            .map(|(id, v)| StoredRow {
                id: id.clone(),
                vector: v.clone(),
                identity: Some(format!("#d1:{id}{}", suffix(id))),
            })
            .collect(),
        failed: failed
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}

fn expected(root: &Path, s: &Snapshot, tag: &str) -> Option<Restored> {
    let dir = root.join(format!("expect-{tag}"));
    fs::create_dir_all(&dir).unwrap();
    let mut oracle = FileStore::new(&dir, "x.bin", true);
    oracle.save_snapshot(VERSION, s).unwrap();
    restore(&mut oracle)
}

#[test]
fn a_save_cut_at_any_file_restores_exactly_the_old_or_the_new_snapshot() {
    let root = TempDir::new("cut");
    let before = rows_of(0..=13, 0);
    let mut after: Vec<(String, Vec<f32>)> = before
        .iter()
        .filter(|(id, _)| id != "t2" && id != "t9")
        .cloned()
        .collect();
    for r in after.iter_mut() {
        if r.0 == "t5" {
            r.1 = vec![0.25; 8];
        }
    }
    after.extend(rows_of(14..=22, 1));
    let old = with_ids(&before, &[("f1", "a")], |_| "");
    let new = with_ids(&after, &[("f1", "a"), ("f2", "b")], |id| {
        if id == "t5" {
            "x"
        } else {
            ""
        }
    });
    let expected_old = expected(root.path(), &old, "old");
    let expected_new = expected(root.path(), &new, "new");
    let mut cuts = 0;
    for budget in 0..=40 {
        let dir = root.path().join(format!("cut{budget}"));
        fs::create_dir_all(&dir).unwrap();
        let mut s = segmented_store(&dir, 4);
        s.load_rows(VERSION, &mut |_, _, _| {}).unwrap();
        s.save_snapshot(VERSION, &old).unwrap();
        let left = Arc::new(Mutex::new(budget));
        let mut dying = dying_store(&dir, &left);
        dying.load_rows(VERSION, &mut |_, _, _| {}).unwrap();
        let completed = dying.save_snapshot(VERSION, &new).is_ok();
        let restored = restore(&mut segmented_store(&dir, 4));
        if completed {
            assert_same(
                &expected_new,
                &restored,
                &format!("budget {budget} (completed)"),
            );
            break;
        }
        cuts += 1;
        assert!(
            same(&expected_old, &restored) || same(&expected_new, &restored),
            "budget {budget}: a mix of old and new"
        );
    }
    assert!(
        cuts >= 4,
        "the save must touch several files (cut at {cuts} points)"
    );
}

#[test]
fn segments_cut_at_their_byte_size_restore_in_order() {
    let root = TempDir::new("bytes");
    let dir = root.path().join("bytes");
    fs::create_dir_all(&dir).unwrap();
    let make = |dir: &Path| {
        SegmentedStore::with_limits("smart_index.v.bin", files_in(dir), lister(dir), 1000, 300)
    };
    let rows: Vec<StoredRow> = (0..20)
        .map(|i| {
            let v: Vec<f32> = (0..32).map(|v| (i + v) as f32 / 90.0).collect();
            row(
                &format!("t{i}"),
                &v,
                Some(&format!("#d1:{}t{i}", "x".repeat(40))),
            )
        })
        .collect();
    let s = snap(rows, &[]);
    make(&dir).save_snapshot(VERSION, &s).unwrap();
    let count = list_bins(&dir)
        .iter()
        .filter(|n| n.starts_with("smart_index.v.s"))
        .count();
    assert!(count >= 5, "cut by bytes, not rows ({count})");
    assert_same(
        &expected(root.path(), &s, "o"),
        &restore(&mut make(&dir)),
        "byte cut",
    );
}

fn cut_everywhere(
    root: &Path,
    name: &str,
    old: &Option<Restored>,
    new: &Option<Restored>,
    prepare: &dyn Fn(&Path),
    action: &dyn Fn(&mut SegmentedStore) -> bool,
) {
    let mut cuts = 0;
    for budget in 0..=60 {
        let dir = root.join(format!("{name}{budget}"));
        fs::create_dir_all(&dir).unwrap();
        prepare(&dir);
        let left = Arc::new(Mutex::new(budget));
        let mut dying = dying_store(&dir, &left);
        dying.load_rows(VERSION, &mut |_, _, _| {}).unwrap();
        let ok = action(&mut dying);
        let completed = ok && *left.lock().unwrap() >= 0;
        let restored = restore(&mut segmented_store(&dir, 4));
        if completed {
            assert!(same(new, &restored), "{name} budget {budget} (completed)");
            break;
        }
        cuts += 1;
        assert!(
            same(old, &restored) || same(new, &restored),
            "{name} budget {budget}: a mix of old and new"
        );
    }
    assert!(
        cuts >= 2,
        "{name} must touch several files (cut at {cuts} points)"
    );
}

#[test]
fn a_migration_a_fresh_order_and_a_clear_cut_anywhere_restore_old_or_new() {
    let root = TempDir::new("cutall");
    let before = rows_of(0..=13, 0);
    let old = with_ids(&before, &[("f1", "a")], |_| "");
    let expected_old = expected(root.path(), &old, "old");
    cut_everywhere(
        root.path(),
        "migration",
        &expected_old,
        &expected_old,
        &|dir| {
            FileStore::new(dir, "smart_index.v.bin", true)
                .save_snapshot(VERSION, &old)
                .unwrap()
        },
        &|s| s.save_snapshot(VERSION, &old).is_ok(),
    );
    let mut reordered = vec![("seed".to_string(), vec![0.5f32; 8])];
    reordered.extend(before.iter().cloned());
    let fresh = with_ids(&reordered, &[("f1", "a")], |_| "");
    let expected_fresh = expected(root.path(), &fresh, "fresh");
    cut_everywhere(
        root.path(),
        "fresh",
        &expected_old,
        &expected_fresh,
        &|dir| {
            segmented_store(dir, 4)
                .save_snapshot(VERSION, &old)
                .unwrap()
        },
        &|s| s.save_snapshot(VERSION, &fresh).is_ok(),
    );
    cut_everywhere(
        root.path(),
        "clear",
        &expected_old,
        &None,
        &|dir| {
            segmented_store(dir, 4)
                .save_snapshot(VERSION, &old)
                .unwrap()
        },
        &|s| s.clear().is_ok(),
    );
}

/// A file store that refuses segment writes once `allowed` runs out (a full disk).
struct Full {
    inner: FileStore,
    name: String,
    allowed: Arc<Mutex<i32>>,
}

impl IndexStore for Full {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        self.inner.load_rows(version, row)
    }
    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        if self.name.trim_start_matches("smart_index.v").contains(".s") {
            let mut a = self.allowed.lock().unwrap();
            *a -= 1;
            if *a < 0 {
                return Err(SaveError::Io(std::io::Error::other(
                    "No space left on device",
                )));
            }
        }
        self.inner.save_snapshot(version, snapshot)
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.inner.clear()
    }
}

#[test]
fn failed_saves_leave_no_unnamed_segment_files() {
    let dir = TempDir::new("full");
    let allowed = Arc::new(Mutex::new(i32::MAX));
    let make = |dir: &Path, allowed: &Arc<Mutex<i32>>| {
        let d = dir.to_path_buf();
        let allowed = allowed.clone();
        SegmentedStore::with_limits(
            "smart_index.v.bin",
            Box::new(move |name| {
                Box::new(Full {
                    inner: FileStore::new(&d, name, true),
                    name: name.to_string(),
                    allowed: allowed.clone(),
                })
            }),
            lister(dir),
            5,
            SEGMENT_BYTES,
        )
    };
    let rows: Vec<StoredRow> = (0..20)
        .map(|i| {
            row(
                &format!("t{i}"),
                &[1.0, i as f32, 0.0, 0.0],
                Some(&format!("id-t{i}")),
            )
        })
        .collect();
    let s = snap(rows, &[]);
    let segment_files = |dir: &Path| -> usize {
        list_bins(dir)
            .iter()
            .filter(|n| n.starts_with("smart_index.v.s"))
            .count()
    };
    for attempt in 0..3 {
        *allowed.lock().unwrap() = 2;
        assert!(matches!(
            make(dir.path(), &allowed).save_snapshot(VERSION, &s),
            Err(SaveError::Io(_))
        ));
        assert!(make(dir.path(), &allowed)
            .load_rows(VERSION, &mut |_, _, _| {})
            .unwrap()
            .is_none());
        assert_eq!(
            0,
            segment_files(dir.path()),
            "attempt {attempt} left unnamed segments"
        );
    }
}

// The text tables past one file (desktop): `SegmentedStore::floats`.

fn float_files(dir: &Path) -> segmented::SegmentFactory {
    let dir = dir.to_path_buf();
    Box::new(move |name| Box::new(FileStore::new(&dir, name, false)))
}

/// `n` rows `dim` wide, each distinct in every component's bits.
fn wide_rows(n: usize, dim: usize, salt: u32) -> Vec<StoredRow> {
    (0..n)
        .map(|i| StoredRow {
            id: format!("track-{i:06}"),
            vector: (0..dim)
                .map(|c| {
                    let x = (i as u32).wrapping_mul(2_654_435_761) ^ (c as u32 * 40_503) ^ salt;
                    (x % 20_001) as f32 / 10_000.0 - 1.0 + c as f32 * 1e-7
                })
                .collect(),
            identity: Some(crate::identity::token_of(&format!("file-{i}"))),
        })
        .collect()
}

/// A row as its id, float bits and identity.
type Bits = (String, Vec<u32>, Option<String>);

/// Every row read back with its float bits, in order.
fn read_back(store: &mut dyn IndexStore, version: &str) -> Option<Vec<Bits>> {
    let mut out = Vec::new();
    store
        .load_rows(version, &mut |id, v, identity| {
            out.push((id, v.iter().map(|c| c.to_bits()).collect(), identity))
        })
        .unwrap()?;
    Some(out)
}

fn bits_of(rows: &[StoredRow]) -> Vec<Bits> {
    rows.iter()
        .map(|r| {
            (
                r.id.clone(),
                r.vector.iter().map(|c| c.to_bits()).collect(),
                r.identity.clone(),
            )
        })
        .collect()
}

fn narrow_store(dir: &Path) -> SegmentedStore {
    // A 1 MiB single file, so 300,000 narrow rows go to segments as 300,000 wide ones would.
    SegmentedStore::floats_with_limits(
        "smart_text_index.bin",
        float_files(dir),
        lister(dir),
        SEGMENT_ROWS,
        SEGMENT_BYTES,
        1024 * 1024,
    )
}

#[test]
fn a_float_store_holds_300000_rows_in_segments_and_reads_them_back_whole() {
    let dir = TempDir::new("floats300k");
    let rows = wide_rows(300_000, 6, 0);
    narrow_store(dir.path())
        .save_snapshot("text-v", &snap(rows.clone(), &[]))
        .unwrap();
    let names = list_bins(dir.path());
    assert!(names.contains(&"smart_text_index.manifest.bin".to_string()));
    assert!(!names.contains(&"smart_text_index.bin".to_string()));
    let segments = names
        .iter()
        .filter(|n| n.starts_with("smart_text_index.s"))
        .count();
    assert_eq!(segments, 300_000_usize.div_ceil(SEGMENT_ROWS));
    assert_eq!(
        read_back(&mut narrow_store(dir.path()), "text-v"),
        Some(bits_of(&rows)),
        "every float comes back with its bits"
    );

    // One changed row and one new row: the store keeps its other segments and reads the change.
    let mut changed = rows;
    changed[123_456].vector[2] = 0.123_456_7;
    changed.push(wide_rows(300_001, 6, 7).pop().unwrap());
    let mut store = narrow_store(dir.path());
    assert!(read_back(&mut store, "text-v").is_some());
    let before = list_bins(dir.path());
    store
        .save_snapshot("text-v", &snap(changed.clone(), &[]))
        .unwrap();
    let after = list_bins(dir.path());
    let kept = before.iter().filter(|n| after.contains(n)).count();
    assert!(
        kept >= segments - 2,
        "only the changed segment and the tail are written again: kept {kept} of {segments}"
    );
    assert_eq!(
        read_back(&mut narrow_store(dir.path()), "text-v"),
        Some(bits_of(&changed))
    );
}

#[test]
fn the_text_table_stays_the_phones_file_until_it_passes_64_mib_then_goes_to_segments() {
    let dir = TempDir::new("text64");
    let row_bytes = |r: &StoredRow| 4 + r.id.len() + 4 * r.vector.len() + 4 + 36;
    // 40,000 rows of the real width fit in the phone's file.
    let small = wide_rows(40_000, crate::text::TEXT_DIM, 1);
    let mut stores = crate::library::Stores::in_dir(dir.path());
    stores
        .text
        .save_snapshot(TEXT_INDEX_VERSION, &snap(small.clone(), &[]))
        .unwrap();
    assert_eq!(list_bins(dir.path()), ["smart_text_index.bin"]);
    // The phone's own reader (its single file store) reads it.
    assert_eq!(
        read_back(
            &mut FileStore::new(dir.path(), "smart_text_index.bin", false),
            TEXT_INDEX_VERSION
        ),
        Some(bits_of(&small))
    );

    // 43,300 rows: just past the old limit.
    let large = wide_rows(43_300, crate::text::TEXT_DIM, 1);
    let size: usize = 32 + TEXT_INDEX_VERSION.len() + large.iter().map(row_bytes).sum::<usize>();
    assert!(
        size as i64 > MAX_SNAPSHOT_BYTES && (size as i64) < MAX_SNAPSHOT_BYTES + 8 * 1024 * 1024,
        "{size} bytes is just past one file"
    );
    let mut stores = crate::library::Stores::in_dir(dir.path());
    let _ = read_back(stores.text.as_mut(), TEXT_INDEX_VERSION);
    stores
        .text
        .save_snapshot(TEXT_INDEX_VERSION, &snap(large.clone(), &[]))
        .unwrap();
    let names = list_bins(dir.path());
    assert!(
        !names.contains(&"smart_text_index.bin".to_string()),
        "{names:?}"
    );
    assert!(names.contains(&"smart_text_index.manifest.bin".to_string()));
    let mut stores = crate::library::Stores::in_dir(dir.path());
    assert_eq!(
        read_back(stores.text.as_mut(), TEXT_INDEX_VERSION),
        Some(bits_of(&large))
    );
}

#[test]
fn a_float_store_whose_save_fails_midway_still_reads_the_old_table() {
    let dir = TempDir::new("floatsdying");
    let budget = Arc::new(Mutex::new(i32::MAX));
    let make = |dir: &Path, budget: &Arc<Mutex<i32>>| {
        let dir2 = dir.to_path_buf();
        let budget = budget.clone();
        SegmentedStore::floats_with_limits(
            "smart_text_index.bin",
            Box::new(move |name| {
                Box::new(Dying {
                    inner: FileStore::new(&dir2, name, false),
                    budget: budget.clone(),
                })
            }),
            lister(dir),
            100,
            SEGMENT_BYTES,
            64 * 1024,
        )
    };
    // Fits: the single file.
    let small = wide_rows(500, 8, 2);
    make(dir.path(), &budget)
        .save_snapshot("t", &snap(small.clone(), &[]))
        .unwrap();
    // The move to segments dies after two segments: the single file is what reads.
    let large = wide_rows(5_000, 8, 3);
    *budget.lock().unwrap() = 2;
    let mut store = make(dir.path(), &budget);
    let _ = read_back(&mut store, "t");
    assert!(store.save_snapshot("t", &snap(large.clone(), &[])).is_err());
    *budget.lock().unwrap() = i32::MAX;
    assert_eq!(
        read_back(&mut make(dir.path(), &budget), "t"),
        Some(bits_of(&small))
    );

    // Now committed in segments; a later save dies midway: the committed table is what reads.
    let mut store = make(dir.path(), &budget);
    let _ = read_back(&mut store, "t");
    store.save_snapshot("t", &snap(large.clone(), &[])).unwrap();
    let larger = wide_rows(9_000, 8, 4);
    *budget.lock().unwrap() = 3;
    let mut store = make(dir.path(), &budget);
    let _ = read_back(&mut store, "t");
    assert!(store
        .save_snapshot("t", &snap(larger.clone(), &[]))
        .is_err());
    *budget.lock().unwrap() = i32::MAX;
    assert_eq!(
        read_back(&mut make(dir.path(), &budget), "t"),
        Some(bits_of(&large))
    );

    // What a crash leaves (a half-written temp file, a segment no manifest names) changes nothing.
    fs::write(
        dir.path().join("smart_text_index.s099999.bin"),
        b"LJIX half",
    )
    .unwrap();
    fs::write(dir.path().join("smart_text_index.s000001.bin.tmp"), b"LJ").unwrap();
    fs::write(dir.path().join("smart_text_index.manifest.bin.tmp"), b"L").unwrap();
    assert_eq!(
        read_back(&mut make(dir.path(), &budget), "t"),
        Some(bits_of(&large))
    );
    let mut store = make(dir.path(), &budget);
    let _ = read_back(&mut store, "t");
    store
        .save_snapshot("t", &snap(larger.clone(), &[]))
        .unwrap();
    assert_eq!(
        read_back(&mut make(dir.path(), &budget), "t"),
        Some(bits_of(&larger))
    );
    assert!(!dir.path().join("smart_text_index.s099999.bin").exists());

    // Shrunk below the single file again, it stays in segments (no two files compete).
    let mut store = make(dir.path(), &budget);
    let _ = read_back(&mut store, "t");
    store.save_snapshot("t", &snap(small.clone(), &[])).unwrap();
    assert!(!dir.path().join("smart_text_index.bin").exists());
    assert!(dir.path().join("smart_text_index.manifest.bin").exists());
    assert_eq!(
        read_back(&mut make(dir.path(), &budget), "t"),
        Some(bits_of(&small))
    );
}

/// Rows whose first id grows once the save has read every row `reads_before` times.
struct Shifting {
    rows: Vec<StoredRow>,
    reads: std::cell::Cell<usize>,
    reads_before: usize,
    longer: String,
}

impl RowSource for Shifting {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize) -> RowRef<'_> {
        self.reads.set(self.reads.get() + 1);
        let mut r = self.rows.row(index);
        if index == 0 && self.reads.get() > self.reads_before * self.rows.len() {
            r.id = &self.longer;
        }
        r
    }
}

#[test]
fn a_file_save_that_writes_other_bytes_than_it_sized_keeps_the_old_file() {
    let dir = TempDir::new("shifting");
    let old = wide_rows(50, 8, 5);
    let mut store = FileStore::new(dir.path(), "smart_text_index.bin", false);
    store.save_snapshot("t", &snap(old.clone(), &[])).unwrap();
    let before = fs::read(dir.path().join("smart_text_index.bin")).unwrap();
    // Uniqueness, the dimension check and the sizing each read every row once; the write sees
    // the first id grown.
    let shifting = Shifting {
        rows: wide_rows(60, 8, 6),
        reads: std::cell::Cell::new(0),
        reads_before: 3,
        longer: "a-longer-id-than-before".into(),
    };
    assert!(matches!(
        store.save_rows("t", &shifting, &[]),
        Err(SaveError::Io(_))
    ));
    assert_eq!(
        fs::read(dir.path().join("smart_text_index.bin")).unwrap(),
        before
    );
    assert!(!dir.path().join("smart_text_index.bin.tmp").exists());
    assert_eq!(
        read_back(
            &mut FileStore::new(dir.path(), "smart_text_index.bin", false),
            "t"
        ),
        Some(bits_of(&old))
    );
}

/// Every call a load makes, duplicates included, and how it ended.
fn every_delivery(store: &mut dyn IndexStore) -> (Vec<Bits>, String) {
    let mut out = Vec::new();
    let result = store.load_rows(VERSION, &mut |id, v, identity| {
        out.push((id, v.iter().map(|c| c.to_bits()).collect(), identity))
    });
    (out, format!("{result:?}"))
}

/// Every file of `dir` with its bytes, by name.
fn files_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

/// Helper threads of their own count, apart from the process's.
fn helpers(threads: usize, on_start: Option<fn()>) -> Helpers {
    Helpers {
        reads: ParallelReads { threads, on_start },
        running: Box::leak(Box::new(AtomicUsize::new(0))),
    }
}

#[test]
fn segments_read_on_several_threads_deliver_and_save_as_read_one_by_one() {
    let root = TempDir::new("parallel-reads");
    let rows: Vec<StoredRow> = (0..23)
        .map(|i| {
            let v: Vec<f32> = (0..8).map(|v| (i * 3 + v) as f32 / 41.0).collect();
            row(&format!("t{i}"), &v, Some(&format!("#d1:t{i}")))
        })
        .collect();
    let added = row("t99", &[0.5; 8], Some("#d1:t99"));
    for damage in ["none", "truncated", "zeroed", "unreadable", "manifest only"] {
        let mut outcomes = Vec::new();
        for threads in [1, 2, 3, 4, 8] {
            // The same folder for every count, so error messages naming it compare equal.
            let dir = root.path().join(damage);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            segmented_store(&dir, 4)
                .save_snapshot(VERSION, &snap(rows.clone(), &[("gone", "#d1:gone")]))
                .unwrap();
            let segment = dir.join("smart_index.v.s000002.bin");
            match damage {
                "truncated" => {
                    let mut b = fs::read(&segment).unwrap();
                    b.truncate(b.len() / 2);
                    fs::write(&segment, b).unwrap();
                }
                "zeroed" => {
                    let mut b = fs::read(&segment).unwrap();
                    b[29..35].fill(0);
                    fs::write(&segment, b).unwrap();
                }
                "unreadable" => {
                    fs::remove_file(&segment).unwrap();
                    fs::create_dir(&segment).unwrap();
                }
                "manifest only" => {
                    for n in 0..6 {
                        let _ = fs::remove_file(dir.join(format!("smart_index.v.s{n:06}.bin")));
                    }
                }
                _ => {}
            }
            let reads = helpers(threads, None);
            let mut store = segmented_store(&dir, 4).reading(reads);
            let delivered = every_delivery(&mut store);
            // What the load left behind decides the next save: add a row and save.
            let mut next = rows.clone();
            next.push(added.clone());
            let saved = store
                .save_snapshot(VERSION, &snap(next, &[]))
                .map_err(|e| format!("{e:?}"));
            let reread = every_delivery(&mut segmented_store(&dir, 4).reading(reads));
            outcomes.push((threads, delivered, saved, reread, files_of(&dir)));
        }
        let (_, delivered, saved, reread, files) = &outcomes[0];
        assert!(!delivered.0.is_empty() || damage != "none", "{damage}");
        for (threads, d, s, r, f) in &outcomes[1..] {
            assert_eq!(d, delivered, "{damage}, {threads} threads: the load");
            assert_eq!(s, saved, "{damage}, {threads} threads: the save after it");
            assert_eq!(
                r, reread,
                "{damage}, {threads} threads: the load after the save"
            );
            assert_eq!(f, files, "{damage}, {threads} threads: the files' bytes");
        }
    }
}

#[test]
fn every_finite_half_widens_and_narrows_back_to_itself() {
    let mut finite = 0;
    for h in 0..=u16::MAX {
        if segmented::widens_back(h) {
            finite += 1;
            assert_eq!(half::to_half(half::to_float(h)), h, "{h:#06x}");
        }
    }
    // Everything but the 2 × 1,024 infinities and NaNs.
    assert_eq!(finite, 65_536 - 2_048);
}

/// Rows held as halves, lent as halves only when `lend`.
struct HalfRows {
    rows: Vec<(String, Vec<u16>, Option<String>)>,
    lend: bool,
}

impl RowSource for HalfRows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize) -> RowRef<'_> {
        let (id, halves, identity) = &self.rows[index];
        RowRef {
            id,
            vector: std::borrow::Cow::Owned(halves.iter().map(|&h| half::to_float(h)).collect()),
            identity: identity.as_deref().map(std::borrow::Cow::Borrowed),
        }
    }

    fn halves(&self, index: usize) -> Option<&[u16]> {
        self.lend.then(|| self.rows[index].1.as_slice())
    }
}

#[test]
fn a_save_from_lent_halves_writes_the_bytes_of_a_save_from_their_floats() {
    let root = TempDir::new("lent-halves");
    let row = |i: u16, odd: &[u16]| {
        let mut h: Vec<u16> = (0..8).map(|c| 0x3000 + i * 37 + c * 11).collect();
        h[..odd.len()].copy_from_slice(odd);
        (
            format!("t{i}"),
            h,
            i.is_multiple_of(2).then(|| format!("#d1:t{i}")),
        )
    };
    // Zeros, subnormals and the largest halves.
    let specials: [&[u16]; 2] = [&[0x0000, 0x8000, 0x0001, 0x83ff], &[0x7bff, 0xfbff, 0x0400]];
    let mut first: Vec<_> = (0..11).map(|i| row(i, &[])).collect();
    for (k, odd) in specials.iter().enumerate() {
        first[k * 2 + 1] = row(k as u16 * 2 + 1, odd);
    }
    let mut appended = first.clone();
    appended.push(row(40, &[]));
    let mut changed = appended.clone();
    changed[5].1[3] ^= 1;
    changed.remove(8);
    // An infinity and a NaN (read from their floats): refused alike.
    let mut infinite = changed.clone();
    infinite[2].1[0] = 0x7c00;
    let mut nan = changed.clone();
    nan[6].1[1] = 0xfd01;
    let saves = [first, appended, infinite, changed, nan];
    let mut outcomes = Vec::new();
    for lend in [false, true] {
        let dir = root.path().join(if lend { "lent" } else { "floats" });
        fs::create_dir_all(&dir).unwrap();
        let mut store = segmented_store(&dir, 4);
        let mut files = Vec::new();
        for rows in &saves {
            let source = HalfRows {
                rows: rows.clone(),
                lend,
            };
            let saved = store
                .save_rows(VERSION, &source, &[("gone".into(), "#d1:gone".into())])
                .map_err(|e| format!("{e:?}"));
            files.push((saved, files_of(&dir)));
        }
        let reread = every_delivery(&mut segmented_store(&dir, 4));
        outcomes.push((files, reread));
    }
    let oks: Vec<bool> = outcomes[0].0.iter().map(|(s, _)| s.is_ok()).collect();
    assert_eq!(oks, [true, true, false, true, false]);
    assert_eq!(outcomes[0], outcomes[1]);
}

static STARTED: AtomicUsize = AtomicUsize::new(0);

#[test]
fn loads_together_run_no_more_helpers_than_the_count_allows() {
    let root = TempDir::new("helper-count");
    let rows: Vec<StoredRow> = (0..40)
        .map(|i| row(&format!("t{i}"), &[i as f32 / 64.0; 8], None))
        .collect();
    segmented_store(root.path(), 2)
        .save_snapshot(VERSION, &snap(rows.clone(), &[]))
        .unwrap();
    let count = helpers(
        4,
        Some(|| {
            STARTED.fetch_add(1, Ordering::Relaxed);
        }),
    );
    // Asked for more at once than may run: the places are what bounds them.
    std::thread::scope(|scope| {
        // Each helper waits until its sender is dropped.
        let waiting: Vec<_> = (0..3)
            .map(|_| {
                let (hold, released) = std::sync::mpsc::channel::<()>();
                let wait = move || released.recv().is_err();
                (hold, count.spawn(scope, wait).expect("a place is free"))
            })
            .collect();
        assert_eq!(count.running.load(Ordering::Relaxed), 3);
        assert!(count.spawn(scope, || ()).is_none(), "a fourth beside three");
        // A load finding no place free reads on its own thread, all the same.
        let mut store = segmented_store(root.path(), 2).reading(count);
        assert_eq!(every_delivery(&mut store).0, bits_of(&rows));
        for (hold, helper) in waiting {
            drop(hold);
            assert!(helper.join().unwrap());
        }
        assert_eq!(STARTED.load(Ordering::Relaxed), 3);
    });
    assert_eq!(count.running.load(Ordering::Relaxed), 0, "every place back");
    let mut store = segmented_store(root.path(), 2).reading(count);
    assert_eq!(every_delivery(&mut store).0, bits_of(&rows));
    assert!(STARTED.load(Ordering::Relaxed) > 3, "helpers read again");
    assert_eq!(count.running.load(Ordering::Relaxed), 0);
    // One thread: no helper at all.
    let alone = helpers(1, None);
    std::thread::scope(|scope| assert!(alone.spawn(scope, || ()).is_none()));
}

/// A file store whose file is replaced (or removed) as soon as its first read ended, as by a
/// save of the analysis in another process.
struct Overtaken {
    store: FileStore,
    path: std::path::PathBuf,
    with: Option<Vec<u8>>,
    reads: usize,
    /// Whether the file is kept open between the two reads.
    holds: bool,
}

impl IndexStore for Overtaken {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        let loaded = self.store.load_rows(version, row);
        self.reads += 1;
        if self.reads == 1 && self.path.exists() {
            match &self.with {
                Some(bytes) => lj_core::atomic_file::write(&self.path, bytes).unwrap(),
                None => fs::remove_file(&self.path).unwrap(),
            }
        }
        loaded
    }

    fn hold_open(&mut self, hold: bool) {
        if self.holds {
            self.store.hold_open(hold);
        }
    }

    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        self.store.save_snapshot(version, snapshot)
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.store.clear()
    }
}

#[test]
fn a_save_landing_between_a_segments_two_reads_does_not_lose_the_table() {
    let rows: Vec<StoredRow> = (0..10)
        .map(|i| row(&format!("t{i}"), &[i as f32 / 8.0; 4], Some("#d1:x")))
        .collect();
    let overtaken = "smart_index.v.s000001.bin";
    for replaced in [false, true] {
        for threads in [1, 4] {
            for holds in [true, false] {
                let root = TempDir::new("overtaken");
                let dir = root.path().to_path_buf();
                segmented_store(&dir, 4)
                    .save_snapshot(VERSION, &snap(rows.clone(), &[]))
                    .unwrap();
                let with =
                    replaced.then(|| fs::read(dir.join("smart_index.v.s000002.bin")).unwrap());
                let in_dir = dir.clone();
                let mut store = SegmentedStore::with_limits(
                    "smart_index.v.bin",
                    Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                        let store = FileStore::new(&in_dir, name, true);
                        if name != overtaken {
                            return Box::new(store);
                        }
                        Box::new(Overtaken {
                            store,
                            path: in_dir.join(name),
                            with: with.clone(),
                            reads: 0,
                            holds,
                        })
                    }),
                    lister(&dir),
                    4,
                    SEGMENT_BYTES,
                )
                .reading(helpers(threads, None));
                let mut delivered = Vec::new();
                let loaded = store.load_rows(VERSION, &mut |id, v, identity| {
                    delivered.push((id, v.iter().map(|c| c.to_bits()).collect(), identity));
                });
                if holds {
                    assert_eq!(loaded.unwrap(), Some(Vec::new()));
                    assert_eq!(delivered, bits_of(&rows), "the table as it was opened");
                } else {
                    // What the check between the two reads is for: never the other content.
                    assert!(loaded.is_err(), "replaced {replaced}, {threads} threads");
                }
            }
        }
    }
}

#[test]
fn a_float_segment_rewritten_as_halves_by_its_check_is_delivered_from_the_halves() {
    let root = TempDir::new("held-migration");
    let dir = root.path();
    let rows: Vec<StoredRow> = (0..6)
        .map(|i| row(&format!("t{i}"), &[0.1 + i as f32 / 7.0; 4], None))
        .collect();
    segmented_store(dir, 4)
        .save_snapshot(VERSION, &snap(rows.clone(), &[]))
        .unwrap();
    // The first segment as a float file (its digest is of the halves it stands for).
    let segment = "smart_index.v.s000000.bin";
    FileStore::new(dir, segment, false)
        .save_snapshot(VERSION, &snap(rows[..4].to_vec(), &[]))
        .unwrap();
    let halves: Vec<StoredRow> = rows
        .iter()
        .map(|r| row(&r.id, &rounded(&r.vector), None))
        .collect();
    let (delivered, _) = every_delivery(&mut segmented_store(dir, 4));
    assert_eq!(delivered, bits_of(&halves));
    assert_eq!(version_of(&dir.join(segment)), 4);
}

#[test]
fn a_file_longer_than_the_read_buffer_reads_as_written_and_only_whole() {
    let root = TempDir::new("read-buffer");
    let dir = root.path();
    // Rows across the buffer's edges, an identity longer than the buffer, failures at the end.
    let mut rows = wide_rows(500, 384, 5);
    rows[250].identity = Some("ü".repeat(200_000));
    let snapshot = snap(rows.clone(), &[("gone", "#d1:gone")]);
    for half in [false, true] {
        let mut store = FileStore::new(dir, "x.bin", half);
        store.save_snapshot("v", &snapshot).unwrap();
        let expected: Vec<StoredRow> = rows
            .iter()
            .map(|r| StoredRow {
                vector: if half {
                    rounded(&r.vector)
                } else {
                    r.vector.clone()
                },
                ..r.clone()
            })
            .collect();
        assert_eq!(read_back(&mut store, "v"), Some(bits_of(&expected)));
        assert_eq!(store.stored_rows("v", 384), 500);
        assert_eq!(store.stored_rows("v", 960), 0, "another width");
        assert_eq!(store.stored_rows("w", 384), 0, "another version");
        let bytes = fs::read(dir.join("x.bin")).unwrap();
        for cut in [1, 9, 300_000, bytes.len() - 21, bytes.len() - 1] {
            fs::write(dir.join("x.bin"), &bytes[..bytes.len() - cut]).unwrap();
            assert_eq!(read_back(&mut store, "v"), None, "{cut} bytes short");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        fs::write(dir.join("x.bin"), &longer).unwrap();
        assert_eq!(read_back(&mut store, "v"), None, "one byte more");
    }
    // A head promising more rows than the file has room for promises nothing.
    let mut head = Vec::new();
    header(&mut head, 384, 1_000_000, 3);
    fs::write(dir.join("y.bin"), &head).unwrap();
    assert_eq!(
        FileStore::new(dir, "y.bin", false).stored_rows("model", 384),
        0
    );
}

#[test]
fn the_segments_heads_say_how_many_rows_a_load_delivers() {
    let root = TempDir::new("stored-rows");
    let dir = root.path();
    let rows: Vec<StoredRow> = (0..10)
        .map(|i| row(&format!("t{i}"), &[i as f32; 4], None))
        .collect();
    let mut store = segmented_store(dir, 4);
    assert_eq!(store.stored_rows(VERSION, 4), 0, "nothing stored");
    store.save_snapshot(VERSION, &snap(rows, &[])).unwrap();
    assert_eq!(segmented_store(dir, 4).stored_rows(VERSION, 4), 10);
    fs::remove_file(dir.join("smart_index.v.s000001.bin")).unwrap();
    assert_eq!(segmented_store(dir, 4).stored_rows(VERSION, 4), 6);
}

/// A file store that notes, by file name, whether it was last told to keep its file open.
struct Noted {
    store: FileStore,
    name: String,
    held: Arc<Mutex<HashMap<String, bool>>>,
}

impl IndexStore for Noted {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        self.store.load_rows(version, row)
    }

    fn hold_open(&mut self, hold: bool) {
        self.held.lock().unwrap().insert(self.name.clone(), hold);
        self.store.hold_open(hold);
    }

    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        self.store.save_snapshot(version, snapshot)
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.store.clear()
    }
}

#[test]
fn no_file_stays_open_after_a_load_whatever_it_found() {
    let single = "smart_index.v.bin";
    let segment = "smart_index.v.s000001.bin";
    let manifest = "smart_index.v.manifest.bin";
    for (what, segmented, damaged, version, usable) in [
        ("no files", false, None, VERSION, false),
        ("a single file", false, Some(("", 0)), VERSION, true),
        ("another version's", false, Some(("", 0)), "other", false),
        ("a damaged one", false, Some((single, 30)), VERSION, false),
        ("segments", true, None, VERSION, true),
        (
            "a damaged segment",
            true,
            Some((segment, 30)),
            VERSION,
            true,
        ),
        (
            "a damaged manifest",
            true,
            Some((manifest, 9)),
            VERSION,
            false,
        ),
    ] {
        let root = TempDir::new("held-after");
        let dir = root.path().to_path_buf();
        let rows = (0..10)
            .map(|i| row(&format!("t{i}"), &[i as f32; 4], None))
            .collect();
        let snapshot = snap(rows, &[("f", "x")]);
        if segmented {
            segmented_store(&dir, 4).save_snapshot(VERSION, &snapshot)
        } else if damaged.is_some() {
            FileStore::new(&dir, single, true).save_snapshot(VERSION, &snapshot)
        } else {
            Ok(())
        }
        .unwrap();
        if let Some((name, length)) = damaged.filter(|(name, _)| !name.is_empty()) {
            let bytes = fs::read(dir.join(name)).unwrap();
            fs::write(dir.join(name), &bytes[..length]).unwrap();
        }
        let held = Arc::new(Mutex::new(HashMap::new()));
        let (in_dir, notes) = (dir.clone(), Arc::clone(&held));
        let mut store = SegmentedStore::with_limits(
            single,
            Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                Box::new(Noted {
                    store: FileStore::new(&in_dir, name, true),
                    name: name.to_string(),
                    held: Arc::clone(&notes),
                })
            }),
            lister(&dir),
            4,
            SEGMENT_BYTES,
        );
        let loaded = store.load_snapshot(version).unwrap();
        assert_eq!(loaded.is_some(), usable, "{what}");
        let held = held.lock().unwrap();
        assert!(held.contains_key(single), "{what}: read");
        assert!(held.values().all(|&h| !h), "{what}: {held:?}");
    }
}
