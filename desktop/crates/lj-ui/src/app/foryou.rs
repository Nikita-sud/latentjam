// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The For You page: its model, built off the window's thread from the listening history and the
//! library (lj-foryou, the phone's `ForYouBuilder`) when its inputs change, as the phone's App.kt
//! wires it; the offers it records once their cards are on screen (`ForYouTab`); and the starts
//! its cards make (`ForYouPlayback.kt`).
//!
//! When it builds (App.kt's For You effect): only while the page is in view (its page open, the
//! window on screen); coming back to the window is coming into view. A change of the library, the
//! playlists, what SMART must not suggest, "Use SMART" or a Refresh builds it again at once; a new
//! listen, a new day or a new part of the day only the next time the page comes into view, so the
//! page never regroups while it is read. An empty page is built again whenever the history
//! changed. Nothing runs on a timer: the checks are a few comparisons after each message.
//!
//! The library's regions ("worlds") come from the map service, which this page and the Map feed
//! ([`App::sync_map_service`]): a change of the regions found for the loaded library builds the
//! page again while it is in view, as App.kt's effect keyed on `worlds` does; they are used only
//! for the library they were found for and while "Use SMART" is on (`requestedWorlds`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Weak};

use iced::widget::{operation, scrollable};
use iced::{Point, Task};
use lj_foryou::inputs::{
    cooled_discoveries, stats_by_id, FOR_YOU_QUEUED_EXCLUSION, RECENT_EVENTS_FOR_YOU,
};
use lj_foryou::rhythm::{daypart_of, ForYouDaypart};
use lj_foryou::{
    BuildOptions, ForYouCard, ForYouPage, ForYouPlaylist, ForYouSectionKind, ForYouShownHistory,
};
use lj_history::files::{names, FileHistoryStore, LinesFile};
use lj_history::foryou::{ForYouImpression, ForYouImpressions};
use lj_history::LocalTimePoint;
use lj_platform::LocalZone;
use lj_player::{
    Command, QueueSource, QueueSourceKind, ShuffleMode, TrackDescriptor as Row, TrackId,
};
use lj_smart::cluster::regions::PlaylistIdentity;
use lj_smart::cluster::{LibraryWorld, LibraryWorldSemanticTitle};
use lj_smart_service::map_service::AnalysisProgress;
use lj_smart_service::PlannedQueue;

use super::extra::PlRef;
use super::library::Lib;
use super::{Act, App, Message, Page};
use crate::strings as s;
use crate::ui::icons::Icon;
use crate::ui::menu::{Entry, Item};

// ----- geometry: the view lays the page out with these, and the offers are counted with them -----

/// A card's cover (the boards' 148; the phone's 132 dp).
pub const COVER: f32 = 148.0;
/// Around a card's cover and words (its hover area).
pub const CARD_PAD: f32 = 6.0;
/// A card's width, and the gap between two.
pub const CARD_W: f32 = COVER + 2.0 * CARD_PAD;
pub const CARD_GAP: f32 = 2.0;
/// The rows' padding at both ends.
pub const ROW_PAD: f32 = 12.0;
/// A row's cards: cover, 8, title 20, caption 18, padding.
pub const CARDS_H: f32 = CARD_PAD + COVER + 8.0 + 20.0 + 18.0 + CARD_PAD;
/// A section's heading: 16 above, the 16 px line, 6 below.
pub const HEADING_H: f32 = 16.0 + 16.0 + 6.0;
pub const SECTION_H: f32 = HEADING_H + CARDS_H;
/// The hero card: 16 + cover 92 + 16, and 4 under it.
pub const HERO_COVER: f32 = 92.0;
pub const HERO_H: f32 = 16.0 + HERO_COVER + 16.0;
pub const HERO_BLOCK: f32 = HERO_H + 4.0;
/// The hero's widest (the boards' 640).
pub const HERO_MAX: f32 = 640.0;

/// Where section `i` begins in the page's column.
pub fn section_top(has_hero: bool, i: usize) -> f32 {
    (if has_hero { HERO_BLOCK } else { 0.0 }) + i as f32 * SECTION_H
}

/// The width a row of `n` cards takes.
pub fn row_width(n: usize) -> f32 {
    if n == 0 {
        return 0.0;
    }
    2.0 * ROW_PAD + n as f32 * CARD_W + (n - 1) as f32 * CARD_GAP
}

/// The cards of a row of `n` that show some of themselves in a viewport `width` wide scrolled
/// `x` across (`LazyRow`'s visible items).
pub fn cards_in_view(n: usize, x: f32, width: f32) -> std::ops::Range<usize> {
    let step = CARD_W + CARD_GAP;
    let first = ((x - ROW_PAD - CARD_W) / step).floor() + 1.0;
    let first = first.max(0.0) as usize;
    let end = ((x + width - ROW_PAD) / step).ceil().max(0.0) as usize;
    first.min(n)..end.min(n)
}

/// The scrollable of row `i`.
pub fn row_id(i: usize) -> iced::widget::Id {
    iced::widget::Id::from(format!("foryou-row-{i}"))
}

// ----- the model -----

/// A built page and the day it was built for.
#[derive(Debug)]
pub struct Shown {
    pub page: ForYouPage,
    pub day: i64,
}

pub type Journal = ForYouImpressions<LinesFile>;

/// What a build reads besides the history (read on the build's thread).
pub(super) struct Inputs {
    data: PathBuf,
    lib: Arc<Lib>,
    pub(super) excluded: HashSet<String>,
    playlists: Vec<ForYouPlaylist>,
    /// The regions found for this library (`requestedWorlds`): empty while none apply.
    worlds: Arc<[LibraryWorld]>,
    journal: Arc<Journal>,
    zone: LocalZone,
    now: i64,
    /// The mixes' titles in the window's language (looked up here, on the window's thread).
    discovery_mix_label: String,
    semantic_mix_labels: HashMap<LibraryWorldSemanticTitle, String>,
    /// "Include novelty mixes".
    include_novelty_mixes: bool,
}

/// The library's track as the page reads it (the phone's scanned `TrackDescriptor`; its date
/// added is the day it was first seen, as the Tracks page's "Date added").
fn descriptor(t: &lj_core::Track) -> lj_smart::TrackDescriptor {
    let artist = t.credit_line();
    lj_smart::TrackDescriptor {
        title: Some(t.title.clone()),
        artist: (!artist.is_empty()).then_some(artist),
        // One credit is not a list of artists: "X feat. Y" is X's song to the page's rules.
        artists: match t.credit.is_none() && t.artists.len() == 1 {
            true => Vec::new(),
            false => t.artists.clone(),
        },
        album: t.album.clone(),
        album_artist: t.album_artist.clone(),
        genre: t.genre.clone(),
        year: t.year,
        original_year: t.original_year,
        duration_ms: i64::try_from(t.duration_ms).ok(),
        track_number: t.track_number.and_then(|n| i32::try_from(n).ok()),
        disc_number: t.disc_number.and_then(|n| i32::try_from(n).ok()),
        added_at_ms: Some(t.added_ms),
        modified_at_ms: Some(t.mtime_ms),
        ..lj_smart::TrackDescriptor::new(t.id.0.clone())
    }
}

