// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Region discovery, naming and identity against the Kotlin app's output on the stand libraries.
//!
//! `LJ_REGIONS_GOLDEN` names a folder of `<library>.json` files the Kotlin side wrote
//! (`desktop/tools/phone-outputs/run.sh <dir> regions` makes them in `<dir>/regions`; one per
//! stand library: the fused space's ids, source, fingerprint and row hashes; the production
//! average-linkage worlds; k-means worlds at the recommended k; both named after the stand's
//! playlists plus synthetic ones and the catalog's albums; region identity's first discovery,
//! rediscovery and join; and the identity snapshot's bytes). The stand itself is read from
//! `LJ_SMART_GOLDEN` or `Documents/LJ/smart-golden-2026-12-15` in the home folder. The
//! test is ignored: run it with both there and `-- --ignored`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use lj_analysis::identity::{audio_vector_identity, IdentityDigests};
use lj_analysis::index::VectorTable;
use lj_analysis::store::{FileStore, IndexStore, StoredRow};
use lj_map::kt::library_vector_fusion::{self as fusion, LibraryVectorSpace};
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_smart::cluster::library_worlds::{self, GROUP_NAME_CONTAINMENT};
use lj_smart::cluster::region_identity::{
    self as identity, IdentityRegion, RegionIdentitySnapshot,
};
use lj_smart::cluster::regions::{
    identity_context, input_version, track_tag_hash, PlaylistIdentity,
};
use lj_smart::cluster::{LibraryWorld, WorldNamingGroups};
use lj_smart::golden::inputs::read_all;
use lj_smart::golden::json::{parse, Json};
use lj_smart::golden::Golden;
use lj_smart::TrackDescriptor;

const AUDIO_VERSION: &str = "mnv4-960-clean-a0-fma-v1-p50q4aq";
const TEXT_VERSION: &str = "student-s256x3m-emb4-int8-trusted-v1";
const AUDIO_DIM: usize = 960;
const TEXT_DIM: usize = 384;

fn field<'a>(v: &'a Json, key: &str) -> &'a Json {
    match v {
        Json::Object(fields) => &fields.iter().find(|(k, _)| k == key).unwrap().1,
        _ => panic!("{key}: not an object"),
    }
}

fn s(v: &Json) -> Option<&str> {
    match v {
        Json::String(s) => Some(s),
        Json::Null => None,
        other => panic!("not a string: {other:?}"),
    }
}

fn arr(v: &Json) -> &[Json] {
    match v {
        Json::Array(a) => a,
        other => panic!("not an array: {other:?}"),
    }
}

fn int(v: &Json) -> i64 {
    match v {
        Json::Number(n) => n.parse().unwrap(),
        other => panic!("not a number: {other:?}"),
    }
}

fn strings(v: &Json) -> Vec<String> {
    arr(v).iter().map(|x| s(x).unwrap().to_string()).collect()
}

fn longs(v: &Json) -> Vec<i64> {
    arr(v)
        .iter()
        .map(|x| s(x).unwrap().parse().unwrap())
        .collect()
}

fn load_rows(dir: &std::path::Path, file: &str, version: &str) -> Vec<StoredRow> {
    let mut store = FileStore::new(dir, file, false);
    store.load_snapshot(version).unwrap().unwrap().rows
}

fn table(rows: Vec<(String, Vec<f32>)>, dim: usize, half: bool) -> HashMap<String, Vec<f32>> {
    let mut t = VectorTable::new(dim, half);
    for (id, v) in &rows {
        let _ = t.upsert(id, v);
    }
    t.entries().map(|(id, v)| (id.to_string(), v)).collect()
}

