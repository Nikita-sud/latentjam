// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `MediaBrowseSearchTest.kt`.

use super::*;
use crate::model::TrackId;

fn track(
    id: &str,
    title: &str,
    artist: Option<&str>,
    album: Option<&str>,
    genre: Option<&str>,
) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(title.to_string()),
        artist: artist.map(str::to_string),
        album: album.map(str::to_string),
        genre: genre.map(str::to_string),
        audio_uri: Some(format!("content://{id}")),
        ..TrackDescriptor::new(TrackId(id.to_string()))
    }
}

fn ids(tracks: &[TrackDescriptor]) -> Vec<&str> {
    tracks.iter().map(|track| track.id.0.as_str()).collect()
}

#[test]
fn exact_title_beats_earlier_album_and_genre_matches() {
    let album_match = track("album", "Unrelated", None, Some("Midnight Drive"), None);
    let genre_match = track("genre", "Elsewhere", None, None, Some("Midnight Drive"));
    let title_match = track("title", "Midnight Drive", None, None, None);

    assert_eq!(
        vec!["title", "album", "genre"],
        ids(&rank_media_search(
            &[album_match, genre_match, title_match],
            "midnight drive"
        )),
    );
}

#[test]
fn artist_and_title_phrase_beats_partial_title() {
    let partial = track("partial", "David Bowie Heroes Collection", None, None, None);
    let requested = track("requested", "Heroes", Some("David Bowie"), None, None);

    assert_eq!(
        "requested",
        rank_media_search(&[partial, requested], "David Bowie Heroes")[0]
            .id
            .0,
    );
}

#[test]
fn blank_query_returns_nothing_and_duplicate_ids_appear_once() {
    let first = track("same", "One", None, None, None);
    let duplicate = track("same", "One remaster", None, None, None);

    assert_eq!(
        Vec::<TrackDescriptor>::new(),
        rank_media_search(std::slice::from_ref(&first), "   \t")
    );
    assert_eq!(1, rank_media_search(&[first, duplicate], "one").len());
}

#[test]
fn browse_pages_validate_bounds_and_do_not_overflow() {
    let items = [0, 1, 2, 3, 4];
    assert_eq!(Some(vec![2, 3]), browse_page(&items, 1, 2));
    assert_eq!(Some(Vec::new()), browse_page(&items, i32::MAX, i32::MAX));
    assert_eq!(None, browse_page(&items, -1, 2));
    assert_eq!(None, browse_page(&items, 0, 0));
}

#[test]
fn a_request_naming_an_album_or_a_song_with_its_artist_finds_it() {
    let together = track(
        "together",
        "Come Together",
        Some("The Beatles"),
        Some("Abbey Road"),
        None,
    );
    let something = track(
        "something",
        "Something",
        Some("The Beatles"),
        Some("Abbey Road"),
        None,
    );
    let help = track("help", "Help!", Some("The Beatles"), Some("Help!"), None);
    let heroes = track("heroes", "Heroes", Some("David Bowie"), None, None);
    let library = [together, something, help, heroes];

    // The album with its artist, in either order: its tracks, in the order given.
    assert_eq!(
        vec!["together", "something"],
        ids(&rank_media_search(&library, "Abbey Road The Beatles"))
    );
    assert_eq!(
        vec!["together", "something"],
        ids(&rank_media_search(&library, "the beatles abbey road"))
    );
    // "Song by Artist", as an assistant words it.
    assert_eq!(
        vec!["heroes"],
        ids(&rank_media_search(&library, "Heroes by David Bowie"))
    );
    // Every word has to be there: a word of another artist finds nothing.
    assert_eq!(
        Vec::<&str>::new(),
        ids(&rank_media_search(&library, "Abbey Road David Bowie"))
    );
}

#[test]
fn a_spoken_or_plainly_typed_name_finds_one_written_with_accents_another_alphabet_or_a_hyphen() {
    // The in-app search folds both sides; the car and the voice assistant compared lower-cased
    // text only, so "bjork" found nothing in a library that has Björk.
    let bjork = track("1", "Jóga", Some("Björk"), None, None);
    let mo = track("2", "Final Song", Some("MØ"), None, None);
    let kino = track("3", "Группа крови", Some("Кино"), None, None);
    let swift = track("4", "Anti-Hero", Some("Taylor Swift"), None, None);
    let acdc = track("5", "Thunderstruck", Some("AC/DC"), None, None);
    let all = [
        bjork.clone(),
        mo.clone(),
        kino.clone(),
        swift.clone(),
        acdc.clone(),
    ];
    assert_eq!(vec![bjork.clone()], rank_media_search(&all, "bjork"));
    assert_eq!(vec![bjork.clone()], rank_media_search(&all, "Björk"));
    assert_eq!(vec![bjork], rank_media_search(&all, "joga"));
    assert_eq!(vec![mo], rank_media_search(&all, "mo"));
    assert_eq!(vec![kino.clone()], rank_media_search(&all, "kino"));
    assert_eq!(vec![kino], rank_media_search(&all, "кино"));
    assert_eq!(vec![swift.clone()], rank_media_search(&all, "anti hero"));
    assert_eq!(vec![swift.clone()], rank_media_search(&all, "Anti-Hero"));
    assert_eq!(vec![acdc.clone()], rank_media_search(&all, "ac dc"));
    assert_eq!(vec![acdc], rank_media_search(&all, "AC/DC"));
    assert_eq!(
        vec![swift],
        rank_media_search(&all, "anti hero taylor swift")
    );
}

#[test]
fn the_typographic_hyphen_of_a_tagger_parts_words_like_the_keyboard_one() {
    // MusicBrainz Picard writes U+2010 where a keyboard writes "-". The fold deletes it, so
    // "Wu\u{2010}Tang" was the one word "wutang" and a spoken "wu tang clan" found nothing.
    let cream = track("1", "C.R.E.A.M.", Some("Wu\u{2010}Tang Clan"), None, None);
    let other = track("2", "Hello", Some("Adele"), None, None);
    let both = [cream.clone(), other];
    assert_eq!(
        vec![cream.clone()],
        rank_media_search(&both, "wu tang clan")
    );
    assert_eq!(vec![cream], rank_media_search(&both, "Wu-Tang Clan"));
}

#[test]
fn a_name_made_only_of_signs_is_still_found_by_typing_it() {
    let band = track("1", "Myth Takes", Some("!!!"), None, None);
    let plus = track("2", "Perfect", Some("Ed Sheeran"), Some("+"), None);
    let other = track("3", "Hello", Some("Adele"), None, None);
    let all = [band.clone(), plus.clone(), other];
    assert_eq!(vec![band], rank_media_search(&all, "!!!"));
    assert_eq!(vec![plus], rank_media_search(&all, "+"));
    assert_eq!(
        Vec::<TrackDescriptor>::new(),
        rank_media_search(&all, "   ")
    );
}

// Extra: the whitespace split is Java's ASCII `\s`, so a no-break space stays inside a word.
#[test]
fn only_ascii_whitespace_parts_words() {
    assert_eq!("a b", plain_search_text(Some(" A\u{b}\u{c}B\r\n")));
    assert_eq!("a\u{a0}b", plain_search_text(Some("A\u{a0}B")));
    assert_eq!("", normalized_search_text(None));
}