/// Builds the page (App.kt's For You effect, after its keys): the history's stats, its newest
/// listens and first listen; the offers that cooled and what each row showed on prior days.
fn build(i: Inputs) -> Result<Shown, String> {
    let history = lj_history::ListeningHistory::new(FileHistoryStore::in_directory(&i.data));
    let stats = stats_by_id(&history.stats().map_err(|e| e.to_string())?);
    let recent = history
        .recent_listens(RECENT_EVENTS_FOR_YOU)
        .map_err(|e| e.to_string())?;
    let first = history.first_listen_at_ms().map_err(|e| e.to_string())?;
    drop(history);
    let zone = &i.zone;
    let hour_of = |ms: i64| LocalTimePoint::at(ms, zone.offset_ms(ms)).hour_of_day;
    let day_of = |ms: i64| LocalTimePoint::at(ms, zone.offset_ms(ms)).epoch_day;
    let today = day_of(i.now);
    // An optimisation, never a gate: a journal that cannot be read cools and demotes nothing.
    let cooled = i
        .journal
        .last_shown_days(today)
        .map(|last| cooled_discoveries(&last, &stats, today))
        .unwrap_or_default();
    let shown = i
        .journal
        .shown_days_by_section(today)
        .map(|by| ForYouShownHistory::from(&by, &stats, today))
        .unwrap_or_default();
    let library: Vec<lj_smart::TrackDescriptor> = (i.lib.core.iter().zip(&i.lib.tracks))
        .map(|(t, listed)| lj_smart::TrackDescriptor {
            // As the Albums page shows it: a folder shown as an album gives its name.
            album: listed.album.clone(),
            ..descriptor(t)
        })
        .collect();
    let album_keys = lj_library::catalog::album_keys(&i.lib.tracks);
    let worlds = i.worlds.clone();
    let mut o = BuildOptions::new(&hour_of, &day_of);
    o.worlds = &worlds;
    o.excluded = i.excluded;
    o.playlists = i.playlists;
    o.album_keys = Some(album_keys.into_iter().map(|(id, k)| (id.0, k)).collect());
    o.discovery_mix_label = i.discovery_mix_label;
    o.semantic_mix_labels = i.semantic_mix_labels;
    o.include_novelty_mixes = i.include_novelty_mixes;
    o.cooled_discoveries = cooled;
    o.revisit_shown_days = shown.revisit;
    o.daypart_shown_days = shown.daypart;
    o.retired_discoveries = shown.retired;
    o.log_start_ms = first;
    let page = lj_foryou::build(&library, &stats, &recent, i.now, &o);
    Ok(Shown { page, day: today })
}

/// The titles of the mixes of regions named by what they hold (`rememberSemanticMixLabels`,
/// App.kt), here and on the Map: the app's words, not the region's own English name.
pub(super) fn semantic_mix_labels() -> HashMap<LibraryWorldSemanticTitle, String> {
    use LibraryWorldSemanticTitle as T;
    [
        (T::MemeViralAudio, s::for_you_mix_meme_viral()),
        (T::SoundEffects, s::for_you_mix_sound_effects()),
        (T::SpokenAudio, s::for_you_mix_spoken_audio()),
        (T::Instrumental, s::for_you_mix_instrumental()),
    ]
    .into_iter()
    .map(|(t, w)| (t, w.to_string()))
    .collect()
}

/// What, once changed, builds the page again while it is in view.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    /// The library, by the generation the map service gave it (an address may come again).
    library: Option<u64>,
    lists: u64,
    not_recommended: u64,
    smart: bool,
    refresh: u64,
    /// The regions' revision while they apply to this library, else none.
    worlds: Option<u64>,
    /// The window's language: the mixes carry their titles in it.
    lang: crate::i18n::Lang,
    /// "Include novelty mixes" (the phone builds again when it changes, App.kt:1027).
    novelty: bool,
}

/// What builds it again only when the page comes back into view. A page that shows the listening
/// history is read again for the same ([`App::load_history`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    /// The listening log's size and time.
    history: (u64, i64),
    day: i64,
    daypart: ForYouDaypart,
    zone: LocalZone,
}

/// The page's state in the window.
pub struct ForYou {
    pub shown: Option<Arc<Shown>>,
    /// The last build failed and there is no page to keep.
    pub failed: bool,
    /// The last build failed: the next visit tries again.
    retry: bool,
    generation: u64,
    pending: Option<(Key, Visit)>,
    built: Option<(Key, Visit)>,
    current_since_shown: bool,
    was_in_view: bool,
    refresh: u64,
    zone: LocalZone,
    journal: Arc<Journal>,
    /// Offers already recorded (card key, section, day): each is written once.
    reported: HashSet<(String, &'static str, i64)>,
    /// What the last count of the cards on screen saw.
    seen_at: Option<(usize, i32, i32, i32, u64)>,
    /// Each row's scroll across, and the row under the pointer (its arrows show).
    pub row_x: HashMap<usize, f32>,
    pub hover: Option<usize>,
    /// The card the keys move over, counted hero first.
    pub cursor: Option<usize>,
    /// A collection opened from a card: its key, title and songs.
    pub mix: Option<(String, String, Arc<[String]>)>,
    /// What the map service was last told.
    map_sent: MapSent,
}

/// What the window last passed on to the map service, so only a change goes on.
#[derive(Default)]
struct MapSent {
    /// The library (held weakly, its address is not given to a later one) and the generation
    /// the service gave it.
    library: Option<(Weak<Lib>, u64)>,
    /// The playlists' revision, and whether they were all there are: that can change alone.
    lists: Option<(u64, bool)>,
}

impl MapSent {
    fn generation(&self) -> Option<u64> {
        self.library.as_ref().map(|(_, g)| *g)
    }
}

impl ForYou {
    pub fn new(data: &Path, zone: LocalZone) -> ForYou {
        ForYou {
            shown: None,
            failed: false,
            retry: false,
            generation: 0,
            pending: None,
            built: None,
            current_since_shown: false,
            was_in_view: false,
            refresh: 0,
            zone,
            journal: Arc::new(ForYouImpressions::new(LinesFile::new(
                data.join(names::FORYOU_IMPRESSIONS),
            ))),
            reported: HashSet::new(),
            seen_at: None,
            row_x: HashMap::new(),
            hover: None,
            cursor: None,
            mix: None,
            map_sent: MapSent::default(),
        }
    }

