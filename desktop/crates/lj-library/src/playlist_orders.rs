// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistSortOrders.kt

//! How each playlist's page and Favorites order their tracks. A view of the stored order only: a
//! playlist keeps its own order whatever its page shows. The
//! desktop's backups carry it; the phone's (0.9.9) do not.

use std::collections::{BTreeMap, HashSet};

use crate::playlist_sorting::PlaylistSort;
use crate::song_sorting::SongSortDirection;

/// The field and which way it runs.
pub type Order = (PlaylistSort, SongSortDirection);

const DEFAULT_PLAYLIST: Order = (PlaylistSort::Custom, SongSortDirection::Ascending);
/// The newest heart on top.
const DEFAULT_FAVORITES: Order = (PlaylistSort::Recent, SongSortDirection::Descending);

const PREFIX: &str = "LJPS1|";
const MAX_ENTRIES: usize = 10_000;
const MAX_CHARS: usize = 1_000_000;

/// The orders Favorites offer: hearts have no order of their own but when each was given.
pub fn favorites_sorts() -> impl Iterator<Item = PlaylistSort> {
    (PlaylistSort::ALL.into_iter()).filter(|s| *s != PlaylistSort::Custom)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistSortOrders {
    favorites: Order,
    /// Playlist id to its order; a playlist in Custom order has no entry.
    playlists: BTreeMap<String, Order>,
}

impl Default for PlaylistSortOrders {
    fn default() -> Self {
        PlaylistSortOrders {
            favorites: DEFAULT_FAVORITES,
            playlists: BTreeMap::new(),
        }
    }
}

impl PlaylistSortOrders {
    pub fn favorites(&self) -> Order {
        self.favorites
    }

    pub fn playlist(&self, id: &str) -> Order {
        self.playlists.get(id).copied().unwrap_or(DEFAULT_PLAYLIST)
    }

    pub fn set_playlist(&mut self, id: &str, order: Order) {
        let order = normalized(order);
        if order == DEFAULT_PLAYLIST {
            self.playlists.remove(id);
        } else {
            self.playlists.insert(id.to_string(), order);
        }
    }

    /// Ignores Custom order, which Favorites do not offer.
    pub fn set_favorites(&mut self, order: Order) {
        if order.0 != PlaylistSort::Custom {
            self.favorites = order;
        }
    }

    /// Forgets the playlists that are not among `ids` (the store's whole list); whether there
    /// was one.
    pub fn retain<'a>(&mut self, ids: impl Iterator<Item = &'a str>) -> bool {
        if self.playlists.is_empty() {
            return false;
        }
        let live: HashSet<&str> = ids.collect();
        let before = self.playlists.len();
        self.playlists.retain(|id, _| live.contains(id.as_str()));
        self.playlists.len() != before
    }

    /// These with the orders of `file` for the playlists, and Favorites, left as they come here (a
    /// merge).
    pub fn merged(&self, file: &PlaylistSortOrders) -> PlaylistSortOrders {
        let mut playlists = file.playlists.clone();
        playlists.extend(self.playlists.clone());
        let favorites = match self.favorites {
            DEFAULT_FAVORITES => file.favorites,
            own => own,
        };
        PlaylistSortOrders {
            favorites,
            playlists,
        }
    }

    /// These with each playlist called what `id_of` calls it.
    pub fn renamed(self, id_of: impl Fn(&str) -> String) -> PlaylistSortOrders {
        PlaylistSortOrders {
            favorites: self.favorites,
            playlists: (self.playlists.into_iter())
                .map(|(id, order)| (id_of(&id), order))
                .collect(),
        }
    }

    /// [`encode`](Self::encode) with as many playlists as fit in `max` bytes.
    pub fn encode_within(&self, max: usize) -> String {
        self.write(max)
    }

    /// `LJPS1|<favorites>|`, then `<length>:<id>=<field>:<direction>;` per playlist, the length
    /// in UTF-16 units: the phone's stored form.
    pub fn encode(&self) -> String {
        self.write(usize::MAX)
    }

    fn write(&self, max: usize) -> String {
        let mut out = format!("{PREFIX}{}|", encode_order(self.favorites));
        for (id, order) in &self.playlists {
            let length = id.encode_utf16().count();
            let entry = format!("{length}:{id}={};", encode_order(*order));
            if out.len() + entry.len() > max {
                break;
            }
            out.push_str(&entry);
        }
        out
    }

    /// A damaged value reads as the defaults; a field this version does not know drops just
    /// that page back to its default.
    pub fn decode(value: &str) -> PlaylistSortOrders {
        Self::read(value).unwrap_or_default()
    }

    /// As [`decode`](Self::decode); `None` for a damaged value.
    pub fn read(value: &str) -> Option<PlaylistSortOrders> {
        if value.len() > MAX_CHARS {
            return None;
        }
        let (favorites, mut rest) = value.strip_prefix(PREFIX)?.split_once('|')?;
        let favorites = decode_order(favorites)
            .filter(|o| o.0 != PlaylistSort::Custom)
            .unwrap_or(DEFAULT_FAVORITES);
        let mut playlists = BTreeMap::new();
        let mut entries = 0;
        while !rest.is_empty() {
            let (length, after) = rest.split_once(':')?;
            let (id, after) = split_units(after, length.parse().ok()?)?;
            let (order, after) = after.strip_prefix('=')?.split_once(';')?;
            rest = after;
            entries += 1;
            if entries > MAX_ENTRIES {
                return None;
            }
            let order = decode_order(order).map_or(DEFAULT_PLAYLIST, normalized);
            if !id.is_empty() && order != DEFAULT_PLAYLIST {
                playlists.insert(id.to_string(), order);
            }
        }
        Some(PlaylistSortOrders {
            favorites,
            playlists,
        })
    }
}

