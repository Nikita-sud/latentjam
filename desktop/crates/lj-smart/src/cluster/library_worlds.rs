// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A region of the library with something to call it (port of the value types of
//! `LibraryWorlds.kt`: `LibraryWorld`, `LibraryWorldNameSource`, `LibraryWorldContent`,
//! `LibraryWorldSemanticTitle`, lines 1-163). `LibraryWorlds.discover` and the naming passes are
//! not ported.

use crate::kt::strings::{equals_ignore_case, lowercase, trim};
use crate::text::genres;
use crate::TrackDescriptor;

/// Which member fact produced [`LibraryWorld::name`] (`LibraryWorldNameSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldNameSource {
    Genre,
    Artist,
    Semantic,
    Generic,
    /// The listener's own playlist that contains most of the region.
    Playlist,
    /// An album (one artist's release) holding most of it.
    Album,
    /// A shared first-release decade.
    Decade,
    /// Two styles jointly describing at least two thirds of the region.
    GenreBlend,
    /// The two largest followings, joined with "+" and marked as a mix.
    MajorFamilies,
    /// One style followed by at least half of the region.
    LeadingStyle,
}

impl LibraryWorldNameSource {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldNameSource::Genre => "GENRE",
            LibraryWorldNameSource::Artist => "ARTIST",
            LibraryWorldNameSource::Semantic => "SEMANTIC",
            LibraryWorldNameSource::Generic => "GENERIC",
            LibraryWorldNameSource::Playlist => "PLAYLIST",
            LibraryWorldNameSource::Album => "ALBUM",
            LibraryWorldNameSource::Decade => "DECADE",
            LibraryWorldNameSource::GenreBlend => "GENRE_BLEND",
            LibraryWorldNameSource::MajorFamilies => "MAJOR_FAMILIES",
            LibraryWorldNameSource::LeadingStyle => "LEADING_STYLE",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldNameSource> {
        use LibraryWorldNameSource as S;
        [
            S::Genre,
            S::Artist,
            S::Semantic,
            S::Generic,
            S::Playlist,
            S::Album,
            S::Decade,
            S::GenreBlend,
            S::MajorFamilies,
            S::LeadingStyle,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

/// Mutually exclusive content route that keeps non-music out of ordinary mixes
/// (`LibraryWorldContent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldContent {
    Music,
    Spoken,
    SoundEffects,
    Novelty,
    Unknown,
}

impl LibraryWorldContent {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldContent::Music => "MUSIC",
            LibraryWorldContent::Spoken => "SPOKEN",
            LibraryWorldContent::SoundEffects => "SOUND_EFFECTS",
            LibraryWorldContent::Novelty => "NOVELTY",
            LibraryWorldContent::Unknown => "UNKNOWN",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldContent> {
        use LibraryWorldContent as C;
        [C::Music, C::Spoken, C::SoundEffects, C::Novelty, C::Unknown]
            .into_iter()
            .find(|c| c.name() == name)
    }
}

/// Stable presentation key for semantic names; the app localises it (`LibraryWorldSemanticTitle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldSemanticTitle {
    MemeViralAudio,
    SoundEffects,
    SpokenAudio,
    Instrumental,
}

impl LibraryWorldSemanticTitle {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldSemanticTitle::MemeViralAudio => "MEME_VIRAL_AUDIO",
            LibraryWorldSemanticTitle::SoundEffects => "SOUND_EFFECTS",
            LibraryWorldSemanticTitle::SpokenAudio => "SPOKEN_AUDIO",
            LibraryWorldSemanticTitle::Instrumental => "INSTRUMENTAL",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldSemanticTitle> {
        use LibraryWorldSemanticTitle as T;
        [
            T::MemeViralAudio,
            T::SoundEffects,
            T::SpokenAudio,
            T::Instrumental,
        ]
        .into_iter()
        .find(|t| t.name() == name)
    }
}

/// A region of the library, with something to call it (`LibraryWorld`). Members are ordered by
/// centrality, the nearest member supporting the name first; a world always has one.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryWorld {
    pub name: String,
    pub tracks: Vec<TrackDescriptor>,
    pub name_source: LibraryWorldNameSource,
    pub content: LibraryWorldContent,
    pub semantic_title: Option<LibraryWorldSemanticTitle>,
    /// The style families the name claims (`blendFamilies`), first-seen order.
    pub blend_families: Vec<String>,
}