    /// The listening history was cleared (the player emptied the offers' file with it): the
    /// offers read are dropped, the file is read again at its next use, and the page is built
    /// again.
    pub fn forget(&mut self) {
        self.journal.reload();
        self.reported.clear();
        self.built = None;
        self.current_since_shown = false;
    }

    /// The listener is back at the window: the page open comes into view anew.
    pub fn came_back(&mut self) {
        self.current_since_shown = false;
        self.was_in_view = false;
    }

    /// The offers already recorded, for tests to set and read.
    #[cfg(test)]
    pub(crate) fn reported_for_tests(&mut self) -> &mut HashSet<(String, &'static str, i64)> {
        &mut self.reported
    }
}

/// What the page's cards and buttons send.
#[derive(Debug, Clone)]
pub enum Fy {
    Built(u64, Result<Arc<Shown>, String>),
    Refresh,
    Hero,
    /// A card: its section and place.
    Card(usize, usize),
    Context(usize, usize, Point),
    PlayCollection(usize, usize),
    /// Chosen in a collection's menu: the collection by its key, for the page may have been built
    /// again under the open menu, with other cards in their places.
    Chosen(Choice, String),
    RowScrolled(usize, scrollable::Viewport),
    Hover(Option<usize>),
    /// A row's arrow: forward or back by a screen.
    Step(usize, bool),
    Planned(Box<Planned>),
    Continuation(u64, Arc<[TrackId]>, Option<PlannedQueue>),
}

/// What a collection's menu does with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Open,
    Play,
    Similar,
}

/// A planned start's plan, back from SMART.
#[derive(Debug, Clone)]
pub struct Planned {
    launch: u64,
    seen: u64,
    seed: Row,
    resume_at_ms: Option<i64>,
    plan: Option<PlannedQueue>,
}

fn fy(m: Fy) -> Message {
    Message::ForYou(m)
}

impl App {
    /// Builds the pages for this time and zone from now on (tests pin them).
    #[cfg(test)]
    pub fn set_clock(&mut self, clock: super::clock::Clock) {
        self.fy.zone = clock.zone();
        self.clock = clock;
    }

    /// The page is in view: open, nothing in its place, the window on screen.
    pub fn foryou_in_view(&self) -> bool {
        self.page == Page::ForYou && !self.page_hidden() && self.x.window_shown.load(Relaxed)
    }

    /// The regions that apply to the loaded library (`requestedWorlds`): found for this very
    /// library, and "Use SMART" on.
    fn foryou_worlds(&self) -> Option<Arc<[LibraryWorld]>> {
        let snapshot = &self.map.snapshot;
        let library = self.fy.map_sent.generation();
        (self.settings.smart_enabled
            && library == Some(snapshot.worlds_library)
            && !snapshot.worlds.is_empty())
        .then(|| snapshot.worlds.clone())
    }

    /// Passes on to the map service what changed: the library, the analysis' progress, "Use
    /// SMART", the playlists (they name regions) and which of its two pages is in view. A few
    /// comparisons when nothing changed; the service drops repeats itself too.
    pub fn sync_map_service(&mut self) {
        let service = self.map_service.clone();
        let sent = self.fy.map_sent.library.as_ref();
        if !sent.is_some_and(|(l, _)| std::ptr::eq(l.as_ptr(), Arc::as_ptr(&self.lib))) {
            let albums = self
                .lib
                .catalog
                .albums
                .iter()
                .map(|a| {
                    (
                        a.title.clone(),
                        a.tracks.iter().map(|t| t.id.0.clone()).collect(),
                    )
                })
                .collect();
            let generation = service.set_library(self.lib.core.clone(), albums);
            self.fy.map_sent.library = Some((Arc::downgrade(&self.lib), generation));
        }
        let stores = &self.x.stores;
        let lists = (stores.lists_revision, stores.playlists_complete());
        if self.fy.map_sent.lists != Some(lists) {
            self.fy.map_sent.lists = Some(lists);
            service.set_playlists(
                stores
                    .playlist_list
                    .iter()
                    .map(|p| PlaylistIdentity {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        track_ids: p.track_ids.clone(),
                    })
                    .collect(),
                lists.1,
            );
        }
        service.set_analysis(AnalysisProgress::of(&self.x.analysis));
        service.set_smart_enabled(self.settings.smart_enabled);
        service.set_pages(self.map_in_view(), self.foryou_in_view());
    }

    fn foryou_key(&self) -> Key {
        Key {
            library: self.fy.map_sent.generation(),
            // Not the hearts: nothing of the page is made from them, and it is not to be laid out
            // anew under a reader who gives one.
            lists: self.x.stores.playlists_revision(),
            not_recommended: self.deps.smart.not_recommended().0,
            smart: self.settings.smart_enabled,
            refresh: self.fy.refresh,
            worlds: self
                .foryou_worlds()
                .map(|_| self.map.snapshot.worlds_revision),
            lang: crate::i18n::lang(),
            novelty: self.settings.include_novelty_mixes,
        }
    }

    /// "Include novelty mixes" as the next build reads it: in its inputs and in its key.
    #[cfg(test)]
    pub fn foryou_reads_novelty(&self) -> (bool, bool) {
        (
            self.foryou_inputs().include_novelty_mixes,
            self.foryou_key().novelty,
        )
    }

    fn foryou_visit(&self) -> Visit {
        self.visit_in(self.fy.zone.clone())
    }

    /// The history, the day and the part of it now, in `zone`.
    pub(super) fn visit_in(&self, zone: LocalZone) -> Visit {
        let now = self.clock.now_ms();
        let point = LocalTimePoint::at(now, zone.offset_ms(now));
        Visit {
            history: self.history_mark(),
            day: point.epoch_day,
            daypart: daypart_of(point.hour_of_day),
            zone,
        }
    }

    /// Builds the page when its inputs changed (see the module's notes), and records the offers
    /// on screen. Called after every message: a few comparisons when nothing changed.
    pub fn sync_foryou(&mut self) -> Task<Message> {
        self.sync_map_service();
        if self.lib.songs.is_empty() {
            return Task::none();
        }
        let in_view = self.foryou_in_view();
        if !in_view {
            self.fy.current_since_shown = false;
            self.fy.was_in_view = false;
            // Built once ahead, so the first visit opens at once.
            if self.fy.shown.is_none() && self.fy.pending.is_none() && !self.fy.failed {
                let want = (self.foryou_key(), self.foryou_visit());
                return self.start_foryou_build(want);
            }
            return Task::none();
        }
        if !self.fy.was_in_view {
            self.fy.was_in_view = true;
            // The zone may have changed while away (a journey).
            self.fy.zone = self.clock.zone();
            if std::mem::take(&mut self.fy.retry) {
                self.fy.built = None;
            }
        }
        let key = self.foryou_key();
        let empty = self.fy.shown.as_ref().is_none_or(|s| s.page.is_empty());
        let built_key = self.fy.built.as_ref().map(|b| &b.0);
        if !empty && built_key == Some(&key) && self.fy.current_since_shown {
            return self.note_foryou_shown();
        }
        let visit = self.foryou_visit();
        if let Some((k, v)) = &self.fy.built {
            if *k == key && (*v == visit || (!empty && self.fy.current_since_shown)) {
                self.fy.current_since_shown = true;
                return self.note_foryou_shown();
            }
        }
        let want = (key, visit);
        if self.fy.pending.as_ref() == Some(&want) {
            return self.note_foryou_shown();
        }
        let build = self.start_foryou_build(want);
        Task::batch([build, self.note_foryou_shown()])
    }

