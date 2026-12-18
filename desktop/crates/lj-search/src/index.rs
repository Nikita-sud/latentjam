// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library read for search once (`SearchIndex`, SearchScreen.kt:1331-1387): each track's
//! title, artist, album and genre normalized and split into words, in both readings a name can be
//! typed in. Build it off the window's thread when the library changes, not per keystroke.

use std::collections::HashMap;
use std::sync::Arc;

use crate::text::{normalize_search_text, search_tokens, spaced_search_text};
use crate::SearchTrack;

/// One value of one field, read for search once: an artist, an album or a genre is on many
/// tracks, and they share it.
#[derive(Debug)]
pub(crate) struct Read {
    /// The normalized value; `None` when it holds no letter or digit.
    pub field: Option<Box<str>>,
    pub tokens: Vec<Box<str>>,
    /// The other reading ([`spaced_search_text`], spoken), where there is one.
    pub spaced: Option<Box<str>>,
    /// The words of the other reading, the spoken "and" left out.
    pub spaced_tokens: Vec<Box<str>>,
}

/// A track as the ranking reads it. POSITIONAL on purpose: field 0 is the title, 1 the artist,
/// 2 the album, 3 the genre; the rank is field-major and must know which field matched.
#[derive(Debug)]
pub(crate) struct Document {
    reads: [Option<Arc<Read>>; 4],
    /// None of the four fields has another reading.
    plain: bool,
}

const NO_TOKENS: &[Box<str>] = &[];

impl Document {
    pub fn field(&self, i: usize) -> Option<&str> {
        self.reads[i].as_ref().and_then(|r| r.field.as_deref())
    }

    pub fn tokens(&self, i: usize) -> &[Box<str>] {
        self.reads[i].as_ref().map_or(NO_TOKENS, |r| &r.tokens)
    }

    pub fn spaced(&self, i: usize) -> Option<&str> {
        if self.plain {
            return None;
        }
        self.reads[i].as_ref().and_then(|r| r.spaced.as_deref())
    }

    pub fn spaced_tokens(&self, i: usize) -> &[Box<str>] {
        if self.plain {
            return NO_TOKENS;
        }
        self.reads[i]
            .as_ref()
            .map_or(NO_TOKENS, |r| &r.spaced_tokens)
    }
}

/// The library as search reads it.
#[derive(Debug, Default)]
pub struct SearchIndex {
    pub(crate) songs: Vec<SearchTrack>,
    pub(crate) documents: Vec<Document>,
    /// Position of each id; a repeated id answers with its last track, as `associateById` does.
    pub(crate) by_id: HashMap<String, usize>,
}

impl SearchIndex {
    /// `SearchIndex.build(songs)`.
    pub fn build(songs: Vec<SearchTrack>) -> SearchIndex {
        let mut read: HashMap<String, Arc<Read>> = HashMap::new();
        let mut read_value = |value: Option<&String>| -> Option<Arc<Read>> {
            let raw = value?;
            if let Some(r) = read.get(raw.as_str()) {
                return Some(Arc::clone(r));
            }
            let field = Some(normalize_search_text(raw)).filter(|f| !f.is_empty());
            let spaced = spaced_search_text(Some(raw), field.as_deref(), true);
            // The words of the spaced reading leave the spoken "and" out: it is found as part of
            // the phrase, and as a word of its own it made every name with an ampersand a match
            // for a query that only begins "an…".
            let words = spaced_search_text(Some(raw), field.as_deref(), false);
            let r = Arc::new(Read {
                tokens: field
                    .as_deref()
                    .map(|f| search_tokens(f).into_iter().map(Box::from).collect())
                    .unwrap_or_default(),
                spaced_tokens: words
                    .as_deref()
                    .map(|w| search_tokens(w).into_iter().map(Box::from).collect())
                    .unwrap_or_default(),
                field: field.map(String::into_boxed_str),
                spaced: spaced.map(String::into_boxed_str),
            });
            read.insert(raw.clone(), Arc::clone(&r));
            Some(r)
        };
        let documents = songs
            .iter()
            .map(|track| {
                let reads = [
                    read_value(track.title.as_ref()),
                    read_value(track.artist.as_ref()),
                    read_value(track.album.as_ref()),
                    read_value(track.genre.as_ref()),
                ];
                let plain = reads
                    .iter()
                    .all(|r| r.as_ref().is_none_or(|r| r.spaced.is_none()));
                Document { reads, plain }
            })
            .collect();
        let mut by_id = HashMap::with_capacity(songs.len());
        for (i, t) in songs.iter().enumerate() {
            by_id.insert(t.id.clone(), i);
        }
        SearchIndex {
            songs,
            documents,
            by_id,
        }
    }

    /// The tracks, in the library's order: results are positions in it.
    pub fn songs(&self) -> &[SearchTrack] {
        &self.songs
    }

    /// The position of the track with `id` (its last, for a repeated id).
    pub fn position(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }
}
