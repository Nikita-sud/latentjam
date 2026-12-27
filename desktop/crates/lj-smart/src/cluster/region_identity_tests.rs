// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `RegionIdentityTest.kt` (`core/smart/src/commonTest/.../smart/cluster`), plus checks of
//! the file store and the JVM `HashMap` order helper.

use std::collections::{HashMap, HashSet};

use lj_map::kt::library_vector_fusion::LibraryVectorSource;

use super::*;

/// Three directions in 3-d; a track is its axis plus a small offset on another axis.
#[derive(Default)]
struct Fixture {
    rows: HashMap<String, [f32; 3]>,
    order: Vec<String>,
}

impl Fixture {
    fn track(&mut self, name: &str, axis: usize, tilt: f32) -> TrackDescriptor {
        self.tilted(name, axis, tilt, (axis + 1) % 3)
    }

    fn tilted(&mut self, name: &str, axis: usize, tilt: f32, tilt_axis: usize) -> TrackDescriptor {
        let mut v = [0.0f32; 3];
        v[axis] = 1.0;
        v[tilt_axis] += tilt;
        self.rows.insert(name.to_string(), v);
        self.order.push(name.to_string());
        TrackDescriptor::new(name)
    }

    fn many(&mut self, prefix: &str, n: usize, axis: usize, step: f32) -> Vec<TrackDescriptor> {
        (0..n)
            .map(|i| self.track(&format!("{prefix}{i}"), axis, step * i as f32))
            .collect()
    }

    /// Rows for every track made so far, in creation order.
    fn rows(&self) -> LibraryVectorRows<'static> {
        let ids = self.order.clone();
        let m: Vec<f32> = ids.iter().flat_map(|id| self.rows[id]).collect();
        LibraryVectorRows::new(
            ids,
            3,
            LibraryVectorSource::Audio,
            0,
            move |start, count, out: &mut [f32]| {
                out[..count * 3].copy_from_slice(&m[start * 3..(start + count) * 3]);
            },
            || true,
        )
    }
}

fn world(name: &str, tracks: Vec<TrackDescriptor>) -> LibraryWorld {
    LibraryWorld::new(name, tracks)
}

fn ids(r: &IdentityRegion) -> HashSet<String> {
    r.world.tracks.iter().map(|t| t.id.clone()).collect()
}

