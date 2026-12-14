// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/FolderTreeTest.kt and FolderTreeLookupTest.kt

mod common;

use std::collections::HashSet;
use std::sync::Arc;

use common::*;
use lj_library::catalog::folder_track_order;
use lj_library::folder_tree::{key_of, locate, LIBRARY_ROOT_KEY, PRIMARY_VOLUME};
use lj_library::{FolderNode, FolderPlace, FolderTree, SongSortDirection, Track, TrackDescriptor};

const PRIMARY: &str = PRIMARY_VOLUME;
const CARD: &str = "1a2b-3c4d";
const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

fn track_in(id: &str, folder: Option<&str>, volume: Option<&str>, title: Option<&str>) -> Track {
    TrackDescriptor {
        title: title.map(str::to_string),
        folder_path: folder.map(str::to_string),
        storage_volume: volume.map(str::to_string),
        ..d(id)
    }
    .arc()
}

fn track(id: &str, folder: Option<&str>) -> Track {
    track_in(id, folder, Some(PRIMARY), Some(id))
}

fn on(id: &str, folder: Option<&str>, volume: Option<&str>) -> Track {
    track_in(id, folder, volume, Some(id))
}

fn titled(id: &str, folder: &str, title: &str) -> Track {
    track_in(id, Some(folder), Some(PRIMARY), Some(title))
}

fn folder_names(node: &FolderNode, direction: SongSortDirection) -> Vec<String> {
    node.folders_in(direction)
        .iter()
        .map(|f| f.name().to_string())
        .collect()
}

fn node(tree: &FolderTree, volume: &str, path: &str) -> Arc<FolderNode> {
    tree.node(&key_of(Some(volume), path))
        .cloned()
        .unwrap_or_else(|| panic!("no folder {volume}:{path}"))
}

fn genre_artist_album() -> Vec<Track> {
    vec![
        titled(
            "hells-bells",
            "Music/Rock/AC DC/Back in Black",
            "Hells Bells",
        ),
        titled("shoot", "Music/Rock/AC DC/Back in Black", "Shoot to Thrill"),
        titled(
            "come-together",
            "Music/Rock/The Beatles/Abbey Road",
            "Come Together",
        ),
        titled(
            "something",
            "Music/Rock/The Beatles/Abbey Road",
            "Something",
        ),
        titled("help", "Music/Rock/The Beatles/Help", "Help"),
        titled("so-what", "Music/Jazz/Miles Davis/Kind of Blue", "So What"),
        titled("intro", "Music", "Intro"),
        titled("voice-note", "Recordings", "Voice note"),
    ]
}

#[test]
fn one_volume_makes_its_own_root_and_nested_folders_keep_their_hierarchy() {
    let tree = FolderTree::build(&genre_artist_album());
    assert!(!tree.spans_volumes());
    assert!(tree.root.is_volume_root());
    assert_eq!(Some(PRIMARY), tree.root.volume.as_deref());
    assert_eq!(
        strings(&["Music", "Recordings"]),
        folder_names(&tree.root, ASC)
    );
    let music = node(&tree, PRIMARY, "Music");
    assert_eq!(strings(&["Jazz", "Rock"]), folder_names(&music, ASC));
    assert_eq!(strings(&["intro"]), ids(&music.tracks));
    let rock = node(&tree, PRIMARY, "Music/Rock");
    assert_eq!(strings(&["AC DC", "The Beatles"]), folder_names(&rock, ASC));
    let beatles = node(&tree, PRIMARY, "Music/Rock/The Beatles");
    assert_eq!(
        strings(&["Abbey Road", "Help"]),
        folder_names(&beatles, ASC)
    );
    assert!(beatles.tracks.is_empty());
    let abbey_road = node(&tree, PRIMARY, "Music/Rock/The Beatles/Abbey Road");
    assert_eq!("Abbey Road", abbey_road.name());
    assert_eq!("Music/Rock/The Beatles/Abbey Road", abbey_road.path);
    assert_eq!(
        strings(&["come-together", "something"]),
        ids(&abbey_road.tracks)
    );
}