    fn start_foryou_build(&mut self, want: (Key, Visit)) -> Task<Message> {
        self.fy.generation += 1;
        let g = self.fy.generation;
        self.fy.pending = Some(want);
        let inputs = self.foryou_inputs();
        super::extra::run_blocking(
            move || {
                let began = std::time::Instant::now();
                let r = build(inputs).map(Arc::new);
                if std::env::var_os("LJ_FORYOU_TIMING").is_some() {
                    eprintln!("[foryou] built in {} ms", began.elapsed().as_millis());
                }
                r
            },
            move |r| fy(Fy::Built(g, r)),
        )
    }

    /// Builds the page here and now, as the window's own build would (the tests' pictures).
    #[cfg(test)]
    pub fn foryou_build_now(&mut self) {
        let want = (self.foryou_key(), self.foryou_visit());
        self.fy.generation += 1;
        self.fy.pending = Some(want);
        let r = build(self.foryou_inputs()).map(Arc::new);
        let _ = self.update_foryou(Fy::Built(self.fy.generation, r));
    }

    /// A planned start's plan as SMART would send it back (the tests).
    #[cfg(test)]
    pub fn foryou_test_planned(
        &self,
        launch: u64,
        seen: u64,
        seed: &str,
        plan: Option<PlannedQueue>,
    ) -> Fy {
        let song = *self.lib.by_id.get(seed).expect("a library track");
        Fy::Planned(Box::new(Planned {
            launch,
            seen,
            seed: Row::from(&self.lib.core[song]),
            resume_at_ms: None,
            plan,
        }))
    }

    /// Whether a build of the page was started and has not come back (the tests).
    #[cfg(test)]
    pub fn foryou_building(&self) -> bool {
        self.fy.pending.is_some()
    }

    /// A planned start from this track, as the hero and "Play similar" ask for it (the tests).
    #[cfg(test)]
    pub fn foryou_test_ask(&mut self, seed: &str) -> Task<Message> {
        self.foryou_planned(seed, None)
    }

    /// The newest start's number (the tests).
    #[cfg(test)]
    pub fn newest_launch(&self) -> u64 {
        self.launch
    }

    /// The number of a start made now; plans asked for before it are dropped.
    pub(super) fn next_launch(&mut self) -> u64 {
        self.launch += 1;
        self.launch
    }

    pub(super) fn foryou_inputs(&self) -> Inputs {
        let hidden = self.deps.smart.not_recommended().1;
        let mut excluded: HashSet<String> = hidden.iter().cloned().collect();
        // What plays now and what is queued next is not offered again: only the near part of
        // the queue, so playing the whole library does not empty the page.
        if let Some(t) = &self.ps.track {
            excluded.insert(self.standing_id(&t.id.0));
        }
        let from = (self.ps.queue_index + 1).max(0) as usize;
        for t in self
            .ps
            .queue
            .iter()
            .skip(from)
            .take(FOR_YOU_QUEUED_EXCLUSION)
        {
            excluded.insert(self.standing_id(&t.id.0));
        }
        Inputs {
            data: self.deps.dirs.data.clone(),
            lib: self.lib.clone(),
            excluded,
            playlists: self
                .x
                .stores
                .playlist_list
                .iter()
                .map(|p| ForYouPlaylist {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    track_ids: p.track_ids.clone(),
                })
                .collect(),
            worlds: self
                .foryou_worlds()
                .unwrap_or_else(|| Arc::from(Vec::new())),
            journal: self.fy.journal.clone(),
            zone: self.fy.zone.clone(),
            now: self.clock.now_ms(),
            discovery_mix_label: s::for_you_discovery_mix().to_string(),
            semantic_mix_labels: semantic_mix_labels(),
            include_novelty_mixes: self.settings.include_novelty_mixes,
        }
    }