fn id_set(tracks: &[TrackDescriptor]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

fn active() -> bool {
    true
}

#[test]
fn initial_keeps_world_order_as_ids_and_colours() {
    let mut f = Fixture::default();
    let a = world("A", f.many("a", 5, 0, 0.05));
    let b = world("B", f.many("b", 5, 1, 0.05));
    let regions = initial(&[a, b], &mut f.rows(), &active).unwrap();
    assert_eq!(vec![0, 1], regions.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(
        vec![0, 1],
        regions.iter().map(|r| r.colour).collect::<Vec<_>>()
    );
    assert!(regions[0].floor > 0.9);
}

#[test]
fn join_adds_near_tracks_and_leaves_far_ones_out() {
    let mut f = Fixture::default();
    let a = world("A", f.many("a", 5, 0, 0.05));
    let b = world("B", f.many("b", 5, 1, 0.05));
    let regions = initial(&[a.clone(), b.clone()], &mut f.rows(), &active).unwrap();
    let near = f.track("near", 0, 0.02);
    let far = f.track("far", 2, 0.0);
    let mut present = id_set(&a.tracks);
    present.extend(id_set(&b.tracks));
    present.insert("near".into());
    present.insert("far".into());
    let joined = join(&regions, &[near, far], &present, &mut f.rows(), &active).unwrap();
    assert!(ids(&joined[0]).contains("near"));
    assert!(joined.iter().all(|r| !ids(r).contains("far")));
    // A removed track leaves; centroids stay as they were.
    present.remove("a0");
    let gone = join(&joined, &[], &present, &mut f.rows(), &active).unwrap();
    assert!(!ids(&gone[0]).contains("a0"));
    assert_eq!(regions[0].centroid, gone[0].centroid);
}

#[test]
fn rediscover_keeps_ids_colours_and_names_of_matched_worlds() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let b = f.many("b", 6, 1, 0.05);
    let old = initial(
        &[world("A", a.clone()), world("B", b.clone())],
        &mut f.rows(),
        &active,
    )
    .unwrap();
    // The rediscovery lists the worlds the other way round and renames them.
    let fresh = [world("B2", b.clone()), world("A2", a.clone())];
    let mut settled = id_set(&a);
    settled.extend(id_set(&b));
    let out = rediscover(
        &old,
        &fresh,
        &settled,
        &mut f.rows(),
        0.05,
        MIN_REGION_SIZE,
        &active,
        None,
        None,
    )
    .unwrap();
    assert_eq!(vec![0, 1], out.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(
        vec!["A", "B"],
        out.iter()
            .map(|r| r.world.name.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(id_set(&a), ids(&out[0]));
}

fn of_playlist(name: &str, tracks: &[TrackDescriptor]) -> LibraryWorld {
    world(name, tracks.to_vec()).with_source(LibraryWorldNameSource::Playlist)
}

/// `rediscover` with every track settled, and the playlists called `playlists`.
fn found_again(
    f: &Fixture,
    old: &[IdentityRegion],
    worlds: &[LibraryWorld],
    delta: f32,
    playlists: Option<&[&str]>,
) -> Vec<IdentityRegion> {
    let names: Option<HashSet<String>> =
        playlists.map(|names| names.iter().map(|n| n.to_string()).collect());
    let settled: HashSet<String> = f.order.iter().cloned().collect();
    rediscover(
        old,
        worlds,
        &settled,
        &mut f.rows(),
        delta,
        MIN_REGION_SIZE,
        &active,
        None,
        names.as_ref(),
    )
    .unwrap()
}

fn names(regions: &[IdentityRegion]) -> Vec<&str> {
    regions.iter().map(|r| r.world.name.as_str()).collect()
}

/// Two regions named after playlists, "Gym" and "Sleep".
fn gym_and_sleep(
    f: &mut Fixture,
) -> (
    Vec<TrackDescriptor>,
    Vec<TrackDescriptor>,
    Vec<IdentityRegion>,
) {
    let a = f.many("a", 6, 0, 0.05);
    let b = f.many("b", 6, 1, 0.05);
    let worlds = [of_playlist("Gym", &a), of_playlist("Sleep", &b)];
    let old = initial(&worlds, &mut f.rows(), &active).unwrap();
    (a, b, old)
}

#[test]
fn a_region_named_after_a_renamed_playlist_takes_the_new_name() {
    let mut f = Fixture::default();
    let (a, b, old) = gym_and_sleep(&mut f);
    // "Gym" was renamed; "Sleep" is still there, though its region would be named by its genre
    // today.
    let fresh = [of_playlist("Running", &a), world("Ambient", b)];
    let out = found_again(&f, &old, &fresh, 0.05, Some(&["Running", "Sleep"]));
    assert_eq!(vec!["Running", "Sleep"], names(&out));
    assert_eq!(vec![0, 1], out.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(vec![0, 1], out.iter().map(|r| r.colour).collect::<Vec<_>>());
}

#[test]
fn a_region_named_after_a_deleted_playlist_is_named_by_what_it_holds() {
    let mut f = Fixture::default();
    let (a, b, old) = gym_and_sleep(&mut f);
    let fresh = [world("Rock", a), world("Ambient", b)];
    let out = found_again(&f, &old, &fresh, 0.05, Some(&["Sleep"]));
    assert_eq!(vec!["Rock", "Sleep"], names(&out));
    assert_eq!(LibraryWorldNameSource::Genre, out[0].world.name_source);
}

#[test]
fn regions_keep_their_playlists_names_when_the_playlists_are_not_known() {
    let mut f = Fixture::default();
    let (a, b, old) = gym_and_sleep(&mut f);
    let fresh = [world("Rock", a), world("Ambient", b)];
    let out = found_again(&f, &old, &fresh, 0.05, None);
    assert_eq!(vec!["Gym", "Sleep"], names(&out));
    // Nor do playlists that are all still there change anything.
    assert_eq!(
        out,
        found_again(&f, &old, &fresh, 0.05, Some(&["Gym", "Sleep"]))
    );
}

#[test]
fn a_region_without_a_world_does_not_take_its_neighbours_name_and_is_named_by_its_own_later() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let b = f.many("b", 9, 1, 0.05);
    let two = [of_playlist("Gym", &a), world("Ambient", b.clone())];
    let two = initial(&two, &mut f.rows(), &active).unwrap();
    // Both regions fall into one world now, which only the larger is matched to.
    let mixed = [world("Mixed", [a.clone(), b.clone()].concat())];
    let one = found_again(&f, &two, &mixed, 2.0, Some(&[]));
    assert_eq!(vec![NAME_LOST, "Ambient"], names(&one));
    assert_eq!(LibraryWorldNameSource::Generic, one[0].world.name_source);
    // Still none of its own: it waits on.
    let waiting = found_again(&f, &one, &mixed, 2.0, None);
    assert_eq!(vec![NAME_LOST, "Ambient"], names(&waiting));
    // Once a world of its own is found again, it takes that one's name; whether playlists could be
    // read is no matter.
    let own = [world("Techno", a), world("Drone", b)];
    let again = found_again(&f, &waiting, &own, 2.0, None);
    assert_eq!(vec!["Techno", "Ambient"], names(&again));
}

#[test]
fn a_region_found_without_a_name_keeps_that() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let found = world("Discovery mix", a.clone()).with_source(LibraryWorldNameSource::Generic);
    let old = initial(&[found], &mut f.rows(), &active).unwrap();
    let out = found_again(&f, &old, &[world("Rock", a)], 0.05, Some(&[]));
    assert_eq!(vec!["Discovery mix"], names(&out));
}

#[test]
fn settled_track_moves_only_when_clearly_better() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.02);
    let b = f.many("b", 6, 1, 0.02);
    // Borderline: slightly closer to B than A; clear: on B's axis.
    let edge = f.tilted("edge", 0, 1.6, 1);
    let clear = f.track("clear", 1, 0.01);
    let mut old_a = a.clone();
    old_a.push(edge.clone());
    old_a.push(clear.clone());
    let old = initial(
        &[world("A", old_a), world("B", b.clone())],
        &mut f.rows(),
        &active,
    )
    .unwrap();
    let mut new_b = b.clone();
    new_b.push(edge.clone());
    new_b.push(clear.clone());
    let fresh = [world("A", a.clone()), world("B", new_b)];
    let mut settled = id_set(&a);
    settled.extend(id_set(&b));
    settled.insert("edge".into());
    settled.insert("clear".into());
    let sticky = rediscover(
        &old,
        &fresh,
        &settled,
        &mut f.rows(),
        0.2,
        MIN_REGION_SIZE,
        &active,
        None,
        None,
    )
    .unwrap();
    assert!(ids(&sticky[0]).contains("edge"));
    assert!(ids(&sticky[1]).contains("clear"));
    let loose = rediscover(
        &old,
        &fresh,
        &settled,
        &mut f.rows(),
        0.0,
        MIN_REGION_SIZE,
        &active,
        None,
        None,
    )
    .unwrap();
    assert!(ids(&loose[1]).contains("edge"));
}

#[test]
fn unmatched_world_becomes_new_region_only_when_large_enough() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let old = initial(&[world("A", a.clone())], &mut f.rows(), &active).unwrap();
    let big = f.many("c", 4, 2, 0.05);
    let small = f.many("d", 3, 1, 0.05);
    let settled = id_set(&a);
    let out = rediscover(
        &old,
        &[world("A", a), world("C", big), world("D", small)],
        &settled,
        &mut f.rows(),
        0.05,
        MIN_REGION_SIZE,
        &active,
        None,
        None,
    )
    .unwrap();
    assert_eq!(vec![0, 1], out.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!("C", out[1].world.name);
    assert_eq!(1, out[1].colour);
}

#[test]
fn settled_track_left_out_of_every_world_keeps_its_region() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let old = initial(&[world("A", a.clone())], &mut f.rows(), &active).unwrap();
    let out = rediscover(
        &old,
        &[world("A", a[1..].to_vec())],
        &id_set(&a),
        &mut f.rows(),
        0.05,
        MIN_REGION_SIZE,
        &active,
        None,
        None,
    )
    .unwrap();
    assert_eq!(id_set(&a), ids(&out[0]));
}