#[test]
fn counts_include_every_track_below_a_folder() {
    let tree = FolderTree::build(&genre_artist_album());
    assert_eq!(8, tree.root.track_count);
    assert_eq!(7, node(&tree, PRIMARY, "Music").track_count);
    assert_eq!(5, node(&tree, PRIMARY, "Music/Rock").track_count);
    assert_eq!(
        3,
        node(&tree, PRIMARY, "Music/Rock/The Beatles").track_count
    );
    assert_eq!(1, node(&tree, PRIMARY, "Recordings").track_count);
}

#[test]
fn folders_sort_by_name_with_the_direction_applied_to_subfolders_only() {
    let tree = FolderTree::build(&[
        track("b", Some("Music/beta")),
        track("a", Some("Music/Alpha")),
        track("c", Some("Music/(Gamma)")),
        titled("loose-z", "Music", "Zed"),
        titled("loose-a", "Music", "Ant"),
    ]);
    let music = node(&tree, PRIMARY, "Music");
    assert_eq!(
        strings(&["Alpha", "beta", "(Gamma)"]),
        folder_names(&music, ASC)
    );
    assert_eq!(
        strings(&["(Gamma)", "beta", "Alpha"]),
        folder_names(&music, DESC)
    );
    assert_eq!(strings(&["loose-a", "loose-z"]), ids(&music.tracks));
}

#[test]
fn a_folder_plays_its_own_tracks_first_and_then_each_subfolder_by_path() {
    let tree = FolderTree::build(&genre_artist_album());
    let music = node(&tree, PRIMARY, "Music");
    assert_eq!(
        strings(&[
            "intro",
            "so-what",
            "hells-bells",
            "shoot",
            "come-together",
            "something",
            "help"
        ]),
        ids(&music.all_tracks(ASC))
    );
    assert_eq!(
        strings(&[
            "intro",
            "help",
            "come-together",
            "something",
            "hells-bells",
            "shoot",
            "so-what"
        ]),
        ids(&music.all_tracks(DESC))
    );
}

#[test]
fn play_order_of_any_set_of_tracks_matches_the_order_their_folders_play_in() {
    // Kotlin shuffles with Random(7); any permutation serves, so a fixed one stands in for it.
    let base = genre_artist_album();
    let mut shuffled: Vec<Track> = [5, 2, 7, 0, 3, 6, 1, 4]
        .iter()
        .map(|&i| base[i].clone())
        .collect();
    shuffled.push(on("sd-song", Some("Music/Rock"), Some(CARD)));
    shuffled.push(track("loose-root", None));
    let tree = FolderTree::build(&shuffled);
    for direction in [ASC, DESC] {
        assert_eq!(
            ids(&tree.root.all_tracks(direction)),
            ids(&FolderTree::in_play_order(
                &shuffled,
                direction,
                &folder_track_order
            )),
            "direction {direction:?}"
        );
    }
    let wanted: HashSet<&str> = ["help", "intro", "shoot", "sd-song"].into();
    let picked: Vec<Track> = shuffled
        .iter()
        .filter(|t| wanted.contains(t.id.0.as_str()))
        .cloned()
        .collect();
    assert_eq!(
        strings(&["intro", "shoot", "help", "sd-song"]),
        ids(&FolderTree::in_play_order(
            &picked,
            ASC,
            &folder_track_order
        ))
    );
}