    pub(super) fn update_foryou(&mut self, m: Fy) -> Task<Message> {
        match m {
            Fy::Built(g, r) => {
                if g != self.fy.generation {
                    return Task::none();
                }
                let want = self.fy.pending.take();
                match r {
                    Ok(shown) => {
                        // Rows keep their scroll only while they are the same rows.
                        let same_rows = self.fy.shown.as_ref().is_some_and(|old| {
                            old.page.sections.len() == shown.page.sections.len()
                                && old
                                    .page
                                    .sections
                                    .iter()
                                    .zip(&shown.page.sections)
                                    .all(|(a, b)| a.kind == b.kind)
                        });
                        let mut back = Vec::new();
                        if !same_rows {
                            self.fy.row_x.clear();
                            // The widgets keep their own scroll, by their place on the page.
                            back.extend((0..shown.page.sections.len()).map(|i| {
                                let start = scrollable::AbsoluteOffset {
                                    x: Some(0.0),
                                    y: None,
                                };
                                operation::scroll_to(row_id(i), start)
                            }));
                        }
                        self.fy.shown = Some(shown);
                        self.fy.failed = false;
                        self.fy.retry = false;
                        self.fy.built = want;
                        self.fy.seen_at = None;
                        self.fy.current_since_shown = self.foryou_in_view();
                        self.fy.cursor = self.fy.cursor.filter(|&c| c < self.foryou_card_count());
                        Task::batch(back)
                    }
                    Err(e) => {
                        // The last good page stays; a page made of nothing would be a false one.
                        // Tried again when an input changes, not after every message.
                        eprintln!("[foryou] the listening history could not be read: {e}");
                        self.fy.failed = self.fy.shown.is_none();
                        self.fy.retry = true;
                        self.fy.built = want;
                        self.fy.current_since_shown = self.foryou_in_view();
                        if self.fy.current_since_shown {
                            self.tell(s::manage_failed().to_string())
                        } else {
                            Task::none()
                        }
                    }
                }
            }
            Fy::Refresh => {
                self.fy.refresh += 1;
                Task::none()
            }
            Fy::Hero => {
                let Some(hero) = self.fy.shown.as_ref().and_then(|s| s.page.hero.clone()) else {
                    return Task::none();
                };
                self.foryou_planned(&hero.track.id, hero.resume_at_ms)
            }
            Fy::Card(i, j) => self.foryou_card(i, j),
            Fy::Context(i, j, at) => {
                let entries = self.foryou_card_menu(i, j);
                self.open_at(entries, 260.0, at);
                Task::none()
            }
            Fy::PlayCollection(i, j) => {
                let Some(card) = self.foryou_card_at(i, j) else {
                    return Task::none();
                };
                let Some(c) = card.collection else {
                    return Task::none();
                };
                let ids: Vec<&str> = c.tracks.iter().map(|t| t.id.as_str()).collect();
                let rows = self.rows_of(&ids);
                self.foryou_play(rows, 0, Some(c.title.clone()))
            }
            Fy::Chosen(choice, key) => {
                // Gone from the page meanwhile: nothing.
                let Some((i, j)) = self.foryou_collection(&key) else {
                    return Task::none();
                };
                match choice {
                    Choice::Open => self.foryou_open(i, j),
                    Choice::Play => self.update_foryou(Fy::PlayCollection(i, j)),
                    Choice::Similar => match self.foryou_card_at(i, j) {
                        Some(card) => self.foryou_planned(&card.track.id, None),
                        None => Task::none(),
                    },
                }
            }
            Fy::RowScrolled(i, v) => {
                self.fy.row_x.insert(i, v.absolute_offset().x);
                Task::none()
            }
            Fy::Hover(row) => {
                self.fy.hover = row;
                Task::none()
            }
            Fy::Step(i, forward) => {
                let width = self.frame().content;
                let by = (width - 2.0 * CARD_W).max(CARD_W);
                operation::scroll_by(
                    row_id(i),
                    scrollable::AbsoluteOffset {
                        x: if forward { by } else { -by },
                        y: 0.0,
                    },
                )
            }
            Fy::Planned(p) => self.foryou_planned_ready(*p),
            Fy::Continuation(launch, row, plan) => {
                // A newer start owns the queue; SMART switched off meanwhile plans nothing.
                if launch != self.launch || !self.settings.smart_enabled {
                    return Task::none();
                }
                let Some(plan) = plan else {
                    return Task::none();
                };
                let in_row: HashSet<&TrackId> = row.iter().collect();
                let tracks: Vec<Row> = plan
                    .tracks
                    .into_iter()
                    .filter(|t| !in_row.contains(&t.id))
                    .collect();
                let positions = plan
                    .positions
                    .into_iter()
                    .filter(|(id, _)| !in_row.contains(id))
                    .collect();
                // The player appends only to the queue the row started, and not under repeat all.
                self.send(Command::AppendSmartPlan {
                    tracks,
                    positions,
                    row: row.to_vec(),
                });
                Task::none()
            }
        }
    }

    fn foryou_card_at(&self, i: usize, j: usize) -> Option<ForYouCard> {
        self.fy
            .shown
            .as_ref()?
            .page
            .sections
            .get(i)?
            .cards
            .get(j)
            .cloned()
    }

    /// Where the collection of this key is on the page now.
    fn foryou_collection(&self, key: &str) -> Option<(usize, usize)> {
        let sections = &self.fy.shown.as_ref()?.page.sections;
        sections.iter().enumerate().find_map(|(i, section)| {
            let is = |c: &ForYouCard| c.collection.as_ref().is_some_and(|c| c.key == key);
            Some((i, section.cards.iter().position(is)?))
        })
    }

    /// Library rows for these ids, in order, the ones the library lost left out.
    fn rows_of(&self, ids: &[&str]) -> Vec<Row> {
        ids.iter()
            .filter_map(|id| self.lib.by_id.get(id))
            .filter_map(|&i| self.lib.core.get(i))
            .map(Row::from)
            .collect()
    }

    /// The song indices of a section's track cards (collections left out), in order.
    pub fn foryou_section_songs(&self, i: usize) -> Vec<usize> {
        let Some(section) = self.fy.shown.as_ref().and_then(|s| s.page.sections.get(i)) else {
            return Vec::new();
        };
        section
            .cards
            .iter()
            .filter(|c| c.collection.is_none())
            .filter_map(|c| self.lib.by_id.get(c.track.id.as_str()).copied())
            .collect()
    }

    /// A card clicked (ForYouTab's `onClick`).
    fn foryou_card(&mut self, i: usize, j: usize) -> Task<Message> {
        let Some(shown) = self.fy.shown.clone() else {
            return Task::none();
        };
        let Some(section) = shown.page.sections.get(i) else {
            return Task::none();
        };
        let Some(card) = section.cards.get(j) else {
            return Task::none();
        };
        // A world is two things to choose from, not a guess.
        if section.kind == ForYouSectionKind::Worlds {
            let entries = self.foryou_card_menu(i, j);
            self.open_at(entries, 260.0, crate::ui::widgets::row::pointer());
            return Task::none();
        }
        // Browsing a collection does not replace what plays: its page's Play does.
        if card.collection.is_some() {
            return self.foryou_open(i, j);
        }
        // An unfinished recording goes on from where it was left, as the hero's does.
        if let Some(at) = card.resume_at_ms {
            return self.foryou_planned(&card.track.id, Some(at));
        }
        let ids: Vec<&str> = section
            .cards
            .iter()
            .filter(|c| c.collection.is_none())
            .map(|c| c.track.id.as_str())
            .collect();
        let rows = self.rows_of(&ids);
        let index = rows
            .iter()
            .position(|r| r.id.0 == card.track.id)
            .unwrap_or(0);
        self.foryou_play(rows, index, None)
    }

    /// Opens a collection's page: a playlist's own, else the tracks it stands for.
    fn foryou_open(&mut self, i: usize, j: usize) -> Task<Message> {
        let Some(card) = self.foryou_card_at(i, j) else {
            return Task::none();
        };
        let Some(c) = card.collection else {
            return Task::none();
        };
        if let Some(id) = c
            .playlist_id
            .as_ref()
            .filter(|id| self.x.stores.playlist(id).is_some())
        {
            return self.update(Message::Go(Page::Playlist(PlRef::User(id.clone()))));
        }
        let songs = c.tracks.iter().map(|t| t.id.to_string()).collect();
        self.fy.mix = Some((c.key.clone(), c.title.clone(), songs));
        self.update(Message::Go(Page::Mix(c.key)))
    }

