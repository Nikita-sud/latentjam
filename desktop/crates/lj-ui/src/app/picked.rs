// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The selection as songs. On a page of tracks a row is a song; on Albums, Artists, Genres and in
//! Folders it is a whole group, and what acts on the selection acts on all songs of its rows.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use lj_player::{QueueSource, QueueSourceKind};

use super::library::{self, Item, Sections};
use super::{Act, App, Page};
use crate::strings as s;
use crate::ui::menu::Entry;
use crate::ui::selection::Step;
use crate::views::{Grid, GridItem};

/// The rows selected on a page, by what they are.
pub(super) struct Picked {
    rows: HashSet<String>,
    anchor: Option<String>,
    cursor: Option<String>,
}

impl App {
    /// The page that row `n` opens, when the row is a group and not a song.
    pub(super) fn group_at(&self, n: usize) -> Option<Page> {
        let i = match self.list.sections.row(n)? {
            Item::Folder(i) => return Some(Page::Folder(self.folder_at(*i)?.key.clone())),
            Item::Row(_, i) => *i,
            _ => return None,
        };
        match self.page {
            Page::Albums => Some(Page::Album(self.lib.catalog.albums.get(i)?.key.clone())),
            Page::Artists => Some(Page::Artist(self.lib.artist_tag(i))),
            Page::Genres => Some(Page::Genre(self.lib.genre_tag(i))),
            _ => None,
        }
    }

    /// Where row `n` is among the page's songs, when it is one.
    pub(super) fn song_place(&self, n: usize) -> Option<usize> {
        if !self.page.is_track_list() {
            return None;
        }
        n.checked_sub(self.list.sections.folders)
    }

    /// The one group selected, when nothing else is.
    pub(super) fn only_group(&self) -> Option<Page> {
        let mut rows = self.list.sel.rows();
        let first = rows.next()?;
        match rows.next() {
            Some(_) => None,
            None => self.group_at(first),
        }
    }

    /// Whether the selection's bar takes the header: several rows, or a group.
    pub fn picking(&self) -> bool {
        self.list.sel.len() > 1 || self.only_group().is_some()
    }

    /// The songs of an album's, an artist's or a genre's page, as the page lists them.
    pub(super) fn group_sections(&self, page: &Page) -> Option<Sections<usize>> {
        let lib = &self.lib;
        match page {
            Page::Album(key) => {
                let album = &lib.catalog.albums[*lib.album_index.get(key)?];
                let songs = lj_library::catalog::in_album_order(&album.tracks);
                Some(Sections::from_groups(vec![(
                    String::new(),
                    lib.indices(&songs),
                )]))
            }
            Page::Artist(tag) => {
                let (by, dir) = self.artist_album_sort();
                let tracks = &lib.catalog.artists[lib.artist_at(tag.as_deref())?].tracks;
                Some(library::artist_sections(lib, tracks, by, dir))
            }
            // By title, as the phone lists a genre.
            Page::Genre(tag) => Some(library::title_sections(
                lib,
                &lib.catalog.genres[lib.genre_at(tag.as_deref())?].tracks,
            )),
            _ => None,
        }
    }

    /// Every song of the selected rows once, in the page's order.
    pub(super) fn selected_songs(&mut self) -> Arc<[usize]> {
        let revision = self.list.sel.revision();
        if self.list.picked.0 != revision {
            let rows: Vec<usize> = self.list.sel.rows().collect();
            let mut seen = HashSet::new();
            let mut songs = Vec::new();
            for n in rows {
                match self.group_at(n) {
                    Some(Page::Folder(key)) => {
                        let of = self.folder_songs(Some(&key));
                        songs.extend(of.iter().copied().filter(|&i| seen.insert(i)));
                    }
                    Some(page) => {
                        let of = self.group_sections(&page).unwrap_or_default();
                        songs.extend(of.values().copied().filter(|&i| seen.insert(i)));
                    }
                    None => {
                        if let Some(Item::Row(_, i)) = self.list.sections.row(n) {
                            if seen.insert(*i) {
                                songs.push(*i);
                            }
                        }
                    }
                }
            }
            self.list.picked = (revision, songs.into());
        }
        self.list.picked.1.clone()
    }

    /// "3 albums \u{2022} 36 tracks"; "5 tracks" for songs, and where there is no room for more.
    pub fn picked_words(&self) -> String {
        let tracks = s::tracks(self.list.picked.1.len());
        let n = self.list.sel.len();
        let groups = match self.page {
            _ if self.frame().mode == crate::ui::layout::Mode::Narrow => return tracks,
            Page::Albums => s::albums(n),
            Page::Artists => s::artists(n),
            Page::Genres => s::genres(n),
            _ => match self.folders_picked() {
                0 => return tracks,
                n => s::folders_count(n),
            },
        };
        format!("{groups} \u{2022} {tracks}")
    }

    fn folders_picked(&self) -> usize {
        let folders = self.list.sections.folders;
        (self.list.sel.rows()).take_while(|n| *n < folders).count()
    }

    /// Where a queue of `songs` started on this page comes from: for the selection's songs the
    /// one group selected, or the page the groups were chosen on; else the page.
    pub(super) fn source_of(&mut self, songs: &Arc<[usize]>) -> Option<QueueSource> {
        if !Arc::ptr_eq(songs, &self.list.picked.1) || !self.picking() {
            return self.page_source();
        }
        // Groups chosen together are a list of no lasting identity.
        let named = |words: &str| Some(QueueSource::named(QueueSourceKind::Collection, words));
        match (self.only_group(), &self.page) {
            (Some(Page::Folder(key)), _) => self.folder_source(Some(&key)),
            (Some(page), _) => self.source_of_page(&page),
            (None, Page::Artists) => named(s::tab_artists()),
            (None, Page::Genres) => named(s::tab_genres()),
            (None, _) if self.folders_picked() > 0 => self.folder_source(None),
            (None, _) => self.page_source(),
        }
    }