#[test]
fn cancelled_rediscovery_throws() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let old = initial(&[world("A", a.clone())], &mut f.rows(), &active).unwrap();
    let result = rediscover(
        &old,
        &[world("A", a.clone())],
        &id_set(&a),
        &mut f.rows(),
        0.05,
        MIN_REGION_SIZE,
        &|| false,
        None,
        None,
    );
    assert_eq!(Err(Cancelled), result);
}

#[test]
fn codec_round_trips_and_rejects_corruption() {
    let mut f = Fixture::default();
    let a = f.many("a", 6, 0, 0.05);
    let b = f.many("b", 5, 1, 0.05);
    let worlds = vec![
        LibraryWorld {
            name_source: LibraryWorldNameSource::LeadingStyle,
            content: LibraryWorldContent::Music,
            blend_families: vec!["ambient".into(), "drone".into()],
            ..LibraryWorld::new("Ambient", a)
        },
        LibraryWorld {
            name_source: LibraryWorldNameSource::Semantic,
            content: LibraryWorldContent::Spoken,
            semantic_title: Some(LibraryWorldSemanticTitle::SpokenAudio),
            ..LibraryWorld::new("Spoken", b)
        },
    ];
    let regions = initial(&worlds, &mut f.rows(), &active).unwrap();
    let ids = f.order.clone();
    let n = ids.len();
    let snapshot = RegionIdentitySnapshot::new(
        "v1".into(),
        ids.clone(),
        (0..n as i64).map(|i| i * 31).collect(),
        (0..n).map(|i| i % 3 == 0).collect(),
        regions.clone(),
    );
    let bytes = encode(&snapshot);
    let back = decode(&bytes, &|_| None).expect("decodes");
    assert_eq!("v1", back.input_version);
    assert_eq!(ids, back.ids);
    assert_eq!(snapshot.hashes, back.hashes);
    assert_eq!(snapshot.pending, back.pending);
    assert_eq!(
        regions.iter().map(|r| (r.id, r.colour)).collect::<Vec<_>>(),
        back.regions
            .iter()
            .map(|r| (r.id, r.colour))
            .collect::<Vec<_>>()
    );
    let bare: Vec<LibraryWorld> = worlds
        .iter()
        .map(|w| LibraryWorld {
            tracks: w
                .tracks
                .iter()
                .map(|t| TrackDescriptor::new(t.id.clone()))
                .collect(),
            ..w.clone()
        })
        .collect();
    assert_eq!(
        bare,
        back.regions
            .iter()
            .map(|r| r.world.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(regions[0].centroid, back.regions[0].centroid);
    assert_eq!(regions[1].floor, back.regions[1].floor);
    // Any flipped byte fails the checksum; a truncated file is rejected.
    let mut flipped = bytes.clone();
    flipped[bytes.len() / 2] = flipped[bytes.len() / 2].wrapping_add(1);
    assert_eq!(None, decode(&flipped, &|_| None));
    assert_eq!(None, decode(&bytes[..bytes.len() - 3], &|_| None));
}

#[test]
fn the_file_store_replaces_atomically_and_ignores_a_missing_file() {
    let dir = std::env::temp_dir().join(format!(
        "lj-region-identity-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let store = FileRegionIdentityStore::new(&dir);
    store.clear();
    assert_eq!(None, store.load());
    store.save(b"first").unwrap();
    store.save(b"second").unwrap();
    assert_eq!(Some(b"second".to_vec()), store.load());
    assert!(!dir.join(format!("{FILE_NAME}.tmp")).exists());
    // A corrupt file loads as bytes and decodes as nothing: it costs one rediscovery.
    assert_eq!(None, decode(&store.load().unwrap(), &|_| None));
    store.clear();
    assert_eq!(None, store.load());
    let _ = std::fs::remove_dir(&dir);
}

/// A full disk: the new file is not left half written.
#[cfg(target_os = "linux")]
#[test]
fn a_save_the_disk_has_no_room_for_leaves_nothing() {
    let dir = std::env::temp_dir().join(format!("lj-region-identity-full-{}", std::process::id()));
    let store = FileRegionIdentityStore::new(&dir);
    store.save(b"first").unwrap();
    let staging = dir.join(format!("{FILE_NAME}.tmp"));
    std::os::unix::fs::symlink("/dev/full", &staging).unwrap();
    assert!(store.save(b"second").is_err());
    assert!(std::fs::symlink_metadata(&staging).is_err());
    assert_eq!(Some(b"first".to_vec()), store.load());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_jvm_int_map_order_is_bucket_then_insertion() {
    // Small keys: ascending, whatever the insertion order.
    assert_eq!(vec![1, 3, 7], java_int_map_order(&[7, 1, 3]));
    // 17 and 1 share bucket 1 of a 16-slot table: insertion order within it.
    assert_eq!(vec![17, 1, 2], java_int_map_order(&[2, 17, 1]));
    // Thirteen keys grow the table to 32: 17 gets its own bucket.
    let keys: Vec<usize> = (0..12).chain([17]).collect();
    assert_eq!(keys, java_int_map_order(&keys));
}

#[test]
fn the_row_hash_is_fnv_over_float_bits() {
    assert_eq!(-0x340d631b7bdddcdb, row_hash(&[]));
    assert_ne!(row_hash(&[0.0]), row_hash(&[-0.0]));
}