    /// `playFromForYou`: the rows start at once; in SMART mode in their order with SMART going on
    /// after them, otherwise one continuation from the last of them is appended when ready.
    fn foryou_play(
        &mut self,
        rows: Vec<Row>,
        index: usize,
        title: Option<String>,
    ) -> Task<Message> {
        if rows.is_empty() {
            return Task::none();
        }
        let index = index.min(rows.len() - 1);
        let launch = self.next_launch();
        self.start_from(Some(QueueSource {
            name: title,
            ..QueueSource::of(QueueSourceKind::ForYou)
        }));
        if self.ps.shuffle_mode == ShuffleMode::Smart {
            self.send(Command::PlayInOrder {
                tracks: rows,
                index,
            });
            return Task::none();
        }
        let seed = rows[rows.len() - 1].id.0.clone();
        let row: Arc<[TrackId]> = rows.iter().map(|r| r.id.clone()).collect();
        self.send(Command::PlayTracks {
            tracks: rows,
            index,
        });
        if !self.settings.smart_enabled {
            return Task::none();
        }
        let smart = self.deps.smart.clone();
        let length = self.settings.smart_queue_length;
        super::extra::run_blocking(
            move || smart.plan_queue(&seed, length),
            move |plan| fy(Fy::Continuation(launch, row.clone(), plan)),
        )
    }

    /// `playSmartFrom` (the hero, a card left unfinished, "Play similar"): SMART plans from the
    /// seed first, then the seed and the plan play, unless the listener started other music
    /// meanwhile. With SMART off: the seed and the library on from it in the Tracks page's order.
    fn foryou_planned(&mut self, seed: &str, resume_at_ms: Option<i64>) -> Task<Message> {
        let Some(&song) = self.lib.by_id.get(seed) else {
            return Task::none();
        };
        let seed = Row::from(&self.lib.core[song]);
        let launch = self.next_launch();
        let seen = self.ps.user_starts;
        if !self.settings.smart_enabled {
            let from = QueueSource::of(QueueSourceKind::ForYou);
            self.play_library_from(from, seed, resume_at_ms, None);
            return Task::none();
        }
        let smart = self.deps.smart.clone();
        let length = self.settings.smart_queue_length;
        let id = seed.id.0.clone();
        super::extra::run_blocking(
            move || smart.plan_queue(&id, length),
            move |plan| {
                fy(Fy::Planned(Box::new(Planned {
                    launch,
                    seen,
                    seed: seed.clone(),
                    resume_at_ms,
                    plan,
                })))
            },
        )
    }

    fn foryou_planned_ready(&mut self, p: Planned) -> Task<Message> {
        // A newer planned start, or music the listener started while SMART planned, wins.
        if p.launch != self.launch || p.seen != self.ps.user_starts {
            return Task::none();
        }
        if !self.settings.smart_enabled {
            let from = QueueSource::of(QueueSourceKind::ForYou);
            self.play_library_from(from, p.seed, p.resume_at_ms, Some(p.seen));
            return Task::none();
        }
        let (rest, positions) = match p.plan {
            Some(plan) => (plan.tracks, plan.positions),
            None => (Vec::new(), HashMap::new()),
        };
        let mut tracks = Vec::with_capacity(rest.len() + 1);
        tracks.push(p.seed);
        tracks.extend(rest);
        self.start_from(Some(QueueSource::of(QueueSourceKind::ForYou)));
        self.send(Command::PlayPlanned {
            tracks,
            index: 0,
            positions,
            resume_at_ms: p.resume_at_ms,
            unless_started_since: Some(p.seen),
            smart_mode: false,
        });
        Task::none()
    }

    /// `playLibraryFrom`: the track and the library on from it in the Tracks page's order. A start
    /// that waited for its plan gives the count of starts it was asked at.
    pub(super) fn play_library_from(
        &mut self,
        source: QueueSource,
        seed: Row,
        resume_at_ms: Option<i64>,
        unless_started_since: Option<u64>,
    ) {
        self.start_from(Some(source));
        let (lib, (by, dir)) = (Arc::clone(&self.lib), self.track_sort);
        self.outbox.send_made(self.lib.core.len(), move || {
            let sections = super::library::track_sections(&lib, by, dir);
            let songs: Vec<usize> = sections
                .items
                .iter()
                .filter_map(|it| match it {
                    super::library::Item::Row(_, s) => Some(*s),
                    _ => None,
                })
                .collect();
            let index = songs.iter().position(|&s| lib.core[s].id.0 == seed.id.0);
            let (tracks, index) = match index {
                Some(i) => (lib.descriptors(&songs), i),
                None => (vec![seed], 0),
            };
            Command::PlayPlanned {
                tracks,
                index,
                positions: HashMap::new(),
                resume_at_ms,
                unless_started_since,
                smart_mode: false,
            }
        });
    }

    /// A card's menu: a track's own; for a collection its two actions (the world sheet's), and
    /// Play.
    fn foryou_card_menu(&self, i: usize, j: usize) -> Vec<Entry<Act>> {
        let Some(card) = self.foryou_card_at(i, j) else {
            return Vec::new();
        };
        if let Some(collection) = card.collection {
            let chosen = |c: Choice| Act::ForYou(Fy::Chosen(c, collection.key.clone()));
            let smart = self.smart_available().then(|| chosen(Choice::Similar));
            return vec![
                Item::new(
                    s::for_you_show_tracks(),
                    Icon::QueueMusic,
                    Some(chosen(Choice::Open)),
                )
                .into(),
                Item::new(s::play(), Icon::PlayArrow, Some(chosen(Choice::Play))).into(),
                Item::new(s::for_you_play_similar(), Icon::Mark, smart).into(),
            ];
        }
        let songs: Arc<[usize]> = self.foryou_section_songs(i).into();
        let Some(pos) = self
            .lib
            .by_id
            .get(card.track.id.as_str())
            .and_then(|s| songs.iter().position(|x| x == s))
        else {
            return Vec::new();
        };
        self.track_menu(songs, pos)
    }

    // ----- the keys -----

    /// Cards counted hero first, then row by row.
    pub fn foryou_card_count(&self) -> usize {
        self.fy.shown.as_ref().map_or(0, |s| {
            usize::from(s.page.hero.is_some())
                + s.page.sections.iter().map(|x| x.cards.len()).sum::<usize>()
        })
    }

    /// The card at a count: `None` for the hero, else its section and place.
    pub fn foryou_card_of(&self, n: usize) -> Option<Option<(usize, usize)>> {
        let shown = self.fy.shown.as_ref()?;
        let mut n = n;
        if shown.page.hero.is_some() {
            if n == 0 {
                return Some(None);
            }
            n -= 1;
        }
        for (i, section) in shown.page.sections.iter().enumerate() {
            if n < section.cards.len() {
                return Some(Some((i, n)));
            }
            n -= section.cards.len();
        }
        None
    }

    /// The card the arrows chose on the page in view, for the keys that act on a song: its song,
    /// or `None` inside for one that is not a song.
    pub fn foryou_ringed(&self) -> Option<Option<usize>> {
        let card = self.foryou_card_of(self.fy.cursor.filter(|_| self.foryou_in_view())?)?;
        let song = card
            .and_then(|(i, j)| self.foryou_card_at(i, j))
            .filter(|c| c.collection.is_none())
            .and_then(|c| self.lib.by_id.get(c.track.id.as_str()).copied());
        Some(song)
    }