impl LibraryWorld {
    /// `LibraryWorld(name, tracks)` with the Kotlin defaults (`GENRE`, `UNKNOWN`, no semantic
    /// title, no families).
    ///
    /// # Panics
    /// When `tracks` is empty ("A world with no tracks is not a world").
    pub fn new(name: impl Into<String>, tracks: Vec<TrackDescriptor>) -> LibraryWorld {
        assert!(!tracks.is_empty(), "A world with no tracks is not a world");
        LibraryWorld {
            name: name.into(),
            tracks,
            name_source: LibraryWorldNameSource::Genre,
            content: LibraryWorldContent::Unknown,
            semantic_title: None,
            blend_families: Vec::new(),
        }
    }

    /// The same world named from another fact.
    pub fn with_source(mut self, source: LibraryWorldNameSource) -> LibraryWorld {
        self.name_source = source;
        self
    }

    /// The same world on another content route.
    pub fn with_content(mut self, content: LibraryWorldContent) -> LibraryWorld {
        self.content = content;
        self
    }

    /// The same world with a semantic title.
    pub fn with_semantic_title(mut self, title: LibraryWorldSemanticTitle) -> LibraryWorld {
        self.semantic_title = Some(title);
        self
    }

    /// The most central admitted track: the card's cover and SMART's seed (`representative`).
    pub fn representative(&self) -> &TrackDescriptor {
        &self.tracks[0]
    }

    /// `supportsName`: whether `track` can stand in for the medoid as a fresher cover without
    /// contradicting the name.
    pub fn supports_name(&self, track: &TrackDescriptor) -> bool {
        let representative = self.representative();
        let base = match self.name_source {
            LibraryWorldNameSource::Genre => {
                let own = genres::name_families(representative.genre.as_deref());
                let same_genre = genres::name_families(track.genre.as_deref())
                    .iter()
                    .any(|f| own.contains(f));
                let representative_decade = world_decade(representative);
                let name_claims_decade = representative_decade.is_some_and(|d| {
                    self.name.ends_with(&format!("{d}s")) && self.disambiguation_suffix().is_none()
                });
                same_genre && (!name_claims_decade || world_decade(track) == representative_decade)
            }
            LibraryWorldNameSource::Artist => {
                let key = world_artist_key(track);
                key.is_some() && key == world_artist_key(representative)
            }
            LibraryWorldNameSource::GenreBlend
            | LibraryWorldNameSource::MajorFamilies
            | LibraryWorldNameSource::LeadingStyle => genres::name_families(track.genre.as_deref())
                .iter()
                .any(|f| self.blend_families.contains(f)),
            LibraryWorldNameSource::Decade => {
                let decade = world_decade(track);
                decade.is_some() && decade == world_decade(representative)
            }
            LibraryWorldNameSource::Semantic
            | LibraryWorldNameSource::Generic
            | LibraryWorldNameSource::Playlist
            | LibraryWorldNameSource::Album => true,
        };
        base && self.supports_disambiguation_qualifier(track)
    }

    /// `disambiguationSuffix`: the subgenre or artist qualifier the naming appended after " • ",
    /// or `None` for an undisambiguated title.
    pub fn disambiguation_suffix(&self) -> Option<&str> {
        if matches!(
            self.name_source,
            LibraryWorldNameSource::Generic
                | LibraryWorldNameSource::Playlist
                | LibraryWorldNameSource::Album
        ) || !self.name.contains(" \u{2022} ")
        {
            return None;
        }
        let at = self.name.rfind(" \u{2022} ")?;
        let suffix = &self.name[at + " \u{2022} ".len()..];
        if suffix == "Mix" {
            return None;
        }
        let representative = self.representative();
        if self.name_source == LibraryWorldNameSource::Genre {
            if let Some(d) = world_decade(representative) {
                if suffix == format!("{d}s") {
                    return None;
                }
            }
        }
        if genres::raw_set(representative.genre.as_deref())
            .iter()
            .any(|g| equals_ignore_case(g, &self.name))
        {
            return None;
        }
        Some(suffix)
    }

    fn supports_disambiguation_qualifier(&self, track: &TrackDescriptor) -> bool {
        let Some(suffix) = self.disambiguation_suffix() else {
            return true;
        };
        let suffix_lower = lowercase(suffix);
        let representative = self.representative();
        if genres::raw_set(representative.genre.as_deref()).contains(&suffix_lower) {
            return genres::raw_set(track.genre.as_deref()).contains(&suffix_lower);
        }
        if world_artist_key(representative).is_some()
            && representative
                .artist
                .as_deref()
                .is_some_and(|a| equals_ignore_case(trim(a), suffix))
        {
            return world_artist_key(track) == world_artist_key(representative);
        }
        true
    }
}