/// The engine's two indexes after `synchronizeLibrary` (audio rows of a changed file dropped;
/// audio kept as halves, trusted text as floats).
fn indexes(
    dir: &std::path::Path,
    library: &[TrackDescriptor],
) -> (HashMap<String, Vec<f32>>, HashMap<String, Vec<f32>>) {
    let stored = load_rows(dir, "audio_index.ljix", AUDIO_VERSION);
    let mut identities = IdentityDigests::new();
    for row in &stored {
        if let Some(i) = &row.identity {
            identities.put_persisted(&row.id, i);
        }
    }
    let current: HashMap<&str, String> = library
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                audio_vector_identity(
                    t.audio_uri.as_deref(),
                    t.duration_ms,
                    t.source_revision.as_deref(),
                ),
            )
        })
        .collect();
    let kept = stored
        .into_iter()
        .filter(|r| {
            current
                .get(r.id.as_str())
                .is_none_or(|i| identities.matches(&r.id, i))
        })
        .map(|r| (r.id, r.vector))
        .collect();
    let text = load_rows(dir, "text_index.ljix", TEXT_VERSION)
        .into_iter()
        .map(|r| (r.id, r.vector))
        .collect();
    (table(kept, AUDIO_DIM, true), table(text, TEXT_DIM, false))
}

/// Counts of equal and differing items, with the first difference of each kind.
#[derive(Default)]
struct Tally {
    rows: Vec<(String, usize, usize, Option<String>)>,
}

impl Tally {
    fn check<T: PartialEq + std::fmt::Debug>(&mut self, what: &str, ours: &[T], theirs: &[T]) {
        let n = ours.len().max(theirs.len());
        let same = (0..n)
            .filter(|&i| ours.get(i).is_some() && ours.get(i) == theirs.get(i))
            .count();
        let first = (0..n).find(|&i| ours.get(i) != theirs.get(i)).map(|i| {
            format!(
                "at {i}: ours {:?} / kotlin {:?}",
                ours.get(i),
                theirs.get(i)
            )
        });
        self.rows.push((what.to_string(), same, n, first));
    }
}

/// A world as compared: name, sources, families, ordered members, representative.
#[derive(Debug, PartialEq)]
struct WorldKey {
    name: String,
    name_source: String,
    content: String,
    semantic: Option<String>,
    families: Vec<String>,
    ids: Vec<String>,
    rep: String,
}

fn ours(w: &LibraryWorld) -> WorldKey {
    WorldKey {
        name: w.name.clone(),
        name_source: w.name_source.name().to_string(),
        content: w.content.name().to_string(),
        semantic: w.semantic_title.map(|t| t.name().to_string()),
        families: w.blend_families.clone(),
        ids: w.tracks.iter().map(|t| t.id.clone()).collect(),
        rep: w.representative().id.clone(),
    }
}

fn theirs(v: &Json) -> WorldKey {
    WorldKey {
        name: s(field(v, "name")).unwrap().to_string(),
        name_source: s(field(v, "nameSource")).unwrap().to_string(),
        content: s(field(v, "content")).unwrap().to_string(),
        semantic: s(field(v, "semanticTitle")).map(str::to_string),
        families: strings(field(v, "families")),
        ids: strings(field(v, "ids")),
        rep: s(field(v, "rep")).unwrap().to_string(),
    }
}

#[derive(Debug, PartialEq)]
struct RegionKey {
    id: i64,
    colour: i64,
    floor_bits: i64,
    centroid: i64,
    world: WorldKey,
}

fn our_region(r: &IdentityRegion) -> RegionKey {
    RegionKey {
        id: i64::from(r.id),
        colour: i64::from(r.colour),
        floor_bits: i64::from(r.floor.to_bits() as i32),
        centroid: identity::row_hash(&r.centroid),
        world: ours(&r.world),
    }
}