    fn foryou_count_of(&self, i: usize, j: usize) -> usize {
        let Some(shown) = self.fy.shown.as_ref() else {
            return 0;
        };
        usize::from(shown.page.hero.is_some())
            + shown.page.sections[..i]
                .iter()
                .map(|x| x.cards.len())
                .sum::<usize>()
            + j
    }

    /// For You's own keys ([`keys::foryou_key`](super::keys::foryou_key)) while it is the page
    /// in front and nothing is open over it.
    pub fn foryou_key_for(
        &self,
        key: &iced::keyboard::Key,
        mods: iced::keyboard::Modifiers,
    ) -> Option<bool> {
        if self.page != Page::ForYou
            || self.page_hidden()
            || self.menu.is_some()
            || self.x.dialog.is_some()
            || self.fy.shown.is_none()
        {
            return None;
        }
        super::keys::foryou_key(key, mods)
    }

    /// The card of row `i` nearest the screen's `x` (the left edge of the page's content), in
    /// that row's own scroll.
    fn foryou_card_under(&self, i: usize, x: f32) -> usize {
        let Some(n) = self
            .fy
            .shown
            .as_ref()
            .and_then(|s| s.page.sections.get(i))
            .map(|s| s.cards.len())
        else {
            return 0;
        };
        let scrolled = self.fy.row_x.get(&i).copied().unwrap_or(0.0);
        let step = CARD_W + CARD_GAP;
        let j = ((x + scrolled - ROW_PAD) / step).round().max(0.0) as usize;
        j.min(n.saturating_sub(1))
    }

    /// Where card `j` of row `i` sits across the screen.
    fn foryou_card_x(&self, i: usize, j: usize) -> f32 {
        let scrolled = self.fy.row_x.get(&i).copied().unwrap_or(0.0);
        ROW_PAD + j as f32 * (CARD_W + CARD_GAP) - scrolled
    }

    /// ← → walk along the row under the keys; from the hero, → enters the first row. Nothing
    /// chosen yet: the first key chooses the hero (or the first card).
    pub(super) fn foryou_across(&mut self, forward: bool) -> Task<Message> {
        let count = self.foryou_card_count();
        if count == 0 {
            return Task::none();
        }
        let next = match self.fy.cursor.and_then(|c| self.foryou_card_of(c)) {
            None => 0,
            Some(None) if forward => {
                if count > 1 {
                    self.foryou_count_of(0, self.foryou_card_under(0, 0.0))
                } else {
                    0
                }
            }
            Some(None) => 0,
            Some(Some((i, j))) => {
                let n = self
                    .fy
                    .shown
                    .as_ref()
                    .map_or(0, |s| s.page.sections[i].cards.len());
                let j = if forward {
                    (j + 1).min(n.saturating_sub(1))
                } else {
                    j.saturating_sub(1)
                };
                self.foryou_count_of(i, j)
            }
        };
        self.foryou_put(next)
    }

    /// ↑ ↓ go from row to row (to the card under the one left, the hero above the first row),
    /// Page Up / Down too; Home and End go to the first and the last card; the card comes into
    /// view.
    pub(super) fn foryou_move(&mut self, step: crate::ui::selection::Step) -> Task<Message> {
        use crate::ui::selection::Step;
        let count = self.foryou_card_count();
        if count == 0 {
            return Task::none();
        }
        let has_hero = self
            .fy
            .shown
            .as_ref()
            .is_some_and(|s| s.page.hero.is_some());
        let sections = self.fy.shown.as_ref().map_or(0, |s| s.page.sections.len());
        let next = match (self.fy.cursor, step) {
            (None, Step::End) => count - 1,
            (None, _) => 0,
            (Some(c), Step::Up) => match self.foryou_card_of(c) {
                Some(Some((0, _))) if has_hero => 0,
                Some(Some((i, j))) if i > 0 => {
                    let x = self.foryou_card_x(i, j);
                    self.foryou_count_of(i - 1, self.foryou_card_under(i - 1, x))
                }
                _ => c,
            },
            (Some(c), Step::Down) => match self.foryou_card_of(c) {
                Some(None) if sections > 0 => {
                    self.foryou_count_of(0, self.foryou_card_under(0, 0.0))
                }
                Some(Some((i, j))) if i + 1 < sections => {
                    let x = self.foryou_card_x(i, j);
                    self.foryou_count_of(i + 1, self.foryou_card_under(i + 1, x))
                }
                _ => c,
            },
            (Some(_), Step::Home) => 0,
            (Some(_), Step::End) => count - 1,
            (Some(c), Step::PageDown | Step::PageUp) => {
                let forward = step == Step::PageDown;
                match self.foryou_card_of(c) {
                    Some(None) if forward => 1.min(count - 1),
                    Some(None) => 0,
                    Some(Some((i, _))) => {
                        let sections = self.fy.shown.as_ref().map_or(0, |s| s.page.sections.len());
                        if forward && i + 1 < sections {
                            self.foryou_count_of(i + 1, 0)
                        } else if !forward && i > 0 {
                            self.foryou_count_of(i - 1, 0)
                        } else if !forward {
                            0
                        } else {
                            c
                        }
                    }
                    None => 0,
                }
            }
        };
        self.foryou_put(next)
    }

    /// The keys are on card `n` now, not on the queue's row.
    fn foryou_put(&mut self, n: usize) -> Task<Message> {
        self.fy.cursor = Some(n);
        self.queue_sel = None;
        self.foryou_reveal(n)
    }

    /// Scrolls the page and the card's row so card `n` is in view.
    fn foryou_reveal(&mut self, n: usize) -> Task<Message> {
        let Some(at) = self.foryou_card_of(n) else {
            return Task::none();
        };
        let has_hero = self
            .fy
            .shown
            .as_ref()
            .is_some_and(|s| s.page.hero.is_some());
        let height = self.list_height();
        let (top, bottom) = match at {
            None => (0.0, HERO_BLOCK),
            Some((i, _)) => {
                let t = section_top(has_hero, i);
                (t, t + SECTION_H)
            }
        };
        let scroll = self.list.scroll;
        let y = if top < scroll {
            Some(top)
        } else if bottom > scroll + height {
            Some((bottom - height).max(0.0))
        } else {
            None
        };
        let mut tasks = Vec::new();
        if let Some(y) = y {
            tasks.push(operation::scroll_to(
                super::MAIN_LIST,
                scrollable::AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            ));
        }
        if let Some((i, j)) = at {
            let width = self.frame().content;
            let x = self.fy.row_x.get(&i).copied().unwrap_or(0.0);
            let left = ROW_PAD + j as f32 * (CARD_W + CARD_GAP);
            let right = left + CARD_W;
            let to = if left - ROW_PAD < x {
                Some((left - ROW_PAD).max(0.0))
            } else if right + ROW_PAD > x + width {
                Some(right + ROW_PAD - width)
            } else {
                None
            };
            if let Some(to) = to {
                tasks.push(operation::scroll_to(
                    row_id(i),
                    scrollable::AbsoluteOffset {
                        x: Some(to),
                        y: None,
                    },
                ));
            }
        }
        Task::batch(tasks)
    }