#[test]
fn several_volumes_each_get_a_root_with_the_device_storage_first() {
    let tree = FolderTree::build(&[
        on("card-rock", Some("Music/Rock"), Some(CARD)),
        on("phone-rock", Some("Music/Rock"), Some(PRIMARY)),
        on("usb", Some("Audio"), Some("0000-1111")),
    ]);
    assert!(tree.spans_volumes());
    assert!(tree.root.is_library_root);
    assert_eq!(LIBRARY_ROOT_KEY, tree.root.key);
    let volumes: Vec<Option<&str>> = tree
        .root
        .folders
        .iter()
        .map(|f| f.volume.as_deref())
        .collect();
    assert_eq!(vec![Some(PRIMARY), Some("0000-1111"), Some(CARD)], volumes);
    assert!(tree.root.folders.iter().all(|f| f.is_volume_root()));
    let descending = tree.root.folders_in(DESC);
    assert_eq!(tree.root.folders.len(), descending.len());
    assert!(tree
        .root
        .folders
        .iter()
        .zip(&descending)
        .all(|(a, b)| Arc::ptr_eq(a, b)));
    assert_eq!(
        strings(&["phone-rock"]),
        ids(&node(&tree, PRIMARY, "Music/Rock").tracks)
    );
    assert_eq!(
        strings(&["card-rock"]),
        ids(&node(&tree, CARD, "Music/Rock").tracks)
    );
    assert_eq!(3, tree.root.track_count);
}

fn id_set(tracks: &[Track]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.0.clone()).collect()
}

#[test]
fn an_absolute_path_loses_its_mount_point_and_lands_on_its_volume() {
    let tree = FolderTree::build(&[
        on("emulated", Some("/storage/emulated/0/Music/Rock"), None),
        on("self", Some("storage/self/primary/Music/Rock/"), None),
        on("legacy", Some("/sdcard/Music"), None),
        on("mnt", Some("/mnt/sdcard/Music"), None),
        on("card", Some("/storage/1A2B-3C4D/Music"), None),
        on("media-rw", Some("/mnt/media_rw/1A2B-3C4D/Music"), None),
        on(
            "backslashes",
            Some("\\storage\\emulated\\0\\Music\\\\Rock"),
            None,
        ),
    ]);
    assert!(tree.spans_volumes());
    let volumes: Vec<Option<&str>> = tree
        .root
        .folders
        .iter()
        .map(|f| f.volume.as_deref())
        .collect();
    assert_eq!(vec![Some(PRIMARY), Some(CARD)], volumes);
    assert_eq!(
        strings(&["Music"]),
        folder_names(&tree.root.folders[0], ASC)
    );
    let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
    assert_eq!(
        set(&["emulated", "self", "backslashes"]),
        id_set(&node(&tree, PRIMARY, "Music/Rock").tracks)
    );
    assert_eq!(
        set(&["legacy", "mnt"]),
        id_set(&node(&tree, PRIMARY, "Music").tracks)
    );
    assert_eq!(
        set(&["card", "media-rw"]),
        id_set(&node(&tree, CARD, "Music").tracks)
    );
}

fn place(volume: Option<&str>, path: &str) -> FolderPlace {
    FolderPlace {
        volume: volume.map(str::to_string),
        path: path.to_string(),
    }
}

#[test]
fn a_known_volume_wins_and_keeps_a_folder_that_is_merely_named_sdcard() {
    assert_eq!(
        place(Some(PRIMARY), "sdcard/Music"),
        locate(Some(PRIMARY), Some("sdcard/Music"))
    );
    assert_eq!(
        place(Some(CARD), "Music"),
        locate(Some(CARD), Some("storage/1A2B-3C4D/Music"))
    );
    assert_eq!(
        place(Some(PRIMARY), "storage/Music"),
        locate(Some(PRIMARY), Some("storage/Music"))
    );
    assert_eq!(
        place(None, "Music/Rock"),
        locate(None, Some("Music//Rock/"))
    );
    assert_eq!(place(Some(PRIMARY), ""), locate(Some(PRIMARY), None));
    assert_eq!(
        place(Some(PRIMARY), ""),
        locate(None, Some("/storage/emulated/0"))
    );
}

