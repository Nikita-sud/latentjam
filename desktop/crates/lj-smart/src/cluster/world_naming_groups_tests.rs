// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `WorldNamingGroupsTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use super::*;
use crate::cluster::library_worlds::{
    named_after_groups, named_after_naming_groups, LibraryWorld, LibraryWorldNameSource,
    GROUP_NAME_CONTAINMENT,
};

fn track(
    id: &str,
    artist: Option<&str>,
    album_artist: Option<&str>,
    album: Option<&str>,
) -> TrackDescriptor {
    TrackDescriptor {
        artist: artist.map(str::to_string),
        album_artist: album_artist.map(str::to_string),
        album: album.map(str::to_string),
        ..TrackDescriptor::new(id)
    }
}

fn by_artist(id: &str, artist: &str) -> TrackDescriptor {
    track(id, Some(artist), None, None)
}

fn ids_of(tracks: &[TrackDescriptor]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

fn refs(tracks: &[TrackDescriptor]) -> Vec<&TrackDescriptor> {
    tracks.iter().collect()
}

fn rename(world: LibraryWorld, naming: &WorldNamingGroups) -> LibraryWorld {
    let mut out = named_after_naming_groups(vec![world], naming, GROUP_NAME_CONTAINMENT);
    assert_eq!(1, out.len());
    out.remove(0)
}

#[test]
fn a_one_composer_soundtrack_still_names_its_region() {
    let score: Vec<TrackDescriptor> = (1..=12)
        .map(|i| {
            track(
                &format!("ost{i}"),
                Some("Yugo Kanno"),
                None,
                Some("JoJo OST"),
            )
        })
        .collect();
    let others: Vec<TrackDescriptor> = (1..=4)
        .map(|i| by_artist(&format!("other{i}"), &format!("Someone {i}")))
        .collect();
    let all: Vec<TrackDescriptor> = score.iter().chain(&others).cloned().collect();
    let naming = WorldNamingGroups::of(
        &ids_of(&all),
        &[],
        &[(Some("JoJo OST".into()), refs(&score))],
    );
    let renamed = rename(LibraryWorld::new("Film Score", all), &naming);
    assert_eq!("JoJo OST", renamed.name);
    assert_eq!(LibraryWorldNameSource::Album, renamed.name_source);
}

#[test]
fn a_placeholder_album_of_unrelated_artists_does_not_name_a_region() {
    let mut bucket: Vec<TrackDescriptor> = (1..=12)
        .map(|i| {
            track(
                &format!("music{i}"),
                Some(&format!("Artist {i}")),
                None,
                Some("Music"),
            )
        })
        .collect();
    bucket.push(track("music-unknown", Some("Unknown"), None, Some("Music")));
    let naming = WorldNamingGroups::of(
        &ids_of(&bucket),
        &[],
        &[(Some("Music".into()), refs(&bucket))],
    );
    let renamed = rename(
        LibraryWorld::new("Meme & Viral Audio", bucket[..10].to_vec()),
        &naming,
    );
    assert!(naming.albums.is_empty());
    assert_eq!("Meme & Viral Audio", renamed.name);
}

#[test]
fn an_album_is_one_artists_when_that_artist_has_half_of_it() {
    let half: Vec<TrackDescriptor> = (1..=5)
        .map(|i| by_artist(&format!("a{i}"), "Band"))
        .chain((1..=5).map(|i| by_artist(&format!("b{i}"), &format!("Guest {i}"))))
        .collect();
    assert!(looks_like_album(&refs(&half)));
    let less: Vec<TrackDescriptor> = (1..=4)
        .map(|i| by_artist(&format!("a{i}"), "Band"))
        .chain((1..=5).map(|i| by_artist(&format!("b{i}"), &format!("Guest {i}"))))
        .collect();
    assert!(!looks_like_album(&refs(&less)));
}

#[test]
fn the_album_artist_makes_a_soundtrack_with_many_singers_one_release() {
    let vocals: Vec<TrackDescriptor> = (1..=8)
        .map(|i| {
            track(
                &format!("v{i}"),
                Some(&format!("Singer {i}")),
                Some("Hiroyuki Sawano"),
                None,
            )
        })
        .collect();
    assert!(looks_like_album(&refs(&vocals)));
}

#[test]
fn a_various_artists_compilation_is_not_one_artists_album() {
    let compilation: Vec<TrackDescriptor> = (1..=8)
        .map(|i| {
            track(
                &format!("c{i}"),
                Some(&format!("Artist {i}")),
                Some("Various Artists"),
                None,
            )
        })
        .collect();
    assert!(!looks_like_album(&refs(&compilation)));
    let unknown: Vec<TrackDescriptor> = (1..=8)
        .map(|i| by_artist(&format!("u{i}"), "<unknown>"))
        .collect();
    assert!(!looks_like_album(&refs(&unknown)));
}

#[test]
fn featured_guests_do_not_split_the_lead_artist() {
    let album = vec![
        by_artist("1", "Drake"),
        by_artist("2", "Drake feat. Rihanna"),
        by_artist("3", "Drake (ft. Future)"),
        by_artist("4", "Drake featuring Lil Wayne"),
        by_artist("5", "Drake; 21 Savage"),
        by_artist("6", "Someone Else"),
    ];
    assert!(looks_like_album(&refs(&album)));
    let duo: Vec<TrackDescriptor> = (1..=4)
        .map(|i| TrackDescriptor {
            artists: vec!["X".into(), "Y".into()],
            ..by_artist(&format!("t{i}"), "X & Y")
        })
        .collect();
    assert!(looks_like_album(&refs(&duo)));
}

#[test]
fn dead_playlist_entries_do_not_count() {
    let region: Vec<TrackDescriptor> = (1..=20)
        .map(|i| TrackDescriptor::new(format!("t{i}")))
        .collect();
    let elsewhere: Vec<TrackDescriptor> = (1..=10)
        .map(|i| TrackDescriptor::new(format!("e{i}")))
        .collect();
    let library: HashSet<String> = ids_of(&region)
        .union(&ids_of(&elsewhere))
        .cloned()
        .collect();
    let anime: Vec<String> = region
        .iter()
        .map(|t| t.id.clone())
        .chain((1..=300).map(|i| format!("gone{i}")))
        .collect();
    let broad: Vec<String> = region[..14]
        .iter()
        .chain(&elsewhere)
        .map(|t| t.id.clone())
        .collect();
    let playlists = vec![("Anime".to_string(), anime), ("Broad".to_string(), broad)];
    let naming = WorldNamingGroups::of(&library, &playlists, &[]);
    let renamed = rename(LibraryWorld::new("Discovery mix", region.clone()), &naming);
    assert_eq!(
        20,
        naming
            .playlists
            .iter()
            .find(|p| p.0 == "Anime")
            .unwrap()
            .1
            .len()
    );
    assert_eq!("Anime", renamed.name);
    assert_eq!(LibraryWorldNameSource::Playlist, renamed.name_source);
    let whole: Vec<(String, HashSet<String>)> = playlists
        .iter()
        .map(|(name, ids)| (name.clone(), ids.iter().cloned().collect()))
        .collect();
    let named = named_after_groups(
        vec![LibraryWorld::new("Discovery mix", region)],
        &whole,
        GROUP_NAME_CONTAINMENT,
        &[],
    );
    assert_eq!("Broad", named[0].name);
}

#[test]
fn groups_with_nothing_left_are_dropped() {
    let kept: Vec<TrackDescriptor> = (1..=3)
        .map(|i| track(&format!("k{i}"), Some("Band"), None, Some("Album")))
        .collect();
    let naming = WorldNamingGroups::of(
        &ids_of(&kept[..1]),
        &[
            ("Gone".into(), vec!["x".into(), "y".into()]),
            (" ".into(), kept.iter().map(|t| t.id.clone()).collect()),
        ],
        &[(Some("Album".into()), refs(&kept)), (None, refs(&kept))],
    );
    assert!(naming.playlists.is_empty());
    assert!(naming.albums.is_empty());
}

#[test]
fn a_playlist_still_wins_an_equal_claim_over_an_album() {
    let region: Vec<TrackDescriptor> = (1..=6)
        .map(|i| track(&format!("t{i}"), Some("Band"), None, Some("The Album")))
        .collect();
    let naming = WorldNamingGroups::of(
        &ids_of(&region),
        &[(
            "Road Trip".into(),
            region.iter().map(|t| t.id.clone()).collect(),
        )],
        &[(Some("The Album".into()), refs(&region))],
    );
    let renamed = rename(LibraryWorld::new("Rock", region), &naming);
    assert_eq!("Road Trip", renamed.name);
    assert_eq!(LibraryWorldNameSource::Playlist, renamed.name_source);
}

#[test]
fn the_featuring_split_is_the_kotlin_regex() {
    assert_eq!("Drake", before_featuring("Drake feat. Rihanna"));
    assert_eq!("Drake", before_featuring("Drake  [FT Future"));
    assert_eq!("Drake", before_featuring("Drake FEATURİNG X"));
    assert_eq!("Drake featx", before_featuring("Drake featx"));
    assert_eq!("Drake feat.", before_featuring("Drake feat."));
    assert_eq!("A", before_featuring("A\tft.\tB"));
}

#[test]
fn a_full_width_space_before_feat_ends_the_lead_credit() {
    let tracks: Vec<TrackDescriptor> = ["A", "B", "C"]
        .iter()
        .map(|guest| TrackDescriptor {
            artist: Some(format!("歌手\u{3000}feat. {guest}")),
            ..TrackDescriptor::new(*guest)
        })
        .collect();
    assert!(looks_like_album(&tracks.iter().collect::<Vec<_>>()));
}