fn their_region(v: &Json) -> RegionKey {
    RegionKey {
        id: int(field(v, "id")),
        colour: int(field(v, "colour")),
        floor_bits: int(field(v, "floor")),
        centroid: s(field(v, "centroid")).unwrap().parse().unwrap(),
        world: theirs(field(v, "world")),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
#[ignore = "needs LJ_REGIONS_GOLDEN, outputs of the Kotlin app, and the stand"]
fn regions_equal_the_kotlin_apps_on_the_stand_libraries() {
    let out = std::env::var_os("LJ_REGIONS_GOLDEN").expect("LJ_REGIONS_GOLDEN is not set");
    let out = PathBuf::from(out);
    let golden = Golden::locate().expect("the stand folder (set LJ_SMART_GOLDEN)");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no golden files in {}", out.display());
    let mut failures = 0;
    for file in files {
        let kotlin = parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let lib = s(field(&kotlin, "lib")).unwrap().to_string();
        let library: Vec<TrackDescriptor> =
            read_all(&golden, &format!("inputs/{lib}/library.jsonl")).unwrap();
        let dir = golden.root().join("inputs").join(&lib);
        let (audio, text) = indexes(&dir, &library);
        let ids: Vec<String> = library.iter().map(|t| t.id.clone()).collect();
        let build = || -> LibraryVectorSpace {
            fusion::build(&ids, &audio, Some(&text), AUDIO_DIM, TEXT_DIM).expect("a space")
        };
        let mut t = Tally::default();

        // The fused space.
        let mut space = build();
        t.check(
            "space source/dim/fingerprint",
            &[(
                space.source().name().to_string(),
                space.dim() as i64,
                space.fingerprint(),
            )],
            &[(
                s(field(&kotlin, "source")).unwrap().to_string(),
                int(field(&kotlin, "dim")),
                s(field(&kotlin, "fingerprint")).unwrap().parse().unwrap(),
            )],
        );
        t.check(
            "space ids",
            space.track_ids(),
            &strings(field(&kotlin, "ids")),
        );

        // Discovery.
        let empty = HashMap::new();
        let prod =
            library_worlds::discover(&library, &mut space, &empty, &|| true, i64::MAX).unwrap();
        let k = int(field(&kotlin, "k")) as usize;
        assert_eq!(library_worlds::recommended_k(build().size()), k, "{lib}: k");
        let kmeans = library_worlds::discover_k(&library, &mut build(), k, 4, &empty);
        let world_list = |name: &str| -> Vec<WorldKey> {
            arr(field(&kotlin, name)).iter().map(theirs).collect()
        };
        t.check(
            "average-linkage worlds",
            &prod.iter().map(ours).collect::<Vec<_>>(),
            &world_list("prod"),
        );
        t.check(
            "k-means worlds",
            &kmeans.iter().map(ours).collect::<Vec<_>>(),
            &world_list("kmeans"),
        );

        // Naming.
        let playlists: Vec<PlaylistIdentity> = arr(field(&kotlin, "playlists"))
            .iter()
            .map(|p| PlaylistIdentity {
                id: s(field(p, "id")).unwrap().to_string(),
                name: s(field(p, "name")).unwrap().to_string(),
                track_ids: strings(field(p, "trackIds")),
            })
            .collect();
        let by_id: HashMap<&str, &TrackDescriptor> =
            library.iter().map(|t| (t.id.as_str(), t)).collect();
        let albums: Vec<(Option<String>, Vec<&TrackDescriptor>)> = arr(field(&kotlin, "albums"))
            .iter()
            .map(|a| {
                (
                    s(field(a, "title")).map(str::to_string),
                    strings(field(a, "ids"))
                        .iter()
                        .map(|id| by_id[id.as_str()])
                        .collect(),
                )
            })
            .collect();
        let id_set: HashSet<String> = ids.iter().cloned().collect();
        let groups: Vec<(String, Vec<String>)> = playlists
            .iter()
            .map(|p| (p.name.clone(), p.track_ids.clone()))
            .collect();
        let naming = WorldNamingGroups::of(&id_set, &groups, &albums);
        let named =
            library_worlds::named_after_naming_groups(prod, &naming, GROUP_NAME_CONTAINMENT);
        let named_k =
            library_worlds::named_after_naming_groups(kmeans, &naming, GROUP_NAME_CONTAINMENT);
        t.check(
            "named worlds",
            &named.iter().map(ours).collect::<Vec<_>>(),
            &world_list("named"),
        );
        t.check(
            "named k-means worlds",
            &named_k.iter().map(ours).collect::<Vec<_>>(),
            &world_list("namedK"),
        );

        // Identity.
        let audio_index: SharedIndex = Arc::new(audio.clone());
        let text_index: SharedIndex = Arc::new(text.clone());
        let rows = || -> LibraryVectorRows<'static> {
            rows_from_indexes(
                &ids,
                audio_index.clone(),
                Some(text_index.clone()),
                AUDIO_DIM,
                TEXT_DIM,
            )
            .expect("rows")
        };
        let hashes = identity::hashes(&mut rows(), &|| true).unwrap();
        t.check("row hashes", &hashes, &longs(field(&kotlin, "rowHashes")));
        let initial = identity::initial(&named_k, &mut rows(), &|| true).unwrap();
        let region_list = |name: &str| -> Vec<RegionKey> {
            arr(field(&kotlin, name)).iter().map(their_region).collect()
        };
        t.check(
            "initial regions",
            &initial.iter().map(our_region).collect::<Vec<_>>(),
            &region_list("initial"),
        );
        let row_ids: Vec<String> = rows().track_ids().to_vec();
        let settled: HashSet<String> = row_ids
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 10 != 3)
            .map(|(_, id)| id.clone())
            .collect();
        let rediscovered = identity::rediscover(
            &initial,
            &named,
            &settled,
            &mut rows(),
            identity::DELTA,
            identity::MIN_REGION_SIZE,
            &|| true,
            None,
            None,
        )
        .unwrap();
        t.check(
            "rediscovered regions",
            &rediscovered.iter().map(our_region).collect::<Vec<_>>(),
            &region_list("rediscovered"),
        );
        let changed: Vec<TrackDescriptor> = library
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 13 == 5)
            .map(|(_, t)| t.clone())
            .collect();
        let present: HashSet<String> = row_ids
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 17 != 2)
            .map(|(_, id)| id.clone())
            .collect();
        let joined =
            identity::join(&rediscovered, &changed, &present, &mut rows(), &|| true).unwrap();
        t.check(
            "joined regions",
            &joined.iter().map(our_region).collect::<Vec<_>>(),
            &region_list("joined"),
        );
        let context = identity_context(&playlists, false, true, true);
        t.check(
            "identity context",
            std::slice::from_ref(&context),
            &[s(field(&kotlin, "context")).unwrap().to_string()],
        );
        let tags: Vec<i64> = row_ids
            .iter()
            .map(|id| track_tag_hash(by_id[id.as_str()]))
            .collect();
        t.check("tag hashes", &tags, &longs(field(&kotlin, "tagHashes")));
        let n = row_ids.len();
        let next_id = identity::next_id(&rediscovered) + 2;
        let snapshot = RegionIdentitySnapshot {
            input_version: input_version(space.source(), space.dim()),
            ids: row_ids,
            hashes,
            pending: (0..n).map(|i| i % 7 == 0).collect(),
            regions: rediscovered,
            next_id,
            context,
            tag_hashes: tags,
            tag_pending: (0..n).map(|i| i % 11 == 0).collect(),
        };
        let bytes = identity::encode(&snapshot);
        let kotlin_hex = s(field(&kotlin, "snapshot")).unwrap();
        t.check("snapshot bytes", &[hex(&bytes)], &[kotlin_hex.to_string()]);
        let back = identity::decode(&bytes, &|id| by_id.get(id).map(|t| (*t).clone()))
            .expect("our bytes decode");
        assert_eq!(snapshot, back, "{lib}: snapshot round trip");

        println!("{lib} ({} tracks):", library.len());
        for (what, same, total, first) in &t.rows {
            println!("  {what}: {same}/{total}");
            if let Some(first) = first {
                failures += 1;
                println!("    first difference {first}");
            }
        }
    }
    assert_eq!(0, failures, "differences from the Kotlin app");
}