    /// The menu of row `n`, which is selected: of all that is selected.
    pub(super) fn row_menu(&mut self, n: usize) -> Vec<Entry<Act>> {
        let picked = self.selected_songs();
        match (self.only_group(), self.song_place(n)) {
            (Some(group), _) => self.group_row_menu(&group, picked),
            (None, _) if self.list.sel.len() > 1 => self.several_menu(picked),
            (None, Some(at)) => self.track_menu(self.page_songs(), at),
            (None, None) => Vec::new(),
        }
    }

    // ----- a selection outlives a new order of its page -----

    pub(super) fn row_name(&self, n: usize) -> Option<String> {
        match self.group_at(n) {
            Some(Page::Album(key) | Page::Folder(key)) => Some(key),
            Some(Page::Artist(tag) | Page::Genre(tag)) => Some(tag.unwrap_or_default()),
            _ => match self.list.sections.row(n)? {
                Item::Row(_, i) => Some(self.lib.core.get(*i)?.id.0.clone()),
                _ => None,
            },
        }
    }

    /// What the selected rows are: a row's number means another song once the page is laid out
    /// again. `None` when no row is selected and the keyboard is on none.
    pub(super) fn picked_names(&self) -> Option<Picked> {
        let sel = &self.list.sel;
        let name = |n: Option<usize>| self.row_name(n?);
        (!sel.is_empty() || sel.cursor().is_some()).then(|| Picked {
            rows: sel.rows().filter_map(|n| self.row_name(n)).collect(),
            anchor: name(sel.anchor()),
            cursor: name(sel.cursor()),
        })
    }

    /// Selects the rows of `names` again; what is gone from the page is not selected any more.
    pub(super) fn pick_names(&mut self, names: Option<Picked>) {
        let Some(names) = names else {
            return;
        };
        let (mut anchor, mut cursor) = (None, None);
        let mut rows = BTreeSet::new();
        for n in 0..self.list.sections.count() {
            let Some(name) = self.row_name(n) else {
                continue;
            };
            if names.anchor.as_ref() == Some(&name) {
                anchor = Some(n);
            }
            if names.cursor.as_ref() == Some(&name) {
                cursor = Some(n);
            }
            if names.rows.contains(&name) {
                rows.insert(n);
            }
        }
        self.list.sel.put(rows, anchor, cursor);
    }

    // ----- the grid of Albums under the keyboard -----

    /// ← and → on Albums, once a card is chosen (they seek until then): the card to go to.
    pub(super) fn album_key_for(
        &self,
        key: &iced::keyboard::Key,
        mods: iced::keyboard::Modifiers,
    ) -> Option<usize> {
        if self.page != Page::Albums
            || self.page_hidden()
            || self.menu.is_some()
            || self.x.dialog.is_some()
            || self.list.sel.is_empty()
        {
            return None;
        }
        let n = self.list.sel.cursor()?;
        Some(match super::keys::foryou_key(key, mods)? {
            true => (n + 1).min(self.list.sections.count().saturating_sub(1)),
            false => n.saturating_sub(1),
        })
    }

    /// The grid item album `n` of the page is in.
    pub(super) fn grid_item(&self, n: usize) -> Option<usize> {
        (grid_rows(&crate::views::album_grid(self)).iter())
            .find(|(_, first, len)| (*first..first + len).contains(&n))
            .map(|r| r.0)
    }

    /// The card a key goes to from card `n`: up and down in its column, or the last card of a
    /// shorter row.
    pub(super) fn grid_step(&self, n: Option<usize>, step: Step, page: f32) -> Option<usize> {
        let grid = crate::views::album_grid(self);
        let rows = grid_rows(&grid);
        let last = rows.last().map(|(_, first, len)| first + len - 1)?;
        let Some(n) = n else {
            return Some(if step == Step::End { last } else { 0 });
        };
        let at = rows.iter().position(|(_, first, len)| n < first + len)?;
        let column = n - rows[at].1;
        // Whole rows on screen, less one so that the last one seen stays in view.
        let item = rows[at].0;
        let card = grid.offsets.end(item) - grid.offsets.start(item);
        let many = ((page / card.max(1.0)) as usize).saturating_sub(1).max(1);
        let to = match step {
            Step::Home => return Some(0),
            Step::End => return Some(last),
            Step::Up => at.checked_sub(1),
            Step::Down => Some(at + 1),
            Step::PageUp => Some(at.saturating_sub(many)),
            Step::PageDown => Some((at + many).min(rows.len() - 1)),
        };
        Some(match to.and_then(|r| rows.get(r)) {
            Some((_, first, len)) => first + column.min(len - 1),
            None => n,
        })
    }
}

/// The grid's rows of cards: the item each is, its first album's place, how many it has.
fn grid_rows(grid: &Grid) -> Vec<(usize, usize, usize)> {
    let mut first = 0;
    let mut rows = Vec::new();
    for (item, it) in grid.items.iter().enumerate() {
        if let GridItem::Row(albums) = it {
            rows.push((item, first, albums.len()));
            first += albums.len();
        }
    }
    rows
}
