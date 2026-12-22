// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the queue was started from (port of QueueSource.kt): the player's "Playing from" line, and
//! the parent its listens carry in the history. The phone's own texts, byte for byte: statistics,
//! SMART's habits and a backup read on the other device know a collection by them.

/// The place a queue was started from (`QueueSourceKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueSourceKind {
    /// A playlist of the listener's (`reference` is its id), or a list with no lasting identity.
    Collection,
    /// The whole library.
    Tracks,
    Search,
    Map,
    ForYou,
    /// An album, artist, genre, folder or automatic playlist, by its route.
    LibraryGroup,
}

impl QueueSourceKind {
    pub const ALL: [QueueSourceKind; 6] = [
        QueueSourceKind::Collection,
        QueueSourceKind::Tracks,
        QueueSourceKind::Search,
        QueueSourceKind::Map,
        QueueSourceKind::ForYou,
        QueueSourceKind::LibraryGroup,
    ];

    /// The Kotlin enum constant's name, as a saved queue holds it.
    pub fn name(self) -> &'static str {
        match self {
            QueueSourceKind::Collection => "COLLECTION",
            QueueSourceKind::Tracks => "TRACKS",
            QueueSourceKind::Search => "SEARCH",
            QueueSourceKind::Map => "MAP",
            QueueSourceKind::ForYou => "FOR_YOU",
            QueueSourceKind::LibraryGroup => "LIBRARY_GROUP",
        }
    }

    /// `None` for a kind of another version.
    pub fn from_name(name: &str) -> Option<QueueSourceKind> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// `QueueSource`: `name` is the title or the search query, when the place has one of its own;
/// `reference` finds the place again (a playlist's id, a library group's route).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueSource {
    pub kind: QueueSourceKind,
    pub name: Option<String>,
    pub reference: Option<String>,
}

impl QueueSource {
    /// A place with no name of its own: the library, the Map, For You.
    pub fn of(kind: QueueSourceKind) -> QueueSource {
        QueueSource {
            kind,
            name: None,
            reference: None,
        }
    }

    pub fn named(kind: QueueSourceKind, name: impl Into<String>) -> QueueSource {
        QueueSource {
            name: Some(name.into()),
            ..QueueSource::of(kind)
        }
    }

    /// The listener's playlist `id`.
    pub fn playlist(id: &str, name: impl Into<String>) -> QueueSource {
        QueueSource {
            reference: Some(id.to_owned()),
            ..QueueSource::named(QueueSourceKind::Collection, name)
        }
    }

    fn group(route: String, name: impl Into<String>) -> QueueSource {
        QueueSource {
            reference: Some(route),
            ..QueueSource::named(QueueSourceKind::LibraryGroup, name)
        }
    }

    /// The album with this key of the catalog.
    pub fn album(key: &str, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("album:{key}"), name)
    }

    /// The artist `tag` (none: the tracks without one), shown as `name`.
    pub fn artist(tag: Option<&str>, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("artist:{}", tag.unwrap_or("")), name)
    }

    /// As [`artist`](Self::artist), for a genre.
    pub fn genre(tag: Option<&str>, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("genre:{}", tag.unwrap_or("")), name)
    }

    /// The automatic playlist of this kind (`AutoPlaylistKind.name`).
    pub fn auto(kind: &str, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("auto:{kind}"), name)
    }

    /// The folder with this key of the folder tree, with everything below it.
    pub fn folder_tree(key: &str, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("foldertree:{key}"), name)
    }

    /// The folder with this key, its own tracks only: the neighbours of a track picked in it.
    pub fn folder_tracks(key: &str, name: impl Into<String>) -> QueueSource {
        QueueSource::group(format!("foldertracks:{key}"), name)
    }

    /// As it is saved with the queue (`savedName`): with "Remember searches" off a search's words
    /// are not written, here no more than in the recent searches.
    pub fn saved(&self, remember_searches: bool) -> QueueSource {
        let private = self.kind == QueueSourceKind::Search && !remember_searches;
        QueueSource {
            name: self.name.clone().filter(|_| !private),
            ..self.clone()
        }
    }

    /// The history's id of the collection (`parentCollectionId`); `None` for a place with no
    /// lasting identity (the library, a search, a Map region, a mix).
    pub fn parent_collection_id(&self) -> Option<String> {
        if self.kind == QueueSourceKind::ForYou {
            return Some(lj_history::personal::FOR_YOU_PARENT.to_owned());
        }
        let id = self.reference.as_ref().filter(|r| !r.trim().is_empty())?;
        match self.kind {
            QueueSourceKind::Collection => Some(format!("playlist:{id}")),
            QueueSourceKind::LibraryGroup => Some(id.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parents the phone writes (QueueSource.kt:91-105 and the routes of
    /// `CollectionSelection`), letter for letter.
    #[test]
    fn the_parents_are_the_phones() {
        let parent = |s: QueueSource| s.parent_collection_id();
        let is = |s: QueueSource, text: &str| assert_eq!(parent(s).as_deref(), Some(text));
        is(QueueSource::playlist("p-1", "Morning"), "playlist:p-1");
        is(QueueSource::album("a|b", "B"), "album:a|b");
        is(
            QueueSource::artist(Some("Boards"), "Boards"),
            "artist:Boards",
        );
        is(QueueSource::artist(None, "Unknown artist"), "artist:");
        is(QueueSource::genre(None, "Unknown genre"), "genre:");
        is(
            QueueSource::auto("MOST_PLAYED", "Most played"),
            "auto:MOST_PLAYED",
        );
        is(
            QueueSource::folder_tree(":Music/A", "A"),
            "foldertree::Music/A",
        );
        is(
            QueueSource::folder_tracks("sd:Music/A", "A"),
            "foldertracks:sd:Music/A",
        );
        is(
            QueueSource::named(QueueSourceKind::ForYou, "Old favourites"),
            "foryou",
        );
        for none in [
            QueueSource::of(QueueSourceKind::Tracks),
            QueueSource::named(QueueSourceKind::Search, "rain"),
            QueueSource::named(QueueSourceKind::Map, "Dream pop"),
            QueueSource::named(QueueSourceKind::Collection, "A mix"),
            QueueSource::playlist(" ", "No id"),
        ] {
            assert_eq!(parent(none.clone()), None, "{none:?}");
        }
        for kind in QueueSourceKind::ALL {
            assert_eq!(QueueSourceKind::from_name(kind.name()), Some(kind));
        }
    }
}
