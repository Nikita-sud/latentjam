// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ChainArtistSetsTest.kt (core/smart commonTest, `smart.chain`): the chain's artist
//! identity from the artist list.

use lj_smart::kt::strings::ulong_to_base36;
use lj_smart::text::artist_sets::{self, KnownArtists};
use lj_smart::text::{TrackMeta, TrackMetaFields};

/// A name list in place of the pack: a credit part is known when it is one of these names, keyed
/// by its position.
struct Names;

const NAMES: [&str; 9] = [
    "Queen",
    "David Bowie",
    "Dr. Dre",
    "Snoop Dogg",
    "Nate Dogg",
    "Earth, Wind & Fire",
    "Maroon 5",
    "Christina Aguilera",
    "Simon & Garfunkel",
];

impl KnownArtists for Names {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        let n = artist_sets::normalize(Some(raw));
        NAMES
            .iter()
            .position(|name| artist_sets::normalize(Some(name)) == n)
            .map(|i| i as i64 + 1)
    }
}

fn meta_titled(artist: &str, title: &str) -> TrackMeta {
    TrackMeta::new(TrackMetaFields {
        title: Some(title.to_string()),
        artist: Some(artist.to_string()),
        artist_set: Some(
            artist_sets::parse_credit(Some(artist), Some(title), &Names)
                .artists
                .into_iter()
                .map(ulong_to_base36)
                .collect(),
        ),
        ..TrackMetaFields::default()
    })
}

fn meta(artist: &str) -> TrackMeta {
    meta_titled(artist, "t")
}

#[test]
fn a_featured_artist_is_the_same_artist_as_their_own_tracks() {
    let duet = meta("Queen feat. David Bowie");
    assert_eq!(duet.artists().len(), 2);
    assert!(duet.shares_artist_with(&meta("Queen")));
    assert!(duet.shares_artist_with(&meta("David Bowie")));
    assert_eq!(meta("Queen").artist_key(), duet.artist_key());
}

#[test]
fn a_whole_credit_of_several_artists_counts_for_each_of_them() {
    let episode = meta("Dr. Dre feat. Snoop Dogg & Nate Dogg");
    assert_eq!(episode.artists().len(), 3);
    assert!(episode.shares_artist_with(&meta("Snoop Dogg")));
    assert!(episode.has_artist(meta("Nate Dogg").artist_key()));
    assert!(meta("Maroon 5 feat. Christina Aguilera").shares_artist_with(&meta("Maroon 5")));
}

#[test]
fn a_known_name_with_a_separator_in_it_stays_one_artist() {
    assert_eq!(meta("Earth, Wind & Fire").artists().len(), 1);
    assert_eq!(meta("Simon & Garfunkel").artists().len(), 1);
    assert!(!meta("Simon & Garfunkel").shares_artist_with(&meta("Earth, Wind & Fire")));
}

#[test]
fn an_unknown_credit_is_split_only_where_every_part_is_known() {
    assert_eq!(meta("Foo Fighters & Bar Band").artists().len(), 1);
    assert_eq!(meta("Queen & David Bowie").artists().len(), 2);
}

#[test]
fn a_title_s_featured_artist_is_credited_too() {
    assert!(meta_titled("Dr. Dre", "Still D.R.E. (feat. Snoop Dogg)")
        .shares_artist_with(&meta("Snoop Dogg")));
}

#[test]
fn a_placeholder_credit_has_no_artist_and_groups_nothing() {
    let various = meta("Various Artists");
    assert!(various.artists().is_empty());
    assert_eq!(various.artist_key(), "");
    assert!(!various.shares_artist_with(&meta("Various Artists")));
}

#[test]
fn without_the_artist_list_the_one_display_string_key_is_unchanged() {
    let plain = TrackMeta::basic(Some("t"), Some("Queen feat. David Bowie"), None, None, None);
    assert_eq!(plain.artists(), &["queen feat. david bowie".to_string()]);
    assert_eq!(plain.artist_key(), "queen feat. david bowie");
}