/// `text` cut after `units` UTF-16 units; `None` when that is past its end or inside a letter.
fn split_units(text: &str, units: usize) -> Option<(&str, &str)> {
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        if seen == units {
            return Some(text.split_at(at));
        }
        seen += c.len_utf16();
    }
    (seen == units).then_some((text, ""))
}

/// Custom order runs one way.
fn normalized(order: Order) -> Order {
    if order.0.has_direction() {
        order
    } else {
        (order.0, order.0.default_direction())
    }
}

/// The phone's lowercase name of the field.
pub fn sort_name(sort: PlaylistSort) -> &'static str {
    match sort {
        PlaylistSort::Custom => "custom",
        PlaylistSort::Recent => "recent",
        PlaylistSort::Title => "title",
        PlaylistSort::Artist => "artist",
        PlaylistSort::Album => "album",
        PlaylistSort::Duration => "duration",
        PlaylistSort::Plays => "plays",
    }
}

pub fn sort_of(name: &str) -> Option<PlaylistSort> {
    (PlaylistSort::ALL.into_iter()).find(|s| sort_name(*s) == name)
}

fn encode_order((sort, direction): Order) -> String {
    let direction = match direction {
        SongSortDirection::Ascending => "ascending",
        SongSortDirection::Descending => "descending",
    };
    format!("{}:{direction}", sort_name(sort))
}

/// A known field with a direction that cannot be read takes its own natural one.
fn decode_order(value: &str) -> Option<Order> {
    let mut fields = value.split(':');
    let sort = sort_of(fields.next()?)?;
    let direction = match fields.next() {
        Some("ascending") => SongSortDirection::Ascending,
        Some("descending") => SongSortDirection::Descending,
        _ => sort.default_direction(),
    };
    fields.next().is_none().then_some((sort, direction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use SongSortDirection::{Ascending as Asc, Descending as Desc};

    #[test]
    fn each_page_has_its_own_order_and_favorites_start_newest_first() {
        let mut o = PlaylistSortOrders::default();
        assert_eq!(o.favorites(), (PlaylistSort::Recent, Desc));
        assert_eq!(o.playlist("a"), (PlaylistSort::Custom, Asc));
        o.set_playlist("a", (PlaylistSort::Title, Desc));
        assert_eq!(o.playlist("a"), (PlaylistSort::Title, Desc));
        assert_eq!(o.playlist("b"), (PlaylistSort::Custom, Asc));
        o.set_favorites((PlaylistSort::Custom, Asc));
        assert_eq!(o.favorites(), (PlaylistSort::Recent, Desc));
        // Back to Custom leaves nothing stored.
        o.set_playlist("a", (PlaylistSort::Custom, Desc));
        assert_eq!(o, PlaylistSortOrders::default());
    }

    #[test]
    fn the_stored_form_is_the_phones_and_comes_back() {
        let mut o = PlaylistSortOrders::default();
        o.set_favorites((PlaylistSort::Plays, Desc));
        // Any id: the form's own signs, letters of two UTF-16 units.
        o.set_playlist("p=1;|:", (PlaylistSort::Title, Asc));
        o.set_playlist("\u{1f3b5}x", (PlaylistSort::Album, Desc));
        let text = o.encode();
        assert_eq!(
            text,
            "LJPS1|plays:descending|6:p=1;|:=title:ascending;3:\u{1f3b5}x=album:descending;"
        );
        assert_eq!(PlaylistSortOrders::decode(&text), o);
        assert!(o.retain(["\u{1f3b5}x"].into_iter()));
        assert!(!o.retain(["\u{1f3b5}x"].into_iter()));
        assert_eq!(o.playlist("p=1;|:"), DEFAULT_PLAYLIST);
    }

    #[test]
    fn a_damaged_value_is_the_defaults_and_an_unknown_field_only_its_page() {
        let none = PlaylistSortOrders::default();
        for bad in [
            "",
            "LJPS2|recent:descending|",
            "LJPS1|recent:descending",
            "LJPS1|recent:descending|x:a=title:ascending;",
            "LJPS1|recent:descending|9:a=title:ascending;",
            "LJPS1|recent:descending|1:a-title:ascending;",
            "LJPS1|recent:descending|1:a=title:ascending",
            // The length ends inside a letter.
            "LJPS1|recent:descending|1:\u{1f3b5}=title:ascending;",
        ] {
            assert_eq!(PlaylistSortOrders::decode(bad), none, "{bad}");
        }
        let o = PlaylistSortOrders::decode(
            "LJPS1|custom:ascending|1:a=mood:ascending;1:b=plays:?;1:c=title:ascending;",
        );
        assert_eq!(o.favorites(), DEFAULT_FAVORITES);
        assert_eq!(o.playlist("a"), DEFAULT_PLAYLIST);
        assert_eq!(o.playlist("b"), (PlaylistSort::Plays, Desc));
        assert_eq!(o.playlist("c"), (PlaylistSort::Title, Asc));
    }
}
