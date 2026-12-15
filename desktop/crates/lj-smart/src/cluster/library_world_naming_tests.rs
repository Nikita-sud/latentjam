// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LibraryWorldNamingTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use std::collections::HashSet;

use super::*;

fn world(name: &str, ids: &[String]) -> LibraryWorld {
    LibraryWorld::new(name, ids.iter().map(TrackDescriptor::new).collect())
}

fn strs(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn group(name: &str, ids: &[String]) -> (String, HashSet<String>) {
    (name.to_string(), ids.iter().cloned().collect())
}

fn range(prefix: &str, to: usize) -> Vec<String> {
    (1..=to).map(|i| format!("{prefix}{i}")).collect()
}

fn renamed(worlds: Vec<LibraryWorld>, groups: &[(String, HashSet<String>)]) -> Vec<LibraryWorld> {
    named_after_groups(worlds, groups, GROUP_NAME_CONTAINMENT, &[])
}

fn names(worlds: &[LibraryWorld]) -> Vec<&str> {
    worlds.iter().map(|w| w.name.as_str()).collect()
}

#[test]
fn a_world_mostly_inside_one_playlist_takes_its_name() {
    let out = renamed(
        vec![world("Mix 1", &strs(&["a", "b", "c", "d", "e"]))],
        &[group("Phonk", &strs(&["a", "b", "c", "x", "y"]))],
    );
    assert_eq!("Phonk", out[0].name);
    assert_eq!(LibraryWorldNameSource::Playlist, out[0].name_source);
}

#[test]
fn weak_overlap_keeps_the_generated_name() {
    let out = renamed(
        vec![world("Mix 1", &strs(&["a", "b", "c", "d", "e"]))],
        &[group("Phonk", &strs(&["a", "b"]))],
    );
    assert_eq!("Mix 1", out[0].name);
    assert_eq!(LibraryWorldNameSource::Genre, out[0].name_source);
}

#[test]
fn one_playlist_names_only_its_best_world() {
    let out = renamed(
        vec![
            world("Mix 1", &strs(&["a", "b", "c", "z", "w"])),
            world("Mix 2", &strs(&["d", "e", "f"])),
        ],
        &[group("Anime", &strs(&["a", "b", "c", "d", "e", "f"]))],
    );
    assert_eq!(vec!["Mix 1", "Anime"], names(&out));
}

#[test]
fn names_differing_only_by_whitespace_and_case_name_only_one_world() {
    let out = renamed(
        vec![
            world("Mix 1", &strs(&["a", "b", "c"])),
            world("Mix 2", &strs(&["d", "e", "f"])),
        ],
        &[
            group("  Chill  ", &strs(&["a", "b", "c"])),
            group("chill", &strs(&["d", "e", "f"])),
        ],
    );
    assert_eq!(vec!["Chill", "Mix 2"], names(&out));
}

#[test]
fn first_group_wins_an_equal_containment_tie() {
    let out = renamed(
        vec![world("Mix 1", &strs(&["a", "b", "c"]))],
        &[
            group("My playlist", &strs(&["a", "b", "c"])),
            group("Album title", &strs(&["a", "b", "c"])),
        ],
    );
    assert_eq!("My playlist", out[0].name);
}

#[test]
fn a_tight_playlist_outranks_a_broad_one_that_covers_the_region_more_fully() {
    let region = range("t", 48);
    let mut broad = region[..46].to_vec();
    broad.extend(range("a", 400));
    let mut tight = region[..35].to_vec();
    tight.push("g1".into());
    let out = renamed(
        vec![world("Anime", &region)],
        &[group("Anime", &broad), group("GTO", &tight)],
    );
    assert_eq!("GTO", out[0].name);
}

#[test]
fn an_album_over_half_the_region_outranks_a_playlist_over_all_of_it() {
    let region = range("t", 40);
    let album = region[..20].to_vec();
    let mut playlist = region.clone();
    playlist.extend(range("p", 160));
    let out = renamed(
        vec![world("Rock", &region)],
        &[group("Everyday", &playlist), group("The Album", &album)],
    );
    assert_eq!("The Album", out[0].name);
}

#[test]
fn a_playlist_over_the_whole_region_outranks_an_album_over_half_of_it() {
    let region = range("t", 50);
    let album = region[..25].to_vec();
    let mut playlist = region.clone();
    playlist.extend(range("p", 10));
    let out = renamed(
        vec![world("Rock", &region)],
        &[group("The Album", &album), group("Road Trip", &playlist)],
    );
    assert_eq!("Road Trip", out[0].name);
}

#[test]
fn a_nested_playlist_names_its_world_before_the_broader_playlist_does() {
    let (j, a) = (range("j", 20), range("a", 20));
    let both: Vec<String> = j.iter().chain(&a).cloned().collect();
    let out = renamed(
        vec![world("Mix 1", &j), world("Mix 2", &a)],
        &[group("Anime", &both), group("JoJo", &j)],
    );
    assert_eq!(vec!["JoJo", "Anime"], names(&out));
}

#[test]
fn the_most_specific_playlist_names_a_nested_world() {
    let out = renamed(
        vec![
            world("Mix 1", &strs(&["j1", "j2", "j3", "j4"])),
            world("Mix 2", &strs(&["a1", "a2", "a3", "j5"])),
        ],
        &[
            group(
                "Anime",
                &strs(&["a1", "a2", "a3", "a4", "j1", "j2", "j3", "j4", "j5"]),
            ),
            group("JoJo", &strs(&["j1", "j2", "j3", "j4", "j5"])),
        ],
    );
    assert_eq!(vec!["JoJo", "Anime"], names(&out));
}