#[test]
fn a_file_in_the_volume_root_is_a_track_of_the_root_itself() {
    let tree = FolderTree::build(&[track("loose", None), track("in-music", Some("Music"))]);
    assert_eq!(strings(&["loose"]), ids(&tree.root.tracks));
    assert_eq!(strings(&["Music"]), folder_names(&tree.root, ASC));
    assert_eq!(2, tree.root.track_count);
}

#[test]
fn folders_the_library_filtered_empty_disappear_while_their_parents_stay() {
    let excluded = ["Music/Rock", "Music/Rock/AC DC/Back in Black"];
    let visible: Vec<Track> = genre_artist_album()
        .into_iter()
        .filter(|t| !excluded.contains(&t.folder_path.as_deref().unwrap_or("")))
        .collect();
    let tree = FolderTree::build(&visible);
    let rock = node(&tree, PRIMARY, "Music/Rock");
    assert!(tree
        .node(&key_of(Some(PRIMARY), "Music/Rock/AC DC/Back in Black"))
        .is_none());
    assert!(tree
        .node(&key_of(Some(PRIMARY), "Music/Rock/AC DC"))
        .is_none());
    assert_eq!(strings(&["The Beatles"]), folder_names(&rock, ASC));
    assert_eq!(3, rock.track_count);
    assert_eq!(6, tree.root.track_count);
    assert!(rock
        .all_tracks(ASC)
        .iter()
        .all(|t| !excluded.contains(&t.folder_path.as_deref().unwrap_or(""))));
}

#[test]
fn no_folder_in_the_tree_is_empty() {
    fn check(node: &FolderNode) {
        assert!(node.track_count > 0, "{}", node.key);
        node.folders.iter().for_each(|f| check(f));
    }
    check(&FolderTree::build(&genre_artist_album()).root);
    let empty = FolderTree::build(&[]);
    assert_eq!(0, empty.root.track_count);
    assert!(empty.root.folders.is_empty());
}

#[test]
fn ios_paths_without_a_volume_make_one_root() {
    let tree = FolderTree::build(&[
        on("music-app", Some("Music"), None),
        on("imported", Some("Imported/Album"), None),
        on("documents-root", None, None),
    ]);
    assert!(!tree.spans_volumes());
    assert_eq!(None, tree.root.volume);
    assert_eq!(":", tree.root.key);
    assert_eq!(
        strings(&["Imported", "Music"]),
        folder_names(&tree.root, ASC)
    );
    assert_eq!(strings(&["documents-root"]), ids(&tree.root.tracks));
    assert_eq!(":Imported/Album", tree.node(":Imported/Album").unwrap().key);
    assert_eq!(3, tree.root.track_count);
}

#[test]
fn a_remembered_folder_that_emptied_out_falls_back_to_its_nearest_ancestor() {
    let tree = FolderTree::build(&genre_artist_album());
    let rock = node(&tree, PRIMARY, "Music/Rock");
    let rock_key = key_of(Some(PRIMARY), "Music/Rock");
    assert!(Arc::ptr_eq(&rock, &tree.nearest(Some(&rock_key))));
    let deeper = key_of(Some(PRIMARY), "Music/Rock/Deleted/Deeper");
    assert!(Arc::ptr_eq(&rock, &tree.nearest(Some(&deeper))));
    let card_rock = key_of(Some(CARD), "Music/Rock");
    assert!(Arc::ptr_eq(&tree.root, &tree.nearest(Some(&card_rock))));
    assert!(Arc::ptr_eq(
        &tree.root,
        &tree.nearest(Some(LIBRARY_ROOT_KEY))
    ));
    assert!(Arc::ptr_eq(&tree.root, &tree.nearest(None)));
    assert!(Arc::ptr_eq(&tree.root, &tree.nearest(Some("no separator"))));
}