/// `TrackDescriptor.worldDecade`: the first-release year, else the edition's, as a decade.
fn world_decade(track: &TrackDescriptor) -> Option<i32> {
    let valid = |y: Option<i32>| y.filter(|y| (1900..=2099).contains(y));
    valid(track.original_year)
        .or_else(|| valid(track.year))
        .map(|y| y / 10 * 10)
}

/// `TrackDescriptor.worldArtistKey`: the lower-cased display credit, unless it names nobody.
fn world_artist_key(track: &TrackDescriptor) -> Option<String> {
    let key = lowercase(trim(track.artist.as_deref()?));
    match key.as_str() {
        "" | "unknown" | "<unknown>" | "various artists" => None,
        _ => Some(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(
        id: &str,
        genre: Option<&str>,
        artist: Option<&str>,
        year: Option<i32>,
    ) -> TrackDescriptor {
        TrackDescriptor {
            genre: genre.map(str::to_string),
            artist: artist.map(str::to_string),
            year,
            ..TrackDescriptor::new(id)
        }
    }

    #[test]
    fn a_genre_world_takes_covers_of_its_own_family_only() {
        let world = LibraryWorld::new("Rock", vec![track("r", Some("Rock"), None, None)]);
        assert!(world.supports_name(&track("c", Some("Rock"), None, None)));
        assert!(!world.supports_name(&track("j", Some("Jazz"), None, None)));
        assert!(!world.supports_name(&track("u", None, None, None)));
    }

    #[test]
    fn a_decade_in_the_name_binds_the_cover_to_it() {
        let world = LibraryWorld::new(
            "Rock \u{2022} 1990s",
            vec![track("r", Some("Rock"), None, Some(1994))],
        );
        assert_eq!(world.disambiguation_suffix(), None);
        assert!(world.supports_name(&track("a", Some("Rock"), None, Some(1999))));
        assert!(!world.supports_name(&track("b", Some("Rock"), None, Some(2004))));
    }

    #[test]
    fn an_artist_qualifier_binds_the_cover_to_that_artist() {
        let world = LibraryWorld::new(
            "Rock \u{2022} Muse",
            vec![track("r", Some("Rock"), Some("Muse"), None)],
        );
        assert_eq!(world.disambiguation_suffix(), Some("Muse"));
        assert!(world.supports_name(&track("a", Some("Rock"), Some(" muse "), None)));
        assert!(!world.supports_name(&track("b", Some("Rock"), Some("Queen"), None)));
    }

    #[test]
    fn an_artist_world_needs_a_named_artist() {
        let world = LibraryWorld::new("Muse", vec![track("r", None, Some("Muse"), None)])
            .with_source(LibraryWorldNameSource::Artist);
        assert!(world.supports_name(&track("a", None, Some("MUSE"), None)));
        assert!(!world.supports_name(&track("b", None, Some("Various Artists"), None)));
    }

    #[test]
    fn generic_playlist_and_album_names_take_any_cover() {
        for source in [
            LibraryWorldNameSource::Generic,
            LibraryWorldNameSource::Playlist,
            LibraryWorldNameSource::Album,
            LibraryWorldNameSource::Semantic,
        ] {
            let world =
                LibraryWorld::new("x \u{2022} y", vec![track("r", Some("Rock"), None, None)])
                    .with_source(source);
            assert!(
                world.supports_name(&track("j", Some("Jazz"), None, None)),
                "{source:?}"
            );
        }
    }

    #[test]
    fn a_blend_takes_either_family() {
        let mut world = LibraryWorld::new(
            "Rock + Pop \u{2022} Mix",
            vec![track("r", Some("Rock"), None, None)],
        )
        .with_source(LibraryWorldNameSource::GenreBlend);
        world.blend_families = vec!["rock".into(), "pop".into()];
        assert!(world.supports_name(&track("p", Some("Pop"), None, None)));
        assert!(!world.supports_name(&track("j", Some("Jazz"), None, None)));
    }

    #[test]
    fn names_round_trip() {
        for s in ["GENRE", "MAJOR_FAMILIES", "LEADING_STYLE"] {
            assert_eq!(
                LibraryWorldNameSource::from_name(s).map(|x| x.name()),
                Some(s)
            );
        }
        assert_eq!(
            LibraryWorldContent::from_name("SOUND_EFFECTS").map(|x| x.name()),
            Some("SOUND_EFFECTS")
        );
        assert_eq!(
            LibraryWorldSemanticTitle::from_name("SPOKEN_AUDIO").map(|x| x.name()),
            Some("SPOKEN_AUDIO")
        );
    }
}