    /// Enter: the card under the keys does what a click on it does.
    pub(super) fn foryou_enter(&mut self) -> Task<Message> {
        match self.fy.cursor.and_then(|c| self.foryou_card_of(c)) {
            Some(None) => self.update_foryou(Fy::Hero),
            Some(Some((i, j))) => self.foryou_card(i, j),
            None => Task::none(),
        }
    }

    // ----- offers on screen -----

    /// Records the hero and the cards on screen as offers, each once a day (`onCardShown`).
    fn note_foryou_shown(&mut self) -> Task<Message> {
        let Some(shown) = self.fy.shown.clone() else {
            return Task::none();
        };
        let scroll = self.list.scroll;
        let height = self.list_height();
        let width = self.frame().content;
        let rows: u64 = self.fy.row_x.iter().fold(0u64, |h, (i, x)| {
            h ^ ((*i as u64 + 1) * (x.to_bits() as u64 + 7))
        });
        let stamp = (
            Arc::as_ptr(&shown) as usize,
            scroll as i32,
            height as i32,
            width as i32,
            rows,
        );
        if self.fy.seen_at == Some(stamp) {
            return Task::none();
        }
        self.fy.seen_at = Some(stamp);
        let page = &shown.page;
        let day = shown.day;
        let mut fresh = Vec::new();
        let mut offer = |key: &str, section: &'static str, fresh: &mut Vec<ForYouImpression>| {
            if self.fy.reported.insert((key.to_string(), section, day)) {
                fresh.push(ForYouImpression {
                    track_id: lj_history::types::TrackId::new(key),
                    section: section.to_string(),
                    epoch_day: day,
                });
            }
        };
        if let Some(hero) = &page.hero {
            if scroll < HERO_BLOCK && height > 0.0 {
                offer(
                    &hero.track.id,
                    lj_foryou::sections::HERO_SECTION,
                    &mut fresh,
                );
            }
        }
        let has_hero = page.hero.is_some();
        for (i, section) in page.sections.iter().enumerate() {
            let top = section_top(has_hero, i) - scroll;
            if !lj_foryou::tab::section_cards_on_screen(
                top as i32,
                SECTION_H as i32,
                0,
                height as i32,
            ) {
                continue;
            }
            let x = self.fy.row_x.get(&i).copied().unwrap_or(0.0);
            for j in cards_in_view(section.cards.len(), x, width) {
                offer(
                    section.cards[j].impression_key(),
                    section.kind.impression_section(),
                    &mut fresh,
                );
            }
        }
        if fresh.is_empty() {
            return Task::none();
        }
        // Best effort: the record only shapes later days, and a lost write lets an offer repeat.
        let journal = self.fy.journal.clone();
        std::thread::spawn(move || {
            if let Err(e) = journal.record(&fresh) {
                eprintln!("[foryou] the offers could not be recorded: {e}");
            }
        });
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_named_by_what_it_holds_gets_the_app_s_word_for_its_mix() {
        use LibraryWorldSemanticTitle as T;
        let labels = semantic_mix_labels();
        let all = [
            "MEME_VIRAL_AUDIO",
            "SOUND_EFFECTS",
            "SPOKEN_AUDIO",
            "INSTRUMENTAL",
        ];
        for name in all {
            let t = T::from_name(name).expect("a title");
            assert!(!labels[&t].is_empty(), "{name}");
        }
        // The phone's words (foryou_mix_*), not the region's own English name.
        assert_eq!(labels[&T::SpokenAudio], "Spoken audio");
        assert_eq!(labels[&T::SoundEffects], "Sound effects");
        assert_eq!(labels.len(), all.len());
    }

    /// A credit with guests is the main artist's to "at most two per artist"; a list of artists in
    /// the tags stays one.
    #[test]
    fn a_song_with_guests_is_its_main_artists() {
        let key = |artists: &[&str], credit: Option<&str>| {
            let t = lj_core::Track {
                id: lj_core::TrackId("t".into()),
                path: "/m/t.mp3".into(),
                title: "Song".into(),
                artists: artists.iter().map(|a| a.to_string()).collect(),
                credit: credit.map(String::from),
                album: None,
                album_artist: None,
                track_number: None,
                disc_number: None,
                year: None,
                original_year: None,
                genre: None,
                duration_ms: 1000,
                file_size: 1,
                mtime_ms: 0,
                added_ms: 0,
            };
            let d = descriptor(&t);
            // "On a roll" goes by the credit alone.
            let by_credit = lj_foryou::sections::primary_artist_key_of(d.artist.as_deref());
            (lj_foryou::sections::primary_artist_key(&d), by_credit)
        };
        for credit in ["Eminem", "Eminem feat. Dido", "Eminem ft. Rihanna"] {
            assert_eq!(key(&[credit], None).0, "eminem", "{credit}");
        }
        let (listed, by_credit) = key(&["Eminem", "Dido"], Some("Eminem feat. Dido"));
        assert_eq!((listed.as_str(), by_credit.as_str()), ("eminem", "eminem"));
        let (listed, _) = key(&["Simon with Garfunkel", "Dido"], Some("Both"));
        assert_eq!(listed, "simon with garfunkel");
    }

    #[test]
    fn the_cards_partly_in_a_row_s_view_count_as_shown() {
        // 1000 px wide, unscrolled: 12 + 6 cards of 160 and gaps of 2 reach 984; the seventh
        // starts at 984 and shows 16 px of itself.
        assert_eq!(cards_in_view(12, 0.0, 1000.0), 0..7);
        // Scrolled past the first card's right edge: it is gone.
        assert_eq!(cards_in_view(12, 173.0, 1000.0), 1..8);
        assert_eq!(cards_in_view(12, 171.0, 1000.0), 0..8);
        // Never past the row's end.
        assert_eq!(cards_in_view(3, 0.0, 1000.0), 0..3);
        assert_eq!(cards_in_view(0, 0.0, 1000.0), 0..0);
    }

    #[test]
    fn a_row_is_as_wide_as_its_cards() {
        assert_eq!(row_width(1), 2.0 * ROW_PAD + CARD_W);
        assert_eq!(row_width(3), 2.0 * ROW_PAD + 3.0 * CARD_W + 2.0 * CARD_GAP);
    }
}