#[test]
fn the_trail_runs_from_the_root_down_to_the_folder() {
    let one_volume = FolderTree::build(&genre_artist_album());
    let abbey_road = node(&one_volume, PRIMARY, "Music/Rock/The Beatles/Abbey Road");
    let names: Vec<String> = one_volume
        .trail(&abbey_road)
        .iter()
        .map(|n| n.name().to_string())
        .collect();
    assert_eq!(
        strings(&["", "Music", "Rock", "The Beatles", "Abbey Road"]),
        names
    );
    let root_trail = one_volume.trail(&one_volume.root);
    assert_eq!(1, root_trail.len());
    assert!(Arc::ptr_eq(&one_volume.root, &root_trail[0]));

    let mut library = genre_artist_album();
    library.push(on("sd", Some("Music"), Some(CARD)));
    let two_volumes = FolderTree::build(&library);
    let card_music = node(&two_volumes, CARD, "Music");
    let keys: Vec<String> = two_volumes
        .trail(&card_music)
        .iter()
        .map(|n| n.key.clone())
        .collect();
    assert_eq!(
        vec![
            LIBRARY_ROOT_KEY.to_string(),
            key_of(Some(CARD), ""),
            key_of(Some(CARD), "Music")
        ],
        keys
    );
}

// FolderTreeLookupTest.kt

fn lookup_libraries() -> Vec<Vec<Track>> {
    let one_volume = vec![
        on("a", Some("Music/Rock/AC DC"), Some(PRIMARY)),
        on("b", Some("Music/Rock"), Some(PRIMARY)),
        on("c", Some("Music/Jazz/Miles Davis"), Some(PRIMARY)),
        on("d", Some("Podcasts"), Some(PRIMARY)),
        on("e", Some("/storage/emulated/0/Download/"), Some(PRIMARY)),
    ];
    let mut two_volumes = one_volume.clone();
    two_volumes.push(on("f", Some("Music"), Some(CARD)));
    two_volumes.push(on("g", Some(""), Some(CARD)));
    let unnamed = vec![
        on("h", Some("Music/Live"), None),
        on("i", Some("sdcard/Old"), None),
    ];
    vec![one_volume, two_volumes, unnamed, Vec::new()]
}

fn lookup_keys() -> Vec<String> {
    let mut keys = strings(&[
        "",
        ":",
        "external_primary:",
        "external_primary:Music",
        "external_primary:Music/Rock",
        "external_primary:Music/Rock/AC DC",
        "external_primary:Music/Ro",
        "external_primary:Music/Rock/",
        "external_primary:Music/Jazz",
        "external_primary:Music/Jazz/Miles Davis",
        "external_primary:Podcasts",
        "external_primary:Download",
        "external_primary:Gone",
        "external_primary:Rock",
        "external_primary",
    ]);
    for k in [":", ":Music", ":Music/Rock", ":Gone"] {
        keys.push(format!("{CARD}{k}"));
    }
    keys.extend(strings(&[
        ":Music",
        ":Music/Live",
        ":Old",
        "external_primary:Old",
        "other:",
        "Music",
    ]));
    keys
}

#[test]
fn a_folder_is_found_without_building_the_tree_exactly_when_the_built_tree_has_it() {
    for library in lookup_libraries() {
        let tree = FolderTree::build(&library);
        for key in lookup_keys() {
            assert_eq!(
                tree.node(&key).is_some(),
                FolderTree::holds_folder(&library, &key),
                "folder {key} of {}",
                library.len()
            );
        }
    }
}

#[test]
fn a_folders_own_tracks_are_found_without_building_the_tree_exactly_when_the_built_tree_has_them() {
    for library in lookup_libraries() {
        let tree = FolderTree::build(&library);
        for key in lookup_keys() {
            assert_eq!(
                tree.node(&key).is_some_and(|n| !n.tracks.is_empty()),
                FolderTree::holds_tracks_in(&library, &key),
                "tracks of {key} of {}",
                library.len()
            );
        }
    }
}
