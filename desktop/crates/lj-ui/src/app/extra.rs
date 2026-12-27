// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Round two of the window: favorites, playlists, folders, "Remove from LatentJam", statistics,
//! settings, recent searches, and the Information / Edit tags dialogs. Its state lives in
//! [`State`] (`App::x`), its messages in [`X`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use iced::futures::StreamExt as _;
use iced::widget::operation;
use iced::{Rectangle, Task};
use lj_backup::clearing::LeftClearing;
use lj_dsp::EqSettings;
use lj_history::favorites::FavoritesChange;
use lj_library::playlist_orders::favorites_sorts;
use lj_library::{
    AutoPlaylist, AutoPlaylistKind, FolderNode, FolderSort, FolderTree, Playlist, PlaylistSort,
    PlaylistTrackChange, SongSortDirection,
};
use lj_player::{ClearOutcome, Command, PlayerErrorKind};
use lj_tags::TagSnapshot;

use super::data::{Plays, Stores};
use super::library::{Lib, Sections};
use super::m3u::M3;
use super::playlist_edits::{Done, Edit, Written};
use super::stats::{Period, StatsData};
use super::tagform::{self, BulkForm, BulkResult, Field, Saved, TagForm};
use super::{Act, App, Message, Page};
use crate::settings::Settings;
use crate::strings as s;
use crate::ui::menu::{Entry, Item as MenuItem};
use crate::writing::Writing;

/// A playlist page: one of the listener's, or one the app derives.
#[derive(Clone, Debug, PartialEq)]
pub enum PlRef {
    User(String),
    Auto(AutoPlaylistKind),
}

/// The sections of Settings, in the memo's order (those without a function on desktop left out).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Appearance,
    /// The sidebar's order and the opening page.
    Pages,
    Sound,
    Library,
    Smart,
    Privacy,
    /// The phone's Local backup page: export, restore, and the history import.
    Backup,
    About,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Appearance,
        Section::Pages,
        Section::Sound,
        Section::Library,
        Section::Smart,
        Section::Privacy,
        Section::Backup,
        Section::About,
    ];
}

/// What the editor of several files was opened for: its title and the field it leads with
/// (`BulkEditScope`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkScope {
    Album,
    Artist,
    Tracks,
}

/// What Undo on the snackbar puts back.
#[derive(Clone, Debug)]
pub enum Undo {
    Hide(Vec<String>),
    Playlist(Box<Playlist>, usize),
    Removed(String, Box<PlaylistTrackChange>),
    /// Several hearts given or taken at once.
    Favorites(Box<FavoritesChange>),
    /// A track (by id) kept from SMART (`true`) or let back in.
    ExcludedTrack(String, bool),
    /// The same for artists, by name.
    ExcludedArtists(Vec<String>, bool),
    /// A duplicate merge or a "Not duplicates".
    Duplicates(super::duplicates::Undone),
}

#[derive(Clone)]
pub struct Snack {
    pub id: u64,
    pub text: String,
    pub undo: Option<Undo>,
    /// The change of the playlists it speaks of, while its writing was not heard of
    /// ([`Stores::last_edit`]).
    pub edit: Option<u64>,
}

/// What Information shows of a file.
#[derive(Clone, Debug)]
pub struct Info {
    /// The song as it was when asked for: its place in the library may change meanwhile.
    pub song: Arc<lj_core::Track>,
    pub rows: Vec<(&'static str, String)>,
    pub loading: bool,
}

/// How a folder's tracks start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderPlay {
    Play,
    Shuffle,
    /// SMART mode, then the tracks from the first (the phone's `onStartSmart`).
    Smart,
}

pub enum Dialog {
    /// New playlist (with these songs, by id: a scan may move them while the name is typed) or
    /// Rename (that playlist).
    Name {
        rename: Option<String>,
        songs: Vec<String>,
        value: String,
        /// The last try was not saved: said in the dialog, which keeps the name.
        failed: bool,
    },
    Info(Info),
    Tags {
        /// As for [`Info::song`].
        song: Arc<lj_core::Track>,
        form: Option<Box<TagForm>>,
        error: Option<String>,
        saving: bool,
        discard: bool,
    },
    Bulk {
        count: usize,
        /// Opened as "Edit album": the album's fields lead.
        scope: BulkScope,
        form: Option<Box<BulkForm>>,
        error: Option<String>,
        saving: bool,
        discard: bool,
        /// Goes with the dialog, however it closes: the thread that reads the files for it holds
        /// a weak one and stops ([`read_for_bulk`]).
        reading: Arc<()>,
    },
    /// Turning the history off: keep or delete what is there.
    HistoryOff,
    ClearHistory,
    /// A failed file (or all) to try again while the listener's pause holds.
    AnalysisRetry(Option<String>),
    /// Where the music goes, and how loud there (the player's output button).
    Output,
    /// "Restore all" hidden tracks?
    RestoreHidden,
    /// "Clear all exclusions"?
    ClearExclusions,
    /// Turning "Recent searches" off: keep or delete the ones there.
    SearchesOff,
    ClearSearches,
    /// The tracks the analysis could not analyse.
    AnalysisFailures,
    /// "Rebuild SMART analysis?"
    RebuildSmart,
    /// Save, rename or delete a saved equalizer preset.
    EqPreset(super::eq_presets::EqDialog),
    /// "How SMART works".
    HowSmart,
    /// What picked or opened M3U files came to, before anything is written.
    M3u(Arc<super::m3u::Offer>),
    /// Restoring a local backup: how, and which sections.
    Backup(Box<super::backup::Ask>),
    /// What an imported listening history came to.
    HistoryImported(Box<super::listens::Summary>),
    /// Merging duplicate copies: what stays, what is hidden.
    Duplicates(Box<super::duplicates::Ask>),
    /// "Delete from device": the files go to the Trash.
    Delete(Box<super::delete::Ask>),
    /// "Add to library" for a file opened from outside, and its copy.
    AddFile(Box<super::add_file::Ask>),
    /// "Forget this save?"
    ForgetSave(Box<super::interrupted::InterruptedSave>),
}

impl Dialog {
    /// What nobody asked for just now does not take its place: it holds typed words, or work
    /// that is still going on, or tells how that went.
    pub(super) fn holds_work(&self) -> bool {
        match self {
            Dialog::Name { .. }
            | Dialog::EqPreset(
                super::eq_presets::EqDialog::Save { .. }
                | super::eq_presets::EqDialog::Rename { .. },
            )
            | Dialog::Tags { saving: true, .. }
            | Dialog::Bulk { saving: true, .. }
            | Dialog::AddFile(_) => true,
            Dialog::Bulk { form: Some(f), .. } if f.result.is_some() => true,
            _ => self.has_changes(),
        }
    }

    /// Closing it would lose typed changes.
    pub(super) fn has_changes(&self) -> bool {
        match self {
            Dialog::Tags {
                form: Some(f),
                saving: false,
                ..
            } => f.changed(),
            Dialog::Bulk {
                form: Some(f),
                saving: false,
                ..
            } => f.result.is_none() && f.changed_count() > 0,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryChoice {
    Keep,
    Delete,
}

/// The playlist page's drag of a row (Custom order).
#[derive(Clone, Copy, Debug)]
pub enum PlDrag {
    Start(usize),
    Drop(usize, usize),
    Cancel,
    Scroll(f32),
}

#[derive(Clone, Debug)]
pub enum X {
    Favorite(Arc<[usize]>),
    Hide(Arc<[usize]>),
    /// "Delete from device": asks first.
    Delete(Arc<[usize]>),
    /// The question's Delete.
    ConfirmDelete,
    /// What the delete did.
    Deleted(Arc<super::delete::Report>),
    NewPlaylist(Arc<[usize]>),
    AddTo(String, Arc<[usize]>),
    RemoveFromPlaylist(Arc<[usize]>),
    /// Takes the open playlist's gone files off it, once they are looked for again.
    RemoveGone,
    /// Of this playlist, the files still not there.
    GoneChecked(String, Vec<String>),
    /// A playlist's place in the list.
    MovePlaylist(String, usize),
    /// A right click on a playlist's row, on a folder's.
    PlaylistMenu(usize, iced::Point),
    RenamePlaylist(String),
    DeletePlaylist(String),
    ToggleSmart(String),
    AddAllFavorites(String),
    SortPlaylist(PlaylistSort),
    PlDrag(PlDrag),
    /// A play count read and the number it was asked with ([`X::plays_asked`]).
    PlaysReady(u64, Arc<Plays>),
    FolderView(bool),
    /// Play, shuffle or SMART everything in the open folder and below it: worked out on the
    /// click, not with every frame of the page.
    /// All of a folder and below it: this one, or the open one.
    PlayFolder(FolderPlay, Option<String>),
    SortFolders(FolderSort),
    MarkAlbum(String, bool),
    Period(Period),
    StatsReady(u64, Result<Arc<StatsData>, String>),
    TopTab(u8),
    TopMore,
    /// A bar of the listening chart: its numbers under the chart, or none again.
    StatsBar(i64),
    /// Plays these songs of the page from the given one.
    StatsPlay(Arc<[usize]>, usize),
    Section(Section),
    SectionBack,
    EqEnabled(bool),
    EqPreset(usize),
    EqBand(usize, i32),
    EqBass(i32),
    Preamp(i32),
    Crossfade(i32),
    /// Settings → Sound: "Volume normalization".
    NormalizeVolume(bool),
    /// Settings → Sound: "Smart crossfade".
    AdaptiveCrossfade(bool),
    HistorySwitch(bool),
    HistoryChoice(HistoryChoice),
    AskClearHistory,
    ClearHistory,
    RememberSearches(bool),
    SearchesChoice(HistoryChoice),
    AskClearSearches,
    /// The settings could not be written.
    SettingsNotSaved,
    ClearSearches,
    RemoveFolder(PathBuf),
    /// Asks before every hidden track comes back.
    AskRestoreHidden,
    RestoreHidden,
    /// Brings one hidden track back.
    RestoreTrack(String),
    HiddenMore,
    /// Opens the source code's page, or the one for reporting a problem.
    OpenWeb(&'static str),
    /// The big player's "Next" line: the queue, in the window behind it.
    OpenQueue,
    WebFailed(&'static str),
    RecentPick(String),
    RecentForget(String),
    RecentClear,
    Info(usize),
    InfoReady(u64, Box<Info>),
    EditTags(Arc<[usize]>),
    /// "Edit album": the editor over the album's tracks, the album's fields first.
    EditAlbum(Arc<[usize]>),
    EditArtist(Arc<[usize]>),
    /// Changing a cover: the editors' and a playlist's.
    Cover(super::cover_edit::Ce),
    TagsReady(u64, Result<Box<TagForm>, String>),
    BulkReady(u64, Result<Box<BulkForm>, String>),
    Input(Field, String),
    /// Typing in the lyrics' box.
    LyricsBox(iced::widget::text_editor::Action),
    BulkRemove(Field),
    BulkKeep(Field),
    Name(String),
    Submit,
    Cancel,
    Discard,
    KeepEditing,
    Saved(u64, Vec<Saved>),
    /// How many files of a save of several are done.
    BulkProgress(u64, usize),
    /// Ends a save of several files after the one being written.
    BulkStop,
    SnackAction,
    SnackGone(u64),
    /// Changes of the playlists were written, or could not be.
    ListsWritten,
    /// The analysis' status changed.
    Analysis(Box<lj_app_analysis::Status>),
    AnalysisPause(bool),
    /// Go on after a stop.
    AnalysisAgain,
    /// Try a failed file again, or all.
    AnalysisRetry(Option<String>),
    /// The same, once asked whether the pause ends too.
    AnalysisRetryPaused {
        id: Option<String>,
        go_on: bool,
    },
    /// A failed file is removed from LatentJam (hidden), from the list of those.
    AnalysisRemove(String),
    AnalysisFailures,
    /// Settings, at the analysis.
    OpenAnalysis,
    /// "Don't recommend this track" / "Recommend this track again".
    ExcludeTrack(usize),
    /// "Don't recommend this artist" / "Recommend this artist again", for this credit.
    /// "Don't recommend this artist" of a song, or lets back in every artist that hides it.
    ExcludeArtist(usize),
    /// Settings' exclusions list: let this track (by id) back in.
    IncludeTrackId(String),
    /// Settings' exclusions list: let this artist back in.
    IncludeArtist(String),
    /// Asks before every exclusion goes.
    AskClearExclusions,
    ClearExclusions,
    /// "How SMART works".
    HowSmart,
    /// "Use SMART".
    SmartEnabled(bool),
    /// "Learn from my habits".
    LearnHabits(bool),
    /// An "Artist variety" chip: shown at once, passed on once it settles.
    ArtistVariety(i32),
    /// The variety chosen at this count has stayed for the phone's 400 ms.
    VarietySettled(u64),
    /// About: open one of the licence files (`lj_platform::docs::Doc::ALL[i]`).
    OpenDoc(usize),
    /// The system could not open it.
    DocFailed,
    /// About: show the log in the system's file manager.
    ShowLog,
    /// Why it was not shown.
    LogNotShown(LogTrouble),
    /// "Show in folder": a song's file, in the system's file manager.
    ShowInFolder(PathBuf),
    /// Why it was not shown.
    FileNotShown(FileTrouble),
    /// "Add to library" for a file opened from outside.
    AddFile(super::add_file::Af),
    /// Settings → SMART's status, Rebuild and the log export.
    Smart(super::smart_page::Sp),
    /// Settings → Sound's saved equalizer presets.
    EqPresets(super::eq_presets::Ep),
}

pub struct State {
    pub stores: Stores,
    /// Every scanned file, hidden ones too.
    pub scanned: Arc<[lj_core::Track]>,
    /// The hidden tracks as Settings lists them, and how many of them it shows.
    pub hidden_rows: Vec<HiddenRow>,
    pub hidden_shown: usize,
    /// The scale of the equalizer's graph while its page is open (`eq_scale`).
    pub eq_scale: std::cell::Cell<f32>,
    pub plays: Arc<Plays>,
    pub autos: Vec<AutoPlaylist>,
    /// The library, the plays and the hearts they were made of.
    autos_of: Option<(std::sync::Weak<Lib>, Arc<Plays>, Vec<String>)>,
    pub dialog: Option<Dialog>,
    pub snack: Option<Snack>,
    /// An "Artist variety" chosen but not settled yet (shown at once).
    pub variety: Option<i32>,
    variety_id: u64,
    next: u64,
    pub stats: Option<Result<Arc<StatsData>, String>>,
    pub period: Period,
    pub(crate) stats_for: u64,
    pub top_tab: u8,
    pub top_more: bool,
    /// The chart's bar whose numbers are shown.
    pub stats_bar: Option<i64>,
    pub section: Section,
    /// In a narrow window: a section is open (else the list of sections).
    pub section_open: bool,
    /// The row lifted on a playlist's page.
    pub pl_drag: Option<usize>,
    /// The playlist lifted on the Playlists page, by its id: others may come before it meanwhile.
    pub pl_lifted: Option<String>,
    /// Settings' excluded tracks by title, and the exclusions and the library they are of.
    pub exclusion_rows: std::cell::RefCell<ExclusionRows>,
    /// What the Playlists page's rows say.
    pub playlist_summaries: std::cell::RefCell<crate::views::playlists::Summaries>,
    /// The scan `scanned` is from (`scan_generation` then).
    pub scanned_by: u64,
    /// Libraries begun to be built (`Lib::build`).
    pub library_builds: u64,
    /// Playlist files read while a dialog that `holds_work` was open: offered once it closes.
    pub m3u_held: Option<Arc<super::m3u::Offer>>,
    /// For each row of a playlist page, its place in the playlist's own order.
    pub pl_positions: Vec<usize>,
    /// The playlist's tracks whose files are gone, as the last scan saw; not the hidden ones,
    /// nor those of a folder that is away.
    pub pl_gone: Vec<String>,
    pub(super) dialog_for: u64,
    /// A playlist cover being picked or stored.
    pub cover_edit: super::cover_edit::CoverState,
    pub folder_tree: Option<(FolderSort, SongSortDirection, Arc<FolderTree>)>,
    /// The folder the Folders page shows (the tree's root, or the open folder).
    pub folder: Option<Arc<FolderNode>>,
    /// A scan finished in this session: the library is known, the analysis may start.
    pub scanned_once: bool,
    /// What the last scan could see (`lj_core::reach`): which tracks it did not find are gone,
    /// and which folders were away. Nothing is vouched for before a scan of this session.
    pub scan_reach: Arc<lj_core::ScanReach>,
    /// The analysis as last read.
    pub analysis: lj_app_analysis::Status,
    /// The window is on screen (macOS hides it on close): the analysis line is refreshed only
    /// then.
    pub window_shown: Arc<std::sync::atomic::AtomicBool>,
    /// About's licence files where this copy has them (`lj_platform::docs::Doc::ALL` order);
    /// looked up once: a few file checks.
    pub docs: [Option<PathBuf>; 5],
    /// Files dropped on the window and not taken yet (`M3::DropsDone`).
    pub dropped: Vec<PathBuf>,
    /// Playlist files that came while the library was being read: they are looked up once it is
    /// here (`LibraryReady`).
    pub m3u_waiting: Vec<PathBuf>,
    /// Exports whose songs were not all known yet, for the same moment.
    pub m3u_exports_waiting: Vec<(Arc<super::m3u::Asked>, PathBuf)>,
    /// Files "Add to library" was asked for before the first scan ended, or whose question found
    /// a dialog open (`held_file`).
    pub add_waiting: Vec<PathBuf>,
    /// The library was last built while the hidden tracks could not be read (never read in this
    /// run): the listener was told so once (`hidden_unreadable`), not at every rebuild.
    pub hidden_unread_said: bool,
    /// The same for the exclusions (`exclusions_unreadable`).
    pub exclusions_unread_said: bool,
    /// These words, to tell once the message in hand is dealt with: its own line, with its Undo,
    /// comes first and does not cover them.
    pub(super) unread_notice: Option<String>,
    /// [`App::settle_playlist_orders`] ran.
    orders_settled: bool,
    /// The "Clear history" sent to the player and not answered yet (the number it carries):
    /// what the window shows of the history is cleared only once the player says it cleared
    /// ([`lj_player::PlayerState::history_clearing`]).
    pub clearing_history: Option<u64>,
    /// The last "Clear history" left something behind ([`ClearOutcome::Partly`]): it can be asked
    /// for again though the history is empty.
    pub history_left: bool,
    /// The number of the last play count read asked for ([`App::load_plays`]): an answer of an
    /// earlier one (started before a "Clear history", say) is dropped, never shown over it.
    pub plays_asked: u64,
    /// The history, the day and the zone the open page was last read for
    /// ([`App::load_history`]).
    pub(super) history_read: Option<super::foryou::Visit>,
    /// The player's error the listener was last told of ([`App::tell_player_error`]), as it
    /// was keyed: told once, not again at every state until it changes or clears.
    pub error_told: Option<String>,
    /// The line last said of a single song that failed.
    file_told: Option<String>,
    /// Settings → SMART's status and tools.
    pub smart: super::smart_page::SmartPage,
    /// Settings → Sound's saved equalizer presets.
    pub eq_presets: super::eq_presets::EqPresets,
    /// "Delete from device": the Trash files go to.
    pub delete: super::delete::DeleteState,
}

impl State {
    pub fn open(data: &Path) -> State {
        let stores = Stores::open(data);
        super::coverpick::sweep_orphan_playlist_covers(
            data,
            stores.playlist_cover_refs(),
            super::clock::Clock::system().now_ms(),
        );
        State {
            stores,
            scanned: Arc::from(Vec::new()),
            hidden_rows: Vec::new(),
            exclusion_rows: Default::default(),
            hidden_shown: HIDDEN_STEP,
            eq_scale: std::cell::Cell::new(EQ_SCALE_MIN),
            plays: Arc::new(Plays::default()),
            autos: Vec::new(),
            autos_of: None,
            dialog: None,
            snack: None,
            variety: None,
            variety_id: 0,
            next: 1,
            stats: None,
            period: Period::Month,
            stats_for: 0,
            top_tab: 0,
            top_more: false,
            stats_bar: None,
            section: Section::Appearance,
            section_open: false,
            pl_drag: None,
            pl_lifted: None,
            playlist_summaries: Default::default(),
            scanned_by: 0,
            library_builds: 0,
            m3u_held: None,
            pl_positions: Vec::new(),
            pl_gone: Vec::new(),
            dialog_for: 0,
            cover_edit: Default::default(),
            folder_tree: None,
            folder: None,
            scanned_once: false,
            scan_reach: Arc::new(lj_core::ScanReach::nowhere()),
            analysis: lj_app_analysis::Status {
                state: lj_app_analysis::State::WaitingForLibrary,
                done: 0,
                total: 0,
                eta_minutes: None,
                slower: None,
                failures: Vec::new(),
            },
            window_shown: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            docs: {
                let models = lj_app_analysis::locate_models();
                lj_platform::docs::Doc::ALL.map(|d| lj_platform::docs::find(d, models.as_deref()))
            },
            dropped: Vec::new(),
            m3u_waiting: Vec::new(),
            m3u_exports_waiting: Vec::new(),
            add_waiting: Vec::new(),
            hidden_unread_said: false,
            exclusions_unread_said: false,
            unread_notice: None,
            orders_settled: false,
            clearing_history: None,
            history_left: false,
            plays_asked: 0,
            history_read: None,
            error_told: None,
            file_told: None,
            smart: Default::default(),
            eq_presets: Default::default(),
            delete: Default::default(),
        }
    }

    pub(super) fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

pub fn folder_sort_name(f: FolderSort) -> &'static str {
    match f {
        FolderSort::Name => "name",
        FolderSort::Recent => "recent",
        FolderSort::Modified => "modified",
    }
}

pub fn folder_sort_of(name: &str) -> FolderSort {
    match name {
        "recent" => FolderSort::Recent,
        "modified" => FolderSort::Modified,
        _ => FolderSort::Name,
    }
}

pub fn playlist_sort_label(p: PlaylistSort) -> &'static str {
    match p {
        PlaylistSort::Custom => s::sort_custom(),
        PlaylistSort::Recent => s::sort_date_added(),
        PlaylistSort::Title => s::sort_title(),
        PlaylistSort::Artist => s::sort_artist(),
        PlaylistSort::Album => s::sort_album(),
        PlaylistSort::Duration => s::sort_duration(),
        PlaylistSort::Plays => s::sort_plays(),
    }
}

/// The rows, and the exclusions (`Stores::exclusions_revision`) and the library (`Lib::build`)
/// they are of.
pub type ExclusionRows = (Option<(u64, u64)>, Vec<HiddenRow>);

/// A hidden track in Settings' list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenRow {
    pub id: String,
    pub title: String,
    /// Empty where it is not known: the file is away, or carries no artist.
    pub artist: String,
}

/// Every folder that holds tracks itself, by name and then by path, as the phone's list of folders
/// (LibraryCatalog.kt). Names with nothing to sort by stay last from Z to A too.
fn flat_folders(tree: &FolderTree, dir: SongSortDirection) -> Vec<Arc<FolderNode>> {
    use lj_library::song_sorting::{bucket, sort_key};
    fn walk(n: &Arc<FolderNode>, out: &mut Vec<Arc<FolderNode>>) {
        if !n.tracks.is_empty() && !n.path.is_empty() {
            out.push(n.clone());
        }
        for c in &n.folders {
            walk(c, out);
        }
    }
    let mut nodes = Vec::new();
    walk(&tree.root, &mut nodes);
    let mut keyed: Vec<(String, String, Arc<FolderNode>)> = nodes
        .into_iter()
        .map(|n| (sort_key(Some(n.name())), sort_key(Some(&n.path)), n))
        .collect();
    let compare = lj_library::kt::compare_utf16;
    keyed.sort_by(|a, b| compare(&a.0, &b.0).then_with(|| compare(&a.1, &b.1)));
    let nodes = keyed.into_iter().map(|(_, _, n)| n);
    if dir == SongSortDirection::Ascending {
        return nodes.collect();
    }
    let (mut named, unnamed): (Vec<_>, Vec<_>) = nodes.partition(|n| bucket(Some(n.name())) != "?");
    named.reverse();
    named.extend(unnamed);
    named
}

/// How many hidden tracks the list shows at first, and more at each "Show more".
pub const HIDDEN_STEP: usize = 100;

/// The hidden tracks (or those left out of SMART) by title; one whose file the last scan did not see, by its file's name.
pub fn hidden_rows(scanned: &[lj_core::Track], hidden: &BTreeSet<String>) -> Vec<HiddenRow> {
    if hidden.is_empty() {
        return Vec::new();
    }
    let known: HashMap<&str, &lj_core::Track> = (scanned.iter())
        .filter(|t| hidden.contains(&t.id.0))
        .map(|t| (t.id.0.as_str(), t))
        .collect();
    let mut rows: Vec<HiddenRow> = (hidden.iter())
        .map(|id| match known.get(id.as_str()) {
            Some(t) => HiddenRow {
                id: id.clone(),
                title: t.title.clone(),
                artist: t.credit_line(),
            },
            None => HiddenRow {
                id: id.clone(),
                title: lj_core::pathcodec::name_in_id(id).unwrap_or_else(|| id.clone()),
                artist: String::new(),
            },
        })
        .collect();
    rows.sort_by_cached_key(|r| lj_library::song_sorting::sort_key(Some(&r.title)));
    rows
}

/// The equalizer graph's smallest scale and its steps, in dB either way (`BandCurve`).
pub const EQ_SCALE_MIN: f32 = 12.0;
const EQ_SCALE_STEP: f32 = 6.0;

/// The scale for a curve reaching `peak` dB: it steps up as the curve grows and stays there,
/// never shrinking under the pointer that moves a slider back; a flat curve starts it over.
pub fn eq_scale(held: f32, peak: f32) -> f32 {
    if peak < 0.05 {
        return EQ_SCALE_MIN;
    }
    held.max((peak / EQ_SCALE_STEP).ceil() * EQ_SCALE_STEP)
}

pub fn auto_name(k: AutoPlaylistKind) -> &'static str {
    match k {
        AutoPlaylistKind::Favorites => s::auto_favorites(),
        AutoPlaylistKind::RecentlyAdded => s::auto_recently_added(),
        AutoPlaylistKind::MostPlayed => s::auto_most_played(),
        AutoPlaylistKind::RecentlyPlayed => s::auto_recently_played(),
    }
}

/// Runs `f` on a thread of its own and delivers its result as a message.
pub fn run_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    to: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    blocking(f, to)
}

impl App {
    /// [`run_blocking`] for work on music files: the end of the program waits for it. `f` is
    /// given what says whether the program is ending, and then begins no further file; `words` is
    /// what the next start says of it when the window is no longer there to.
    pub(super) fn run_writing<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Writing) -> T + Send + 'static,
        words: impl FnOnce(&T) -> Option<String> + Send + 'static,
        to: impl Fn(T) -> Message + Send + 'static,
    ) -> Task<Message> {
        let Some(job) = self.deps.writing.begin() else {
            return Task::none();
        };
        let data = self.deps.dirs.data.clone();
        blocking(
            move || {
                let done = f(job.writing());
                job.done(&data, || words(&done));
                done
            },
            to,
        )
    }

    /// What the last run's work on music files had to say once its window was gone.
    pub(super) fn tell_last_words(&mut self) -> Task<Message> {
        match crate::writing::take_last_words(&self.deps.dirs.data) {
            Some(words) => self.tell(words),
            None => Task::none(),
        }
    }

    /// Saves the settings and tells the listener when they could not be written: a switch that
    /// keeps something private must not come back at the next start unsaid.
    pub(super) fn save_settings_or_tell(&self) -> Task<Message> {
        let data = self.deps.dirs.data.clone();
        self.settings.save(&data);
        blocking(
            move || Settings::wait_saved(&data),
            |saved| {
                if saved {
                    Message::Nothing
                } else {
                    xm(X::SettingsNotSaved)
                }
            },
        )
    }
}

fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    to: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::perform(rx, move |r| match r {
        Ok(v) => to(v),
        Err(_) => Message::Nothing,
    })
}

/// Why "Show log" showed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogTrouble {
    /// Neither a log of this run nor the folder it would be in.
    Missing,
    /// The file manager could not be opened; what it was to show.
    NotOpened(PathBuf),
}

impl LogTrouble {
    pub fn words(&self) -> String {
        match self {
            LogTrouble::Missing => s::log_missing().to_string(),
            LogTrouble::NotOpened(path) => crate::i18n::fmt(
                crate::i18n::tmpl::log_show_failed(),
                &[&path.to_string_lossy()],
            ),
        }
    }
}

/// Shows this run's log, or else the folder of the logs, through `show` (the system's file
/// manager). The log is neither read nor changed.
fn show_log(
    cache: &Path,
    show: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<(), LogTrouble> {
    let path = lj_platform::log::to_show(cache).ok_or(LogTrouble::Missing)?;
    show(&path).map_err(|e| {
        eprintln!("[ui] the log could not be shown: {e}");
        LogTrouble::NotOpened(path)
    })
}

/// Why "Show in folder" showed nothing, with the song's file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTrouble {
    /// Nothing is there now: deleted, moved, or its drive is away.
    Missing(PathBuf),
    /// The file manager could not be opened.
    NotOpened(PathBuf),
}

impl FileTrouble {
    pub fn words(&self) -> String {
        use crate::i18n::tmpl;
        let (words, path) = match self {
            FileTrouble::Missing(path) => (tmpl::file_not_found(), path),
            FileTrouble::NotOpened(path) => (tmpl::file_show_failed(), path),
        };
        crate::i18n::fmt(words, &[&path.to_string_lossy()])
    }
}

/// Shows `path` selected in its folder through `show` (the system's file manager).
fn show_file(
    path: PathBuf,
    show: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<(), FileTrouble> {
    show(&path).map_err(|e| {
        eprintln!("[ui] a song's file could not be shown: {e}");
        if e.kind() == std::io::ErrorKind::NotFound && !path.exists() {
            FileTrouble::Missing(path)
        } else {
            FileTrouble::NotOpened(path)
        }
    })
}

fn xm(x: X) -> Message {
    Message::X(x)
}

/// The size of a file in words: "34.2 MB".
pub fn size_words(bytes: u64) -> String {
    s::size_words(bytes)
}

/// "FLAC · 1 010 kbps · 34.2 MB": the bitrate is the file's size over its length.
pub fn format_line(kind: &str, bytes: u64, duration_ms: i64) -> String {
    let mut facts = vec![kind.to_string()];
    if duration_ms > 0 {
        let kbps = (bytes as f64 * 8.0 / (duration_ms as f64 / 1000.0) / 1000.0).round() as u64;
        facts.push(s::kbps_words(&group_thousands(kbps)));
    }
    facts.push(size_words(bytes));
    crate::i18n::dots(&facts)
}

fn group_thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

fn kind_of(t: &lj_tags::TagSnapshot, path: &Path) -> String {
    use lj_tags::TagFormat as F;
    match t.format {
        F::Mp3 => "MP3".into(),
        F::Flac => "FLAC".into(),
        F::Opus => "Opus".into(),
        F::Vorbis => "Ogg Vorbis".into(),
        F::Mp4 => path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_else(|| "MP4".into()),
        // "Matroska" or "WebM"; "WAV" or "AIFF".
        F::Matroska | F::Riff => t.version.clone(),
    }
}

/// Reads what Information shows (on a thread).
fn read_info(t: Arc<lj_core::Track>, plays: Option<i32>) -> Info {
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    let snap = tagform::read(&t.path).ok();
    let facts = lj_tags::FileSource::open(&t.path)
        .ok()
        .and_then(|src| lj_tags::read_facts(&src));
    let or_not = |v: Option<String>| v.filter(|x| !x.trim().is_empty());
    if let Some(a) = or_not(t.album.clone()) {
        rows.push((s::info_album(), a));
    }
    if let Some(a) = or_not(t.album_artist.clone()) {
        rows.push((s::info_album_artist(), a));
    }
    if let Some(g) = or_not(t.genre.clone()) {
        rows.push((s::info_genre(), g));
    }
    if let Some(y) = t.year {
        rows.push((s::info_year(), y.to_string()));
    }
    if let Some(oy) = facts.as_ref().and_then(|f| f.original_year) {
        if Some(oy) != t.year {
            rows.push((s::info_first_released(), oy.to_string()));
        }
    }
    if t.duration_ms > 0 {
        rows.push((s::info_duration(), s::time(t.duration_ms as i64)));
    }
    let kind = snap
        .as_ref()
        .map(|sn| kind_of(sn, &t.path))
        .unwrap_or_else(|| {
            t.path
                .extension()
                .map(|e| e.to_string_lossy().to_uppercase())
                .unwrap_or_default()
        });
    rows.push((
        s::info_format(),
        format_line(&kind, t.file_size, t.duration_ms as i64),
    ));
    rows.push((s::info_file(), t.path.display().to_string()));
    rows.push((
        s::info_plays(),
        match plays {
            Some(n) if n > 0 => n.to_string(),
            _ => s::info_not_played().to_string(),
        },
    ));
    if let Some(l) = super::lyrics::for_panel(&t.path) {
        rows.push((s::info_lyrics(), l.text().trim().to_string()));
    }
    Info {
        song: t,
        rows,
        loading: false,
    }
}

impl App {
    /// The library ids of songs.
    pub fn ids(&self, songs: &[usize]) -> Vec<String> {
        songs
            .iter()
            .filter_map(|&i| self.lib.core.get(i).map(|t| t.id.0.clone()))
            .collect()
    }

    /// Reads the play counts off the window's thread; only the last asked for is shown.
    pub fn load_plays(&mut self) -> Task<Message> {
        self.x.plays_asked += 1;
        let asked = self.x.plays_asked;
        let dir = self.deps.dirs.data.clone();
        blocking(
            move || Arc::new(Plays::read(&dir)),
            move |p| xm(X::PlaysReady(asked, p)),
        )
    }

    /// The scanned files less the hidden ones, built into a new library off the window's thread.
    pub fn rebuild_library(&mut self) -> Task<Message> {
        // A list that could not be read at the start is tried again now (a rebuild is a natural
        // moment; nothing is read for a list already known).
        self.x.stores.retry_unknown();
        // Hidden tracks never read in this run: an empty list would show them, have them
        // analysed and let SMART queue them as if they had never been removed. The library shows
        // them for now (nothing of the listener's is hidden without a word), the analysis and
        // SMART are not given this library until the list reads, and the listener is told.
        let hidden_known = self.x.stores.hidden_known;
        let mut unread = Vec::new();
        if hidden_known {
            self.x.hidden_unread_said = false;
        } else if !std::mem::replace(&mut self.x.hidden_unread_said, true) {
            eprintln!("[ui] hidden tracks not read: the analysis and SMART wait for them");
            unread.push(s::hidden_unreadable());
        }
        // SMART does not know what to leave out: the listener is told once, while it is on.
        if self.x.stores.exclusions_known {
            self.x.exclusions_unread_said = false;
        } else if self.settings.smart_enabled
            && !std::mem::replace(&mut self.x.exclusions_unread_said, true)
        {
            eprintln!("[ui] SMART exclusions not read: SMART does not know them");
            unread.push(s::exclusions_unreadable());
        }
        if !unread.is_empty() {
            self.x.unread_notice = Some(unread.join("\n"));
        }
        let scanned = self.x.scanned.clone();
        self.x.hidden_rows = hidden_rows(&self.x.scanned, &self.x.stores.hidden_set);
        let mut hidden = self.x.stores.hidden_set.clone();
        // A file caught mid-replace is not played until it is finished (`withoutFilesUnderRepair`),
        // nor queued by SMART, nor analysed: part of its bytes are new and part old.
        hidden.extend(self.interrupted.repairing());
        // The analysis gets every scanned file (hidden ones keep their analysis but are not
        // analysed), once a scan of this session has finished. Rows of files no longer there are
        // dropped only where the scan itself saw that they are gone (`ScanReach`): a drive
        // unplugged, unmounted or come back since is not a deletion, and neither is a folder
        // taken off the list.
        if self.x.scanned_once && hidden_known {
            self.deps.analysis.set_library(
                self.x.scanned.clone(),
                hidden.iter().cloned(),
                (*self.x.scan_reach).clone(),
            );
        }
        // SMART reads the same list (shared, not copied) as soon as there is one: before the
        // first scan of this session it is the one remembered from the last.
        if hidden_known && (!self.x.scanned.is_empty() || self.x.scanned_once) {
            // Before the first scan of this session the reach vouches for nothing.
            self.deps.smart.set_library(
                self.x.scanned.clone(),
                hidden.iter().cloned().collect(),
                (*self.x.scan_reach).clone(),
            );
        }
        let marks: HashSet<String> = self.settings.album_folders.iter().cloned().collect();
        // The scan these files are from, not one that runs now: a song hidden meanwhile does not
        // end it.
        let g = self.x.scanned_by;
        self.x.library_builds += 1;
        let number = self.x.library_builds;
        blocking(
            move || {
                // The player gets the same list when the library is ready (`LibraryReady`).
                let tracks: Arc<[lj_core::Track]> = if hidden.is_empty() {
                    scanned
                } else {
                    scanned
                        .iter()
                        .filter(|t| !hidden.contains(&t.id.0))
                        .cloned()
                        .collect()
                };
                // Without the list of artists a credit is split at semicolons only.
                let entities = super::search::entities();
                let known =
                    |name: &str| (entities.as_ref()).is_some_and(|e| !e.resolve(name).is_empty());
                let known = entities
                    .is_some()
                    .then_some(&known as &dyn Fn(&str) -> bool);
                let mut lib = Lib::build_with(tracks, &marks, known);
                lib.build = number;
                let lib = Arc::new(lib);
                // The build's scratch (descriptors, keys, maps) is freed by now.
                crate::prio::give_back_freed_memory();
                lib
            },
            move |lib| Message::LibraryReady(g, lib),
        )
    }

    /// A snackbar without Undo.
    pub(super) fn show_snack(&mut self, text: String) -> Task<Message> {
        self.snack(text, None)
    }

    /// A snackbar the listener must not miss (what the start finished, a save that failed): put
    /// below the one still showing, not over it, so neither goes unseen; that one keeps its Undo,
    /// and the two stay their full time from now. Words already showing are not said twice.
    pub(super) fn tell(&mut self, text: String) -> Task<Message> {
        match self.x.snack.take() {
            Some(showing) if format!("\n{}\n", showing.text).contains(&format!("\n{text}\n")) => {
                self.x.snack = Some(showing);
                Task::none()
            }
            Some(showing) => {
                let text = format!("{}\n{text}", showing.text);
                self.snack_again(text, showing)
            }
            None => self.show_snack(text),
        }
    }

    /// How a job ended (an export, a delete): in place of the words showing, unless those hold
    /// an Undo, the only way back to what was removed. Then below them, as [`App::tell`].
    pub(super) fn tell_result(&mut self, text: String) -> Task<Message> {
        match &self.x.snack {
            Some(showing) if showing.undo.is_some() => self.tell(text),
            _ => self.show_snack(text),
        }
    }

    /// `showing` with other words: its Undo, and the change it speaks of, stay.
    fn snack_again(&mut self, text: String, showing: Snack) -> Task<Message> {
        let task = self.snack(text, showing.undo);
        if let Some(snack) = &mut self.x.snack {
            snack.edit = showing.edit;
        }
        task
    }

    /// A change of the listener's lists was not written: nothing changed on screen, and the
    /// listener hears it in the phone's words (App.kt, `settings_library_manage_failed`).
    pub(super) fn not_saved(&mut self, what: &str, e: &std::io::Error) -> Task<Message> {
        eprintln!("[ui] {what} not saved: {e}");
        self.tell(s::manage_failed().to_string())
    }

    pub(crate) fn snack(&mut self, text: String, undo: Option<Undo>) -> Task<Message> {
        let id = self.x.id();
        self.x.snack = Some(Snack {
            id,
            text,
            undo,
            edit: None,
        });
        blocking(
            move || std::thread::sleep(std::time::Duration::from_secs(6)),
            move |_| xm(X::SnackGone(id)),
        )
    }

    /// A snackbar about the change of the playlists just made: should its writing fail, the
    /// words go ([`App::lists_written`]).
    pub(super) fn snack_of_edit(&mut self, text: String, undo: Option<Undo>) -> Task<Message> {
        let task = self.snack(text, undo);
        if let Some(snack) = &mut self.x.snack {
            snack.edit = self.x.stores.last_edit();
        }
        task
    }

    /// Changes of the playlists are in their file, or could not be written: then the window shows
    /// what the file holds again, and says so.
    pub(super) fn lists_written(&mut self) -> Task<Message> {
        let (written, other) = self.x.stores.take_written();
        if other && matches!(self.page, Page::Playlists | Page::Playlist(_)) {
            self.list.sel.clear();
            self.rebuild();
        }
        let tasks: Vec<Task<Message>> = written.into_iter().map(|w| self.edit_written(w)).collect();
        Task::batch(tasks)
    }

    /// Waits until the playlists are written, and hears how it went.
    #[cfg(test)]
    pub(crate) fn settle_lists(&mut self) {
        self.x.stores.wait_written();
        let _ = self.lists_written();
    }

    fn edit_written(&mut self, w: Written) -> Task<Message> {
        let its_words =
            |snack: &Option<Snack>| (snack.as_ref()).is_some_and(|s| s.edit == Some(w.number));
        let why = match (w.result, &*w.edit) {
            (Err(e), _) => e,
            // Changed in the file by someone else: what was removed is not put back over that,
            // and a new playlist does not take the place of one that has its id.
            (Ok(Done::No), Edit::PutBack(..) | Edit::Create { .. }) => "changed since".into(),
            (Ok(done), edit) => {
                // Nothing when its playlist is gone from the file.
                let saved = done != Done::No;
                if its_words(&self.x.snack) {
                    if let Some(snack) = &mut self.x.snack {
                        snack.edit = None;
                        // Undo gives back what the file held.
                        match (&mut snack.undo, done) {
                            (Some(Undo::Removed(_, was)), Done::Removed(change)) => *was = change,
                            (Some(Undo::Playlist(was, place)), Done::Deleted(playlist, at)) => {
                                (*was, *place) = (playlist, at);
                            }
                            _ => {}
                        }
                    }
                }
                self.playlist_cover_written(edit, saved);
                return Task::none();
            }
        };
        if its_words(&self.x.snack) {
            // What was told below its words stays.
            let told = self.x.snack.take();
            if let Some((_, rest)) = told.as_ref().and_then(|s| s.text.split_once('\n')) {
                self.x.snack = told.as_ref().map(|s| Snack {
                    id: s.id,
                    text: rest.to_string(),
                    undo: None,
                    edit: None,
                });
            }
        }
        let e = std::io::Error::other(why);
        match &*w.edit {
            Edit::Artwork { .. } => {
                eprintln!("[ui] playlist cover not saved: {e}");
                self.playlist_cover_written(&w.edit, false);
                self.tell_result(s::playlist_cover_error().to_string())
            }
            // The dialog comes back with the name typed, and says so.
            Edit::Create { new, named: true } if self.x.dialog.is_none() && !new.is_empty() => {
                eprintln!("[ui] playlist not created: {e}");
                self.x.dialog = Some(Dialog::Name {
                    rename: None,
                    songs: new[0].track_ids.clone(),
                    value: new[0].name.clone(),
                    failed: true,
                });
                operation::focus(DIALOG_FIELD)
            }
            Edit::Rename { id, name } if self.x.dialog.is_none() => {
                eprintln!("[ui] playlist not renamed: {e}");
                self.x.dialog = Some(Dialog::Name {
                    rename: Some(id.clone()),
                    songs: Vec::new(),
                    value: name.clone(),
                    failed: true,
                });
                operation::focus(DIALOG_FIELD)
            }
            // It was open: there it is again.
            Edit::Delete { id, open: true } if self.page == Page::Playlists => {
                let back = self.go_to(Page::Playlist(PlRef::User(id.clone())));
                Task::batch([back, self.not_saved("playlist", &e)])
            }
            _ => self.not_saved("playlist", &e),
        }
    }

    /// The automatic playlists made anew when the library, the plays or the hearts changed since
    /// they were made: they hold every song.
    fn refresh_autos(&mut self) {
        let plays = &self.x.plays;
        let favorites = &self.x.stores.favorite_list;
        if (self.x.autos_of.as_ref()).is_some_and(|(lib, of, hearts)| {
            std::ptr::eq(lib.as_ptr(), Arc::as_ptr(&self.lib))
                && Arc::ptr_eq(of, plays)
                && hearts == favorites
        }) {
            return;
        }
        let made_of = (Arc::downgrade(&self.lib), plays.clone(), favorites.clone());
        let counts: Vec<(lj_library::TrackId, i32)> = plays
            .count
            .iter()
            .map(|(k, v)| (lj_library::TrackId::new(k.clone()), *v))
            .collect();
        let last: Vec<(lj_library::TrackId, i64)> = plays
            .last
            .iter()
            .map(|(k, v)| (lj_library::TrackId::new(k.clone()), *v))
            .collect();
        let favs: Vec<lj_library::TrackId> = self
            .x
            .stores
            .favorite_list
            .iter()
            .map(|f| lj_library::TrackId::new(f.clone()))
            .collect();
        self.x.autos = lj_library::auto_playlists::build(&self.lib.tracks, &counts, &last, &favs);
        self.x.autos_of = Some(made_of);
    }

    /// A song's artists as SMART knows them; `None` when it names none.
    pub(super) fn credit_of(&self, song: usize) -> Option<String> {
        let t = self.lib.core.get(song)?;
        Some(t.artist_line()).filter(|a| !a.trim().is_empty())
    }

    /// The credit of a song in the player as its tags write it: the library's, else the player's
    /// own.
    pub fn credit_of_row<'a>(&'a self, t: &'a lj_player::TrackDescriptor) -> &'a str {
        let own = self.lib.by_id.get(&t.id.0).map(|&i| self.lib.artist(i));
        own.filter(|a| !a.is_empty())
            .or(t.artist.as_deref())
            .unwrap_or(s::unknown_artist())
    }

    /// The excluded artists that keep this song out of SMART: "Queen" hides "Queen, David
    /// Bowie" too, by SMART's own test.
    pub(super) fn artists_hiding(&self, song: usize) -> Vec<String> {
        let (Some(t), Some(credit)) = (self.lib.core.get(song), self.credit_of(song)) else {
            return Vec::new();
        };
        if self.x.stores.exclusions.artists.is_empty() {
            return Vec::new();
        }
        let found = self.deps.smart.artists_hiding(&t.id.0);
        self.x.stores.artists_hiding(&credit, found)
    }

    pub fn auto(&self, k: AutoPlaylistKind) -> Option<&AutoPlaylist> {
        self.x.autos.iter().find(|a| a.kind == k)
    }

    /// The order of the playlist page shown; `None` for the pages with one order only (the
    /// automatic playlists but Favorites) and for any other page.
    pub fn playlist_sort(&self) -> Option<(PlaylistSort, SongSortDirection)> {
        let orders = &self.settings.playlist_orders;
        match &self.page {
            Page::Playlist(PlRef::User(id)) => Some(orders.playlist(id)),
            Page::Playlist(PlRef::Auto(AutoPlaylistKind::Favorites)) => Some(orders.favorites()),
            _ => None,
        }
    }

    /// Remembers `order` for the playlist page shown.
    fn set_playlist_sort(&mut self, order: (PlaylistSort, SongSortDirection)) {
        let orders = &mut self.settings.playlist_orders;
        match &self.page {
            Page::Playlist(PlRef::User(id)) => orders.set_playlist(id, order),
            Page::Playlist(PlRef::Auto(AutoPlaylistKind::Favorites)) => orders.set_favorites(order),
            _ => return,
        }
        self.settings.save(&self.deps.dirs.data);
        self.rebuild();
    }

    /// The first time a playlist opens in this run: the one order of an earlier version goes to
    /// each playlist, and the orders of playlists that are gone are forgotten (not when one is
    /// deleted: Undo finds its order as it was).
    pub(super) fn settle_playlist_orders(&mut self) {
        let stores = &self.x.stores;
        if self.x.orders_settled || !stores.playlists_known {
            return;
        }
        self.x.orders_settled = true;
        let ids = || stores.playlist_list.iter().map(|p| p.id.as_str());
        let mut changed = self.settings.share_out_playlist_order(ids());
        if stores.playlists_complete() {
            changed |= self.settings.playlist_orders.retain(ids());
        }
        if changed {
            self.settings.save(&self.deps.dirs.data);
        }
    }

    pub fn folder_sort(&self) -> (FolderSort, SongSortDirection) {
        (
            folder_sort_of(&self.settings.folder_sort),
            super::library::direction(self.settings.folder_desc),
        )
    }

    /// The order of the folders themselves: a date orders their tracks and leaves them A to Z
    /// (`folderNamesDirection`).
    pub fn folder_names_direction(&self) -> SongSortDirection {
        match self.folder_sort() {
            (FolderSort::Name, dir) => dir,
            _ => SongSortDirection::Ascending,
        }
    }

    /// The playlist entries among `ids` that are gone from this computer
    /// (`unavailablePlaylistEntries`): only a finished scan can say so, and only of places it
    /// saw. A playlist keeps them, so a file that comes back returns to its place.
    fn gone_from(&self, ids: &[String]) -> Vec<String> {
        if !self.x.scanned_once || !self.x.stores.hidden_known || self.x.scanned.is_empty() {
            return Vec::new();
        }
        let repairing: HashSet<String> = self.interrupted.repairing().into_iter().collect();
        let mut seen = HashSet::new();
        (ids.iter())
            .filter(|id| !self.lib.by_id.contains_key(id.as_str()))
            .filter(|id| !self.x.stores.hidden_set.contains(*id) && !repairing.contains(*id))
            .filter(|id| self.x.scan_reach.vouches_gone(id) && seen.insert(id.as_str()))
            .cloned()
            .collect()
    }

    /// Every song of a folder and below it, in the order the folder plays; of the open one
    /// without a key. A row of the flat list stands for the folder's own songs only.
    pub fn folder_songs(&mut self, key: Option<&str>) -> Arc<[usize]> {
        if let (Some(k), true, Page::Folders) = (key, self.settings.folders_as_list, &self.page) {
            let tree = self.tree();
            let tracks = tree.node(k).map_or(&[][..], |n| &n.tracks);
            return self.lib.indices(tracks).into();
        }
        let node = match key {
            Some(k) => self.tree().node(k).cloned(),
            None => self.x.folder.clone(),
        };
        let dir = self.folder_names_direction();
        let tracks = node.map(|n| n.all_tracks(dir)).unwrap_or_default();
        self.lib.indices(&tracks).into()
    }

    pub(super) fn tree(&mut self) -> Arc<FolderTree> {
        let (by, dir) = self.folder_sort();
        if by == FolderSort::Name && dir == SongSortDirection::Ascending {
            return self.lib.tree.clone();
        }
        if let Some((b, d, t)) = &self.x.folder_tree {
            if *b == by && *d == dir {
                return t.clone();
            }
        }
        let t = Arc::new(FolderTree::build_with(
            &self.lib.tracks,
            &*by.track_order(dir),
        ));
        self.x.folder_tree = Some((by, dir, t.clone()));
        t
    }

    /// Sections of the round-two pages; `None` for the others.
    pub(super) fn x_sections(&mut self) -> Option<Sections<usize>> {
        let one = |songs: Vec<usize>| Sections::from_groups(vec![(String::new(), songs)]);
        match self.page.clone() {
            Page::Playlists => {
                self.refresh_autos();
                Some(Sections::default())
            }
            Page::Playlist(r) => {
                if matches!(r, PlRef::Auto(_)) {
                    self.refresh_autos();
                }
                self.settle_playlist_orders();
                let order = self.playlist_sort();
                let sortable = order.is_some();
                let (by, dir) =
                    order.unwrap_or((PlaylistSort::Custom, SongSortDirection::Ascending));
                let plays = self.x.plays.clone();
                let count = |id: &lj_library::TrackId| plays.count.get(&id.0).copied().unwrap_or(0);
                let (stored, newest_first, positions): (Vec<lj_library::Track>, bool, Vec<usize>) =
                    match &r {
                        PlRef::User(id) => match self.x.stores.playlist(id) {
                            Some(pl) => {
                                let ids = if by == PlaylistSort::Recent {
                                    &pl.added_track_ids
                                } else {
                                    &pl.track_ids
                                };
                                let mut tracks = Vec::new();
                                let mut pos = Vec::new();
                                for (k, id) in ids.iter().enumerate() {
                                    if let Some(&i) = self.lib.by_id.get(id) {
                                        tracks.push(self.lib.tracks[i].clone());
                                        pos.push(k);
                                    }
                                }
                                self.x.pl_gone = self.gone_from(&pl.track_ids);
                                (tracks, false, pos)
                            }
                            None => {
                                self.x.pl_gone.clear();
                                (Vec::new(), false, Vec::new())
                            }
                        },
                        PlRef::Auto(k) => {
                            self.x.pl_gone.clear();
                            let t = self.auto(*k).map(|a| a.tracks.clone()).unwrap_or_default();
                            let n = t.len();
                            (t, *k == AutoPlaylistKind::Favorites, (0..n).collect())
                        }
                    };
                // Auto playlists other than Favorites keep their own order.
                let sorted = if sortable {
                    lj_library::playlist_sorting::sort(&stored, by, dir, newest_first, &count)
                } else {
                    stored.clone()
                };
                self.x.pl_positions = if by == PlaylistSort::Custom && sortable {
                    positions
                } else {
                    Vec::new()
                };
                let songs = self.lib.indices(&sorted);
                // Only an A to Z order has letters to jump to.
                Some(
                    if (by, dir) == (PlaylistSort::Title, SongSortDirection::Ascending) {
                        super::library::song_list(&self.lib, songs)
                    } else {
                        one(songs)
                    },
                )
            }
            Page::Folders | Page::Folder(_) => {
                let tree = self.tree();
                let dir = self.folder_names_direction();
                let node = match &self.page {
                    Page::Folder(k) => tree.node(k).cloned(),
                    _ => None,
                };
                if self.page == Page::Folders && self.settings.folders_as_list {
                    let nodes = flat_folders(&tree, dir);
                    let n = nodes.len();
                    self.list.folders = nodes;
                    self.x.folder = Some(tree.root.clone());
                    return Some(Sections::with_folders(n, Vec::new()));
                }
                let node = node.unwrap_or_else(|| folder_top(&tree));
                let folders = node.folders_in(dir);
                let songs = self.lib.indices(&node.tracks);
                let n = folders.len();
                self.list.folders = folders;
                self.x.folder = Some(node);
                Some(Sections::with_folders(n, vec![(String::new(), songs)]))
            }
            Page::Statistics => {
                // Read by `load_history`.
                Some(Sections::default())
            }
            _ => None,
        }
    }

    /// Reads the statistics for the period here and now (the tests).
    #[cfg(test)]
    pub fn load_stats_now(&mut self) {
        let r = super::stats::load(&self.stats_input()).map(Arc::new);
        self.x.stats = Some(r);
    }

    fn stats_input(&self) -> super::stats::Load {
        super::stats::Load {
            data: self.deps.dirs.data.clone(),
            lib: self.lib.clone(),
            smart: self.deps.smart.clone(),
            playlists: super::stats::stats_playlists(
                &self.x.stores.playlist_list,
                &self.x.stores.favorite_list,
            ),
            period: self.x.period,
            clock: self.clock.clone(),
        }
    }

    /// Starts reading the statistics for the period.
    pub(super) fn load_stats(&mut self) -> Task<Message> {
        self.x.stats_for += 1;
        let g = self.x.stats_for;
        let input = self.stats_input();
        blocking(
            move || super::stats::load(&input).map(Arc::new),
            move |r| xm(X::StatsReady(g, r)),
        )
    }

    // ----- menus of the round-two pages -----

    pub(super) fn page_menu(&self) -> Vec<Entry<Act>> {
        let songs = self.page_songs();
        match &self.page {
            Page::Playlist(PlRef::User(id)) => self.playlist_menu(id, None),
            Page::Playlist(PlRef::Auto(k)) => {
                let mut v: Vec<Entry<Act>> = Vec::new();
                if *k == AutoPlaylistKind::Favorites {
                    v.push(
                        MenuItem::new(
                            s::export_m3u(),
                            crate::ui::icons::Icon::PlaylistPlay,
                            Some(Act::M3u(M3::Export(None))),
                        )
                        .into(),
                    );
                    v.push(Entry::Divider);
                }
                v.extend(self.play_shuffle_all(songs));
                v
            }
            Page::Folder(_) => {
                (self.x.folder.as_ref()).map_or_else(Vec::new, |n| self.folder_menu(n))
            }
            Page::Artist(_) => self.group_menu(s::edit_artist(), X::EditArtist, songs),
            _ => Vec::new(),
        }
    }

    /// A playlist's menu; `row`: its place in the list, for the menu of its row there.
    fn playlist_menu(&self, id: &str, row: Option<usize>) -> Vec<Entry<Act>> {
        use crate::ui::icons::Icon;
        let Some(pl) = self.x.stores.playlist(id) else {
            return Vec::new();
        };
        let x = |a: X| Some(Act::X(a));
        let id = || pl.id.clone();
        // The keys work on the playlist's own page.
        let key = |k: &'static str| if row.is_none() { k } else { "" };
        let unhearted = (pl.track_ids.iter())
            .any(|t| self.lib.by_id.contains_key(t) && !self.x.stores.is_favorite(t));
        let mut v = vec![
            MenuItem::new(s::rename(), Icon::Edit, x(X::RenamePlaylist(id())))
                .hint(key("F2"))
                .into(),
        ];
        v.extend(self.playlist_cover_items(&pl.id));
        v.extend([
            MenuItem::new(
                s::add_all_favorites(),
                Icon::Favorite,
                unhearted.then(|| Act::X(X::AddAllFavorites(id()))),
            )
            .into(),
            MenuItem::new(
                s::export_m3u(),
                Icon::PlaylistPlay,
                Some(Act::M3u(M3::Export(Some(id())))),
            )
            .into(),
            MenuItem::new(
                s::keep_together(),
                Icon::QueueMusic,
                x(X::ToggleSmart(id())),
            )
            .checked(pl.include_in_smart)
            .into(),
        ]);
        if let Some(n) = row {
            let last = self.x.stores.playlist_list.len().saturating_sub(1);
            let to = |ok: bool, at: usize| ok.then(|| Act::X(X::MovePlaylist(id(), at)));
            let up = to(n > 0, n.saturating_sub(1));
            v.push(Entry::Divider);
            v.push(MenuItem::new(s::move_up(), Icon::ArrowUpward, up).into());
            let down = to(n < last, n + 1);
            v.push(MenuItem::new(s::move_down(), Icon::ArrowDownward, down).into());
        }
        v.push(Entry::Divider);
        v.push(
            MenuItem::new(s::delete(), Icon::Delete, x(X::DeletePlaylist(id())))
                .hint(key("Del"))
                .danger()
                .into(),
        );
        v
    }

    /// A folder's menu, of its page or its row.
    pub(super) fn folder_menu(&self, node: &FolderNode) -> Vec<Entry<Act>> {
        use crate::ui::icons::Icon;
        let any = node.track_count > 0;
        let play = |how, can: bool| {
            (any && can).then(|| Act::X(X::PlayFolder(how, Some(node.key.clone()))))
        };
        let marked = self.settings.album_folders.contains(&node.key);
        // The mark is for a folder's own songs (`albumFolderKeys`).
        let mark = (marked || !node.tracks.is_empty())
            .then(|| Act::X(X::MarkAlbum(node.key.clone(), !marked)));
        let mark_words = if marked {
            s::stop_as_album()
        } else {
            s::show_as_album()
        };
        vec![
            MenuItem::new(s::play(), Icon::PlayArrow, play(FolderPlay::Play, true)).into(),
            MenuItem::new(s::shuffle(), Icon::Shuffle, play(FolderPlay::Shuffle, true)).into(),
            MenuItem::new(
                s::smart_from_here(),
                Icon::Mark,
                play(FolderPlay::Smart, self.smart_available()),
            )
            .into(),
            Entry::Divider,
            MenuItem::new(mark_words, Icon::Album, mark).into(),
        ]
    }

    /// The editor of several files, opened for an album or an artist.
    fn edit_group(&mut self, songs: Arc<[usize]>, of: BulkScope) -> Task<Message> {
        let t = self.update_x(X::EditTags(songs));
        if let Some(Dialog::Bulk { scope, .. }) = &mut self.x.dialog {
            *scope = of;
        }
        t
    }

    fn play_shuffle_all(&self, songs: Arc<[usize]>) -> Vec<Entry<Act>> {
        let any = !songs.is_empty();
        vec![
            MenuItem::new(
                s::play(),
                crate::ui::icons::Icon::PlayArrow,
                any.then(|| Act::Play(songs.clone(), 0)),
            )
            .into(),
            MenuItem::new(
                s::shuffle(),
                crate::ui::icons::Icon::Shuffle,
                any.then(|| Act::Shuffle(songs.clone())),
            )
            .into(),
            MenuItem::new(
                s::select_all(),
                crate::ui::icons::Icon::SelectAll,
                any.then_some(Act::SelectAll),
            )
            .hint("Ctrl A")
            .into(),
        ]
    }

    pub(crate) fn x_sort_menu(&self) -> Option<Vec<Entry<Act>>> {
        let arrow = |d: SongSortDirection| match d {
            SongSortDirection::Ascending => crate::ui::icons::Icon::ArrowUpward,
            SongSortDirection::Descending => crate::ui::icons::Icon::ArrowDownward,
        };
        match &self.page {
            Page::Folders | Page::Folder(_) => {
                let (cur, dir) = self.folder_sort();
                Some(
                    [
                        (FolderSort::Name, s::sort_name()),
                        (FolderSort::Recent, s::sort_date_added()),
                        (FolderSort::Modified, s::sort_date_modified()),
                    ]
                    .into_iter()
                    .map(|(by, label)| {
                        let mut it =
                            MenuItem::new(label, arrow(dir), Some(Act::X(X::SortFolders(by))));
                        if by != cur {
                            it.icon = None;
                        }
                        it.into()
                    })
                    .collect(),
                )
            }
            Page::Playlist(r) => {
                let (cur, dir) = self.playlist_sort()?;
                let user = matches!(r, PlRef::User(_));
                Some(
                    (PlaylistSort::ALL.into_iter())
                        .filter(|by| user || favorites_sorts().any(|f| f == *by))
                        .map(|by| {
                            let mut it = MenuItem::new(
                                playlist_sort_label(by),
                                arrow(dir),
                                Some(Act::X(X::SortPlaylist(by))),
                            );
                            if by != cur || !by.has_direction() {
                                it.icon = None;
                            }
                            it.checked(by == cur && !by.has_direction()).into()
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }

    /// Reverse order of the round-two pages; false when the page is not one of them.
    pub(super) fn x_toggle_dir(&mut self) -> bool {
        match &self.page {
            Page::Folders | Page::Folder(_) => {
                self.settings.folder_desc = !self.settings.folder_desc;
                self.settings.group_orders_chosen = true;
            }
            Page::Playlist(_) => {
                if let Some((by, dir)) = self.playlist_sort() {
                    if by.has_direction() {
                        self.set_playlist_sort((by, dir.toggled()));
                    }
                }
                return true;
            }
            _ => return false,
        }
        self.settings.save(&self.deps.dirs.data);
        self.rebuild();
        true
    }

    // ----- keys of round two -----

    /// F: the selected tracks, else the playing one.
    pub(super) fn key_favorite(&mut self) -> Task<Message> {
        let songs = self.songs_for_key(true);
        if songs.is_empty() {
            return Task::none();
        }
        self.update_x(X::Favorite(songs))
    }

    /// What a key acts on: the queue's row or the page's selection, whichever was picked last,
    /// else the playing track (the selection of a page out of sight does not count). `standing`:
    /// for a merged copy in the player, the song kept for it ([`App::standing_song`]).
    fn songs_for_key(&mut self, standing: bool) -> Arc<[usize]> {
        if let Some(i) = self.queue_in_hand() {
            let song = if standing {
                self.queue_standing(i)
            } else {
                self.queue_song(i)
            };
            song.into_iter().collect()
        } else if let Some(card) = self.foryou_ringed() {
            card.into_iter().collect()
        } else if self.page_hidden() || self.list.sel.is_empty() {
            let song = if standing {
                self.playing_standing()
            } else {
                self.playing_song()
            };
            song.into_iter().collect()
        } else {
            self.selected_songs()
        }
    }

    pub(super) fn key_info(&mut self) -> Task<Message> {
        if let Some(i) = self.queue_in_hand() {
            return match self.queue_standing(i) {
                Some(s) => self.update_x(X::Info(s)),
                None => Task::none(),
            };
        }
        if let Some(card) = self.foryou_ringed() {
            return match card {
                Some(s) => self.update_x(X::Info(s)),
                None => Task::none(),
            };
        }
        let sel = &self.list.sel;
        let row = if sel.len() > 1 {
            sel.cursor()
        } else {
            sel.only()
        };
        let cursor = row.filter(|_| !self.page_hidden());
        let song = match cursor.and_then(|n| self.list.sections.row(n)) {
            // A group has no information of its own.
            Some(_) if self.only_group().is_some() => return Task::none(),
            Some(super::library::Item::Row(_, i)) if self.page.is_track_list() => Some(*i),
            _ => self.playing_standing(),
        };
        match song {
            Some(s) => self.update_x(X::Info(s)),
            None => Task::none(),
        }
    }

    pub(super) fn key_edit(&mut self) -> Task<Message> {
        let songs = self.songs_for_key(false);
        if songs.is_empty() {
            return Task::none();
        }
        self.update_x(X::EditTags(songs))
    }

    pub(super) fn key_rename(&mut self) -> Task<Message> {
        match &self.page {
            Page::Playlist(PlRef::User(id)) => {
                let id = id.clone();
                self.update_x(X::RenamePlaylist(id))
            }
            _ => Task::none(),
        }
    }

    /// Del on a page: Remove from this playlist on a playlist, else Remove from LatentJam.
    pub(super) fn key_delete(&mut self) -> Task<Message> {
        if self.list.sel.is_empty() {
            return Task::none();
        }
        let songs = self.selected_songs();
        match &self.page {
            Page::Playlist(PlRef::User(_)) => self.update_x(X::RemoveFromPlaylist(songs)),
            _ => self.update_x(X::Hide(songs)),
        }
    }

    /// Esc with a dialog open: the dialog's own Cancel.
    pub(super) fn dialog_escape(&mut self) -> Option<Task<Message>> {
        self.x.dialog.as_ref()?;
        Some(self.update_x(X::Cancel))
    }

    // ----- the messages -----

    pub fn update_x(&mut self, m: X) -> Task<Message> {
        // The form under "Discard your changes?" takes no keys.
        if matches!(
            m,
            X::Input(..) | X::LyricsBox(_) | X::BulkRemove(_) | X::BulkKeep(_) | X::Submit
        ) && matches!(
            self.x.dialog,
            Some(Dialog::Tags { discard: true, .. } | Dialog::Bulk { discard: true, .. })
        ) {
            return Task::none();
        }
        match m {
            X::Favorite(songs) => {
                let ids = self.ids(&songs);
                match self.x.stores.toggle_favorites(&ids) {
                    Ok(change) => {
                        if self.page == Page::Playlist(PlRef::Auto(AutoPlaylistKind::Favorites))
                            || self.page == Page::Playlists
                        {
                            self.rebuild();
                        }
                        if songs.len() > 1 {
                            return self.favorites_told(&ids, change);
                        }
                    }
                    Err(e) => return self.not_saved("favorites", &e),
                }
                Task::none()
            }
            X::Hide(songs) => {
                let ids = self.ids(&songs);
                if ids.is_empty() {
                    return Task::none();
                }
                if let Err(e) = self.x.stores.hide(&ids) {
                    return self.not_saved("hidden tracks", &e);
                }
                self.list.sel.clear();
                let n = ids.len();
                let rebuild = self.rebuild_library();
                let snack = self.snack(s::hidden(n), Some(Undo::Hide(ids)));
                Task::batch([rebuild, snack])
            }
            X::Delete(songs) => self.ask_delete(&songs),
            X::ConfirmDelete => match self.x.dialog.take() {
                Some(Dialog::Delete(ask)) => self.confirm_delete(*ask),
                other => {
                    self.x.dialog = other;
                    Task::none()
                }
            },
            X::Deleted(report) => self.after_delete(&report),
            X::NewPlaylist(songs) => {
                self.menu = None;
                self.x.dialog = Some(Dialog::Name {
                    rename: None,
                    songs: self.ids(&songs),
                    value: String::new(),
                    failed: false,
                });
                operation::focus(DIALOG_FIELD)
            }
            X::RenamePlaylist(id) => {
                self.menu = None;
                let value = self
                    .x
                    .stores
                    .playlist(&id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.x.dialog = Some(Dialog::Name {
                    rename: Some(id),
                    songs: Vec::new(),
                    value,
                    failed: false,
                });
                Task::batch([
                    operation::focus(DIALOG_FIELD),
                    operation::select_all(DIALOG_FIELD),
                ])
            }
            X::Name(v) => {
                if let Some(Dialog::Name { value, failed, .. }) = &mut self.x.dialog {
                    *value = v;
                    *failed = false;
                }
                Task::none()
            }
            X::AddTo(id, songs) => {
                let ids = self.ids(&songs);
                let name = self
                    .x
                    .stores
                    .playlist(&id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                match self.x.stores.add_to_playlist(&id, &ids) {
                    Ok(()) => {
                        if self.page == Page::Playlist(PlRef::User(id)) {
                            self.rebuild();
                        }
                        self.snack_of_edit(s::added_to_playlist(&name), None)
                    }
                    Err(e) => self.not_saved("playlist", &e),
                }
            }
            X::RemoveFromPlaylist(songs) => {
                let Page::Playlist(PlRef::User(id)) = self.page.clone() else {
                    return Task::none();
                };
                let ids = self.ids(&songs);
                self.take_off_playlist(id, &ids)
            }
            X::RemoveGone => {
                let Page::Playlist(PlRef::User(id)) = self.page.clone() else {
                    return Task::none();
                };
                let shown = self.x.pl_gone.clone();
                let folders = self.library.folders().to_vec();
                blocking(
                    move || still_gone(shown, &folders),
                    move |gone| xm(X::GoneChecked(id.clone(), gone)),
                )
            }
            X::GoneChecked(id, gone) => {
                if gone.is_empty() {
                    // All came back: only the notice is out of date.
                    if self.page == Page::Playlist(PlRef::User(id)) {
                        self.x.pl_gone.clear();
                    }
                    return Task::none();
                }
                self.take_off_playlist(id, &gone)
            }
            X::MovePlaylist(id, to) => {
                self.menu = None;
                if let Err(e) = self.x.stores.move_playlist(&id, to) {
                    return self.not_saved("playlist", &e);
                }
                self.rebuild();
                Task::none()
            }
            X::PlaylistMenu(n, at) => {
                if let Some(pl) = self.x.stores.playlist_list.get(n) {
                    let entries = self.playlist_menu(&pl.id, Some(n));
                    self.open_at(entries, 260.0, at);
                }
                Task::none()
            }
            X::DeletePlaylist(id) => {
                self.menu = None;
                let open = self.page == Page::Playlist(PlRef::User(id.clone()));
                match self.x.stores.delete_playlist(&id, open) {
                    Ok(Some((pl, at))) => {
                        let text = s::playlist_deleted(&pl.name);
                        let go = if open {
                            self.go_to(Page::Playlists)
                        } else {
                            self.rebuild();
                            Task::none()
                        };
                        let snack =
                            self.snack_of_edit(text, Some(Undo::Playlist(Box::new(pl), at)));
                        Task::batch([go, snack])
                    }
                    Ok(None) => Task::none(),
                    Err(e) => self.not_saved("playlist", &e),
                }
            }
            X::ToggleSmart(id) => {
                if let Err(e) = self.x.stores.toggle_smart(&id) {
                    return self.not_saved("playlist", &e);
                }
                let on = self
                    .x
                    .stores
                    .playlist(&id)
                    .is_some_and(|p| p.include_in_smart);
                if on {
                    return self.snack_of_edit(s::keep_together_note().to_string(), None);
                }
                Task::none()
            }
            X::AddAllFavorites(id) => {
                let Some(pl) = self.x.stores.playlist(&id) else {
                    return Task::none();
                };
                let ids: Vec<String> = (pl.track_ids.iter().map(|t| t.as_str()))
                    .filter(|&t| self.lib.by_id.contains_key(t))
                    .map(str::to_string)
                    .collect();
                if ids.iter().all(|t| self.x.stores.is_favorite(t)) {
                    return Task::none();
                }
                match self.x.stores.add_favorites(&ids) {
                    Ok(change) => {
                        // The Favorites card beside the playlist has them too.
                        self.rebuild();
                        self.favorites_told(&ids, change)
                    }
                    Err(e) => self.not_saved("favorites", &e),
                }
            }
            X::SortPlaylist(by) => {
                let order = match self.playlist_sort() {
                    Some((cur, dir)) if by == cur && by.has_direction() => (by, dir.toggled()),
                    _ => (by, by.default_direction()),
                };
                self.set_playlist_sort(order);
                Task::none()
            }
            X::PlDrag(d) => self.playlist_drag(d),
            X::PlaysReady(asked, p) => {
                // A read asked for before a later one (one from before a "Clear history") may
                // land after it: its counts are older, and dropped.
                if asked != self.x.plays_asked {
                    return Task::none();
                }
                self.x.plays = self.x.plays.followed_by(p);
                if matches!(self.page, Page::Playlists | Page::Playlist(_)) {
                    self.rebuild();
                }
                Task::none()
            }
            X::PlayFolder(how, key) => {
                let songs = self.folder_songs(key.as_deref());
                if songs.is_empty() {
                    return Task::none();
                }
                let source = self.folder_source(key.as_deref());
                match how {
                    FolderPlay::Shuffle => self.shuffle_from(source, songs),
                    FolderPlay::Play => self.play_from(source, songs, 0),
                    FolderPlay::Smart => self.smart_from(source, songs, 0),
                }
                Task::none()
            }
            X::FolderView(list) => {
                self.settings.folders_as_list = list;
                self.settings.save(&self.deps.dirs.data);
                // The page is open already: its rows are laid out anew here.
                self.list.sel.clear();
                self.rebuild();
                self.go_to(Page::Folders)
            }
            X::SortFolders(by) => {
                let (cur, dir) = self.folder_sort();
                // A date starts with the newest.
                let dir = if by == cur {
                    dir.toggled()
                } else {
                    by.default_direction()
                };
                self.settings.folder_desc = dir == SongSortDirection::Descending;
                self.settings.group_orders_chosen = true;
                self.settings.folder_sort = folder_sort_name(by).to_string();
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                Task::none()
            }
            X::MarkAlbum(key, on) => {
                self.menu = None;
                self.settings.album_folders.retain(|k| *k != key);
                if on {
                    self.settings.album_folders.push(key);
                    self.settings.album_folders.sort();
                }
                self.settings.save(&self.deps.dirs.data);
                self.rebuild_library()
            }
            X::Period(p) => {
                self.x.period = p;
                self.x.stats_bar = None;
                self.load_stats()
            }
            X::StatsReady(g, r) => {
                if g == self.x.stats_for {
                    self.x.stats = Some(r);
                }
                Task::none()
            }
            X::TopTab(t) => {
                self.x.top_tab = t;
                Task::none()
            }
            X::StatsBar(key) => {
                self.x.stats_bar = Some(key).filter(|k| self.x.stats_bar != Some(*k));
                Task::none()
            }
            X::StatsPlay(songs, index) => {
                // A hand-picked set of this page has no one source to name (as on the phone).
                self.play_from(None, songs, index);
                Task::none()
            }
            X::TopMore => {
                self.x.top_more = !self.x.top_more;
                Task::none()
            }
            X::Analysis(status) => {
                self.x.analysis = *status;
                // The list empties itself when nothing failed any more.
                if matches!(self.x.dialog, Some(Dialog::AnalysisFailures))
                    && self.x.analysis.failures.is_empty()
                {
                    self.x.dialog = None;
                }
                self.duplicates_after_analysis()
            }
            X::AnalysisPause(on) => {
                self.deps.analysis.set_paused(on);
                Task::none()
            }
            X::AnalysisAgain => {
                self.deps.analysis.try_again();
                Task::none()
            }
            X::AnalysisRetry(id) => {
                // As the phone: under the listener's own pause a retry asks whether to go on.
                if self.x.analysis.state == lj_app_analysis::State::Paused {
                    self.x.dialog = Some(Dialog::AnalysisRetry(id));
                } else {
                    self.deps.analysis.retry_failed(id.map(|id| vec![id]));
                }
                Task::none()
            }
            X::AnalysisRetryPaused { id, go_on } => {
                self.deps.analysis.retry_failed(id.map(|id| vec![id]));
                if go_on {
                    self.deps.analysis.set_paused(false);
                }
                self.x.dialog = Some(Dialog::AnalysisFailures);
                Task::none()
            }
            X::AnalysisRemove(id) => {
                let ids = vec![id];
                if let Err(e) = self.x.stores.hide(&ids) {
                    eprintln!("[ui] hidden tracks not saved: {e}");
                    return self.snack(s::manage_failed().to_string(), None);
                }
                self.list.sel.clear();
                let rebuild = self.rebuild_library();
                Task::batch([rebuild, self.snack(s::hidden(1), Some(Undo::Hide(ids)))])
            }
            X::AnalysisFailures => {
                self.menu = None;
                self.x.dialog = Some(Dialog::AnalysisFailures);
                Task::none()
            }
            X::OpenAnalysis => {
                self.x.section = Section::Smart;
                self.x.section_open = true;
                self.update(Message::Go(Page::Settings))
            }
            X::Section(sec) => {
                self.x.section = sec;
                self.x.section_open = true;
                if sec == Section::Library {
                    self.x.hidden_shown = HIDDEN_STEP;
                    self.x.hidden_rows = hidden_rows(&self.x.scanned, &self.x.stores.hidden_set);
                    let plays = self.load_plays();
                    let saves = self.update_interrupted(super::interrupted::Is::Refresh);
                    return Task::batch([plays, saves]);
                }
                if sec == Section::Privacy {
                    return self.load_plays();
                }
                if sec == Section::Sound {
                    return self.update_output(super::outputs::Out::Shown);
                }
                if sec == Section::Smart {
                    return self.update_smart(super::smart_page::Sp::Status);
                }
                Task::none()
            }
            X::SectionBack => {
                self.x.section_open = false;
                Task::none()
            }
            X::EqEnabled(on) => {
                let mut eq = self.ps.equalizer;
                eq.enabled = on;
                self.set_eq(eq)
            }
            X::EqPreset(i) => {
                let mut eq = self.ps.equalizer;
                if let Some(levels) =
                    lj_playback::software_equalizer::SoftwareEqualizerSettings::PRESETS.get(i)
                {
                    // The whole tone, as the phone's `withPreset`: "Flat" is flat, bass included.
                    eq.levels = *levels;
                    eq.bass = 0;
                    eq.enabled = true;
                }
                self.set_eq(eq)
            }
            X::EqBand(i, mb) => {
                let mut eq = self.ps.equalizer;
                if let Some(l) = eq.levels.get_mut(i) {
                    *l = mb.clamp(-1500, 1500);
                    eq.enabled = true;
                }
                self.set_eq(eq)
            }
            X::EqBass(b) => {
                let mut eq = self.ps.equalizer;
                eq.bass = b.clamp(0, 1000);
                self.set_eq(eq)
            }
            X::Preamp(mb) => {
                // The level of the output in use only: one that changed meanwhile keeps its own.
                let level = preamp_step(self.ps.equalizer.preamp, mb);
                self.ps.equalizer.preamp = level;
                self.send(Command::SetOutputLevel {
                    millibels: level,
                    route: Some(self.ps.output_route.clone()),
                });
                Task::none()
            }
            X::Crossfade(sec) => {
                let sec = sec.clamp(0, 12);
                self.ps.crossfade_seconds = sec;
                self.send(Command::SetCrossfadeSeconds(sec));
                Task::none()
            }
            X::NormalizeVolume(on) => {
                self.ps.normalize_volume = on;
                self.send(Command::SetNormalizeVolume(on));
                Task::none()
            }
            X::AdaptiveCrossfade(on) => {
                self.ps.adaptive_crossfade = on;
                self.send(Command::SetAdaptiveCrossfade(on));
                Task::none()
            }
            X::HistorySwitch(on) => {
                if on {
                    self.settings.save_history = true;
                    let saved = self.save_settings_or_tell();
                    self.send(Command::SetHistoryEnabled(true));
                    return saved;
                }
                // The phone asks what happens to the history there is; with none, it does not ask.
                // One that could not be read may be there: asked.
                if self.x.plays.known && self.x.plays.events == 0 {
                    return self.history_off(HistoryChoice::Keep);
                }
                self.x.dialog = Some(Dialog::HistoryOff);
                Task::none()
            }
            X::HistoryChoice(c) => {
                self.x.dialog = None;
                self.history_off(c)
            }
            X::AskClearHistory => {
                self.x.dialog = Some(Dialog::ClearHistory);
                Task::none()
            }
            X::ClearHistory => {
                self.x.dialog = None;
                // The player empties the log on its own thread, and may be refused (a file of
                // it busy): what the window shows of the history waits for its answer
                // (`history_cleared`).
                let request = self.x.id();
                self.x.clearing_history = Some(request);
                self.send(Command::ClearHistory(request));
                Task::none()
            }
            // The phone asks what happens to the queries there are (SettingsScreens.kt:3615).
            X::RememberSearches(false) if self.x.stores.recent_total > 0 => {
                self.x.dialog = Some(Dialog::SearchesOff);
                Task::none()
            }
            X::RememberSearches(on) => self.remember_searches(on),
            X::SearchesChoice(c) => {
                self.x.dialog = None;
                let saved = self.remember_searches(false);
                match c {
                    HistoryChoice::Keep => saved,
                    HistoryChoice::Delete => Task::batch([saved, self.clear_searches()]),
                }
            }
            X::SettingsNotSaved => self.tell(s::manage_failed().to_string()),
            X::AskClearSearches => {
                self.x.dialog = Some(Dialog::ClearSearches);
                Task::none()
            }
            X::ClearSearches => {
                self.x.dialog = None;
                self.clear_searches()
            }
            X::RemoveFolder(path) => match self.library.remove_folder(&path) {
                Ok(true) => {
                    if self.library.folders().is_empty() {
                        // A scan that still runs is over, and brings nothing back.
                        self.library.stop_scan();
                        self.scan_generation += 1;
                        self.scanning = None;
                        self.x.scanned_by = self.scan_generation;
                        self.x.scanned = Arc::from(Vec::new());
                        // No folder walked: nothing is vouched gone, and the analysis of the
                        // removed folder stays for when it is added back (the phone keeps a
                        // folder it no longer shows the same way).
                        self.x.scan_reach = Arc::new(lj_core::ScanReach::nowhere());
                        return self.rebuild_library();
                    }
                    self.start_scan()
                }
                Ok(false) => Task::none(),
                Err(e) => {
                    eprintln!("[ui] cannot save the folder list: {e}");
                    self.tell(s::manage_failed().to_string())
                }
            },
            X::OpenDoc(i) => {
                let Some(path) = self.x.docs.get(i).cloned().flatten() else {
                    return Task::none();
                };
                // The system's opener can take a moment (it starts another app): not on the
                // window's thread.
                blocking(
                    move || lj_platform::docs::open_with_default_app(&path).is_ok(),
                    |ok| {
                        if ok {
                            Message::Nothing
                        } else {
                            xm(X::DocFailed)
                        }
                    },
                )
            }
            X::DocFailed => self.snack(s::doc_open_failed().to_string(), None),
            X::ShowLog => {
                let cache = self.deps.dirs.cache.clone();
                // The file manager may have to start first: not on the window's thread.
                blocking(
                    move || show_log(&cache, lj_platform::reveal::show_in_file_manager),
                    |shown| match shown {
                        Ok(()) => Message::Nothing,
                        Err(why) => xm(X::LogNotShown(why)),
                    },
                )
            }
            X::LogNotShown(why) => self.snack(why.words(), None),
            X::ShowInFolder(path) => blocking(
                move || show_file(path, lj_platform::reveal::show_in_file_manager),
                |shown| match shown {
                    Ok(()) => Message::Nothing,
                    Err(why) => xm(X::FileNotShown(why)),
                },
            ),
            X::FileNotShown(why) => self.snack(why.words(), None),
            X::AddFile(a) => self.update_add_file(a),
            X::Smart(p) => self.update_smart(p),
            X::EqPresets(e) => self.update_eq_presets(e),
            X::AskRestoreHidden => {
                self.x.dialog = Some(Dialog::RestoreHidden);
                Task::none()
            }
            X::RestoreHidden => {
                self.x.dialog = None;
                let all: Vec<String> = self.x.stores.hidden_set.iter().cloned().collect();
                self.restore_hidden(&all)
            }
            X::RestoreTrack(id) => self.restore_hidden(&[id]),
            X::HiddenMore => {
                self.x.hidden_shown += HIDDEN_STEP;
                Task::none()
            }
            X::OpenWeb(address) => blocking(
                move || lj_platform::docs::open_web_page(address).is_ok(),
                move |ok| {
                    if ok {
                        Message::Nothing
                    } else {
                        xm(X::WebFailed(address))
                    }
                },
            ),
            X::OpenQueue => {
                let closed = self.update(Message::BigPlayer(false));
                self.panel = Some(super::Panel::Queue);
                Task::batch([closed, self.reveal_playing_in_queue()])
            }
            // The address, to be typed in by hand.
            X::WebFailed(address) => self.snack(address.to_string(), None),
            X::RecentPick(q) => self.update(Message::SearchInput(q)),
            X::RecentForget(q) => {
                let gone = self.x.stores.forget_search(&q);
                self.searches_cleared(gone)
            }
            X::RecentClear => self.clear_searches(),
            X::Info(song) => {
                self.menu = None;
                let Some(t) = self.lib.core.get(song).cloned().map(Arc::new) else {
                    return Task::none();
                };
                self.x.dialog_for += 1;
                let g = self.x.dialog_for;
                self.x.dialog = Some(Dialog::Info(Info {
                    song: t.clone(),
                    rows: Vec::new(),
                    loading: true,
                }));
                // The counts the window holds are as old as the last page that shows them.
                let held = self.x.plays.clone();
                let dir = self.deps.dirs.data.clone();
                blocking(
                    move || {
                        let plays = held.followed_by(Arc::new(Plays::read(&dir)));
                        let plays = plays.count.get(&t.id.0).copied();
                        read_info(t, plays)
                    },
                    move |i| xm(X::InfoReady(g, Box::new(i))),
                )
            }
            X::InfoReady(g, info) => {
                if g == self.x.dialog_for && matches!(self.x.dialog, Some(Dialog::Info(_))) {
                    self.x.dialog = Some(Dialog::Info(*info));
                }
                Task::none()
            }
            X::EditTags(songs) => {
                self.menu = None;
                self.x.dialog_for += 1;
                let g = self.x.dialog_for;
                let tracks: Vec<&lj_core::Track> =
                    (songs.iter().filter_map(|&i| self.lib.core.get(i))).collect();
                let files: Vec<(PathBuf, String)> = (tracks.iter())
                    .map(|t| (t.path.clone(), t.id.0.clone()))
                    .collect();
                if files.is_empty() {
                    return Task::none();
                }
                if let [song] = tracks[..] {
                    self.x.dialog = Some(Dialog::Tags {
                        song: Arc::new(song.clone()),
                        form: None,
                        error: None,
                        saving: false,
                        discard: false,
                    });
                    let (path, id) = files[0].clone();
                    return blocking(
                        move || {
                            tagform::read(&path).map(|snap| Box::new(TagForm::new(path, id, &snap)))
                        },
                        move |r| xm(X::TagsReady(g, r)),
                    );
                }
                let reading = Arc::new(());
                let open = Arc::downgrade(&reading);
                self.x.dialog = Some(Dialog::Bulk {
                    count: files.len(),
                    scope: BulkScope::Tracks,
                    form: None,
                    error: None,
                    saving: false,
                    discard: false,
                    reading,
                });
                blocking(
                    move || read_for_bulk(files, &open, tagform::read),
                    move |r| xm(X::BulkReady(g, r)),
                )
            }
            X::EditAlbum(songs) => self.edit_group(songs, BulkScope::Album),
            X::EditArtist(songs) => self.edit_group(songs, BulkScope::Artist),
            X::Cover(m) => self.update_cover(m),
            X::TagsReady(g, r) => {
                if g != self.x.dialog_for {
                    return Task::none();
                }
                if let Some(Dialog::Tags { form, error, .. }) = &mut self.x.dialog {
                    match r {
                        Ok(f) => {
                            *error = f.refused.map(str::to_string);
                            *form = Some(f);
                            return operation::focus(DIALOG_FIELD);
                        }
                        Err(e) => *error = Some(e),
                    }
                }
                Task::none()
            }
            X::BulkReady(g, r) => {
                if g != self.x.dialog_for {
                    return Task::none();
                }
                if let Some(Dialog::Bulk { form, error, .. }) = &mut self.x.dialog {
                    match r {
                        Ok(f) => *form = Some(f),
                        Err(e) => *error = Some(e),
                    }
                }
                Task::none()
            }
            X::Input(field, v) => {
                match &mut self.x.dialog {
                    Some(Dialog::Tags {
                        form: Some(f),
                        saving: false,
                        ..
                    }) => f.set(field, v),
                    Some(Dialog::Bulk {
                        form: Some(f),
                        saving: false,
                        ..
                    }) => {
                        if let Some(b) = f.field_mut(field) {
                            b.value = v;
                            b.removed = false;
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            X::LyricsBox(action) => {
                if let Some(Dialog::Tags {
                    form: Some(f),
                    saving: false,
                    ..
                }) = &mut self.x.dialog
                {
                    f.edit_lyrics(action);
                }
                Task::none()
            }
            X::BulkRemove(field) => {
                if let Some(Dialog::Bulk { form: Some(f), .. }) = &mut self.x.dialog {
                    if let Some(b) = f.field_mut(field) {
                        b.removed = true;
                        b.value.clear();
                    }
                }
                Task::none()
            }
            X::BulkKeep(field) => {
                if let Some(Dialog::Bulk { form: Some(f), .. }) = &mut self.x.dialog {
                    if let Some(b) = f.field_mut(field) {
                        b.removed = false;
                        b.value = b.common.clone().unwrap_or_default();
                    }
                }
                Task::none()
            }
            X::Submit => self.submit(),
            X::Cancel => {
                match &mut self.x.dialog {
                    // Esc or a click outside on "Discard your changes?" means "Keep editing".
                    Some(Dialog::Tags { discard, .. } | Dialog::Bulk { discard, .. })
                        if *discard =>
                    {
                        *discard = false
                    }
                    Some(d) if d.has_changes() => match d {
                        Dialog::Tags { discard, .. } | Dialog::Bulk { discard, .. } => {
                            *discard = true
                        }
                        _ => {}
                    },
                    Some(Dialog::Tags { saving: true, .. })
                    | Some(Dialog::Bulk { saving: true, .. }) => {}
                    Some(Dialog::AddFile(ask)) => {
                        if let Some(copying) = &ask.copying {
                            copying.stop();
                        }
                        self.x.dialog = None;
                    }
                    _ => self.x.dialog = None,
                }
                self.duplicates_after_analysis()
            }
            X::Discard => {
                self.x.dialog = None;
                Task::none()
            }
            X::KeepEditing => {
                if let Some(Dialog::Tags { discard, .. } | Dialog::Bulk { discard, .. }) =
                    &mut self.x.dialog
                {
                    *discard = false;
                }
                Task::none()
            }
            X::Saved(g, results) => {
                self.forget_outside_key();
                // The playing song may be one of them. Its words now stay until these are read.
                let lyrics = if results.iter().any(|r| *r != Saved::Nothing) {
                    self.load_lyrics()
                } else {
                    Task::none()
                };
                // The save's files are closed: the journal is read again, and swept.
                if g == self.x.dialog_for {
                    if let Some(Dialog::Tags { saving, .. }) | Some(Dialog::Bulk { saving, .. }) =
                        &mut self.x.dialog
                    {
                        *saving = false;
                    }
                }
                let saves = self.update_interrupted(super::interrupted::Is::Refresh);
                let saves = Task::batch([saves, lyrics]);
                if g != self.x.dialog_for {
                    return saves;
                }
                let done = results.iter().filter(|r| **r == Saved::Done).count();
                let failed: Vec<String> = (results.iter())
                    .filter_map(|r| match r {
                        Saved::Failed(w) => Some(w.clone()),
                        _ => None,
                    })
                    .collect();
                let bulk = match &self.x.dialog {
                    Some(Dialog::Bulk { form: Some(f), .. }) => Some(f),
                    _ => None,
                };
                let result = bulk.map_or_else(BulkResult::default, |f| f.result_of(&results));
                let rescan = if done > 0 && !self.library.folders().is_empty() {
                    // The scan reads again only the files whose size or time changed.
                    self.start_scan()
                } else {
                    Task::none()
                };
                if failed.is_empty() && result.not_changed.is_empty() {
                    self.x.dialog = None;
                    let text = if results.len() > 1 {
                        s::bulk_result(result.saved, results.len())
                    } else {
                        s::tags_saved().to_string()
                    };
                    let snack = if done > 0 {
                        self.snack(text, None)
                    } else {
                        Task::none()
                    };
                    return Task::batch([rescan, snack, saves]);
                }
                match &mut self.x.dialog {
                    Some(Dialog::Tags { error, .. }) => *error = failed.first().cloned(),
                    // The editor becomes the list of what was not changed, and why.
                    Some(Dialog::Bulk { form: Some(f), .. }) => f.result = Some(result),
                    _ => {}
                }
                Task::batch([rescan, saves])
            }
            X::BulkProgress(g, n) => {
                if g == self.x.dialog_for {
                    if let Some(Dialog::Bulk { form: Some(f), .. }) = &mut self.x.dialog {
                        f.done = n;
                    }
                }
                Task::none()
            }
            X::BulkStop => {
                if let Some(Dialog::Bulk { form: Some(f), .. }) = &mut self.x.dialog {
                    f.stop.store(true, Ordering::Relaxed);
                }
                Task::none()
            }
            X::SnackAction => {
                let Some(snack) = self.x.snack.take() else {
                    return Task::none();
                };
                // The lists take no change now: the Undo waits. That of a merge looks for itself.
                let waits =
                    (snack.undo.as_ref()).is_some_and(|u| !matches!(u, Undo::Duplicates(_)));
                if self.x.stores.held && waits {
                    let text = self.said_busy(&snack.text);
                    return self.snack_again(text, snack);
                }
                match snack.undo {
                    Some(Undo::Hide(ids)) => {
                        if let Err(e) = self.x.stores.unhide(&ids) {
                            return self.not_saved("hidden tracks", &e);
                        }
                        self.rebuild_library()
                    }
                    Some(Undo::Playlist(pl, at)) => {
                        if let Err(e) = self.x.stores.restore_playlist(&pl, at) {
                            return self.not_saved("playlist", &e);
                        }
                        self.rebuild();
                        Task::none()
                    }
                    Some(Undo::Removed(id, change)) => {
                        match self.x.stores.undo_remove(&id, &change) {
                            Ok(true) => {}
                            // Changed since: the tracks are not put back over that.
                            Ok(false) => return self.tell(s::manage_failed().to_string()),
                            Err(e) => return self.not_saved("playlist", &e),
                        }
                        self.rebuild();
                        Task::none()
                    }
                    Some(Undo::Duplicates(undone)) => self.undo_duplicates(undone, snack.text),
                    Some(Undo::Favorites(change)) => {
                        match self.x.stores.undo_favorites(&change) {
                            Ok(true) => {}
                            Ok(false) => return self.tell(s::manage_failed().to_string()),
                            Err(e) => return self.not_saved("favorites", &e),
                        }
                        self.rebuild();
                        Task::none()
                    }
                    Some(Undo::ExcludedTrack(id, out)) => {
                        let r = self.x.stores.set_tracks_excluded(&[id], !out);
                        self.exclusions_saved(r)
                    }
                    Some(Undo::ExcludedArtists(names, out)) => {
                        let r = self.x.stores.set_artists_excluded(&names, !out);
                        self.exclusions_saved(r)
                    }
                    None => Task::none(),
                }
            }
            X::ListsWritten => self.lists_written(),
            X::SnackGone(id) => {
                if self.x.snack.as_ref().is_some_and(|s| s.id == id) {
                    self.x.snack = None;
                }
                Task::none()
            }
            X::ExcludeTrack(song) => {
                let Some(id) = self.lib.core.get(song).map(|t| t.id.0.to_string()) else {
                    return Task::none();
                };
                match self
                    .x
                    .stores
                    .toggle_track_exclusion(std::slice::from_ref(&id))
                {
                    Ok(out) => {
                        let text = if out {
                            s::track_excluded()
                        } else {
                            s::track_included()
                        };
                        self.snack(text.to_string(), Some(Undo::ExcludedTrack(id, out)))
                    }
                    Err(e) => {
                        eprintln!("[ui] SMART exclusions not saved: {e}");
                        self.snack(s::exclusion_failed().to_string(), None)
                    }
                }
            }
            X::ExcludeArtist(song) => {
                let Some(credit) = self.credit_of(song) else {
                    return Task::none();
                };
                // Decided now, not when the menu opened. Letting back in one name of two that
                // hide the song would leave it hidden (App.kt:4171).
                let hiding = self.artists_hiding(song);
                let exclude = hiding.is_empty();
                let names = if exclude { vec![credit] } else { hiding };
                match self.x.stores.set_artists_excluded(&names, exclude) {
                    Ok(()) => {
                        let text = if exclude {
                            s::artist_excluded()
                        } else {
                            s::artist_included()
                        };
                        let undo = Undo::ExcludedArtists(names, exclude);
                        self.snack(text.to_string(), Some(undo))
                    }
                    Err(e) => {
                        eprintln!("[ui] SMART exclusions not saved: {e}");
                        self.snack(s::exclusion_failed().to_string(), None)
                    }
                }
            }
            X::IncludeTrackId(id) => self.include(Some(&id), None),
            X::IncludeArtist(name) => self.include(None, Some(&name)),
            X::AskClearExclusions => {
                self.x.dialog = Some(Dialog::ClearExclusions);
                Task::none()
            }
            X::ClearExclusions => {
                self.x.dialog = None;
                match self.x.stores.clear_exclusions() {
                    Ok(()) => Task::none(),
                    Err(e) => {
                        eprintln!("[ui] SMART exclusions not cleared: {e}");
                        self.snack(s::exclusion_failed().to_string(), None)
                    }
                }
            }
            X::HowSmart => {
                self.x.dialog = Some(Dialog::HowSmart);
                Task::none()
            }
            X::SmartEnabled(on) => {
                self.settings.smart_enabled = on;
                self.settings.save(&self.deps.dirs.data);
                Task::none()
            }
            X::LearnHabits(on) => {
                self.settings.learn_from_habits = on;
                self.settings.save(&self.deps.dirs.data);
                Task::none()
            }
            X::ArtistVariety(level) => {
                self.x.variety = Some(level.clamp(0, 4));
                let id = self.x.id();
                self.x.variety_id = id;
                // On disk at once: the wait is SMART's, and the program may end in it.
                let mut chosen = self.settings.clone();
                chosen.artist_variety = level.clamp(0, 4);
                chosen.save(&self.deps.dirs.data);
                blocking(
                    move || std::thread::sleep(std::time::Duration::from_millis(400)),
                    move |_| xm(X::VarietySettled(id)),
                )
            }
            X::VarietySettled(id) => {
                if self.x.variety_id == id {
                    if let Some(level) = self.x.variety.take() {
                        self.settings.artist_variety = level;
                        self.settings.save(&self.deps.dirs.data);
                    }
                }
                Task::none()
            }
        }
    }

    /// Lets one excluded track or artist back in, from Settings' list.
    fn include(&mut self, track: Option<&str>, artist: Option<&str>) -> Task<Message> {
        let r = self.x.stores.include(track, artist);
        self.exclusions_saved(r)
    }

    fn go_to(&mut self, page: Page) -> Task<Message> {
        self.update(Message::Go(page))
    }

    fn set_eq(&mut self, eq: EqSettings) -> Task<Message> {
        self.ps.equalizer = eq;
        // The curve: the output level is the output's own (`X::Preamp`).
        self.send(Command::SetEqualizerCurve(eq));
        Task::none()
    }

    /// The player's answer to the "Clear history" the window is waiting for, once it comes in
    /// a report. The player cleared everything the button promises on its own thread (the log,
    /// SMART's impression log, the heart times, For You's offers), so the window only drops its
    /// copies and reads the files again. Refused: the history is all still on disk, so nothing
    /// here changes either (no For You memory, heart times, counts or statistics shown as gone
    /// that are still there), and the listener is told to try again. Partly: the log is empty but
    /// something that goes with it stays; the window shows what is on disk and says so.
    pub(super) fn history_cleared(&mut self) -> Task<Message> {
        let (Some(asked), Some(answer)) = (self.x.clearing_history, self.ps.history_clearing)
        else {
            return Task::none();
        };
        if answer.request != asked {
            return Task::none();
        }
        self.x.clearing_history = None;
        if answer.outcome == ClearOutcome::Refused {
            return self.tell(s::history_clear_failed().to_string());
        }
        let plays = self.show_cleared_history(answer.outcome == ClearOutcome::Partly);
        if answer.outcome == ClearOutcome::Partly {
            return Task::batch([plays, self.tell(s::history_clear_partial().to_string())]);
        }
        plays
    }

    /// The history was cleared on the disk: the window drops its copies and reads the files
    /// again. `left`: something of it stays.
    fn show_cleared_history(&mut self, left: bool) -> Task<Message> {
        self.x.history_left = left;
        self.hearts.times.cleared_elsewhere();
        // The Undo of a merge still on screen holds the heart times it moved: they are cleared.
        if let Some(Undo::Duplicates(super::duplicates::Undone::Merge(journal, _))) =
            self.x.snack.as_mut().and_then(|s| s.undo.as_mut())
        {
            for moved in &mut journal.heart_times {
                moved.forget_times();
            }
        }
        self.fy.forget();
        self.x.plays = Arc::new(Plays {
            known: true,
            ..Plays::default()
        });
        self.reread_history()
    }

    /// The history's files were written anew (cleared, restored, imported, merged): what was read
    /// of them before is dropped, also what still comes, and read again.
    pub(super) fn reread_history(&mut self) -> Task<Message> {
        self.x.stats = None;
        self.x.stats_for += 1;
        let mut plays = self.load_plays();
        if self.page == Page::Statistics {
            plays = Task::batch([plays, self.load_stats()]);
        }
        plays
    }

    /// A "Clear history" the last stop cut off and the start could not finish: said once, at the
    /// start. Finished since, before a write (`lj_backup::device::lock_data`): the window shows
    /// it at its next message. A file it kept, having changed since: said once, too.
    pub(super) fn tell_left_clearing(&mut self) -> Task<Message> {
        match lj_backup::clearing::take_left(&self.deps.dirs.data) {
            None => Task::none(),
            Some(LeftClearing::Unfinished) => self.tell(s::history_clear_unfinished().to_string()),
            Some(LeftClearing::Finished) => self.show_cleared_history(false),
            Some(LeftClearing::Kept) => Task::batch([
                self.show_cleared_history(true),
                self.tell(s::history_clear_kept().to_string()),
            ]),
        }
    }

    /// Tells the listener, once, of a new error the player reports (`last_error`): in plain
    /// words for the sound device or a file that cannot be played; the player's own text goes
    /// to stderr only. Not told again for the same error at every state, nor for another detail of the
    /// sound device's trouble (a retry that fails again), until it clears or changes kind; a file
    /// that fails anew (`file_failures`) is told again, in the same words too. Only
    /// a compare at each report: no work while nothing happens.
    pub(super) fn tell_player_error(&mut self) -> Task<Message> {
        // Nobody sees the window: it is told when it is back.
        if !self
            .x
            .window_shown
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Task::none();
        }
        let kind = self.ps.last_error_kind();
        let key = match kind {
            None => None,
            Some(PlayerErrorKind::Device) => Some(lj_player::DEVICE_ERROR.to_string()),
            // The count tells a file that failed again from the same failure at a later state.
            Some(PlayerErrorKind::File) => (self.ps.last_error.as_ref())
                .map(|words| format!("{} {words}", self.ps.file_failures)),
        };
        if key == self.x.error_told {
            return Task::none();
        }
        self.x.error_told = key;
        if let Some(raw) = self.ps.last_error.as_deref() {
            // The player's own words stay for a bug report, on stderr only.
            eprintln!("[player] told the listener of: {raw}");
        }
        match kind {
            None => Task::none(),
            Some(PlayerErrorKind::Device) => self.tell(s::sound_device_failed().to_string()),
            Some(PlayerErrorKind::File) => self.tell_files_failed(self.ps.failed_songs > 1),
        }
    }

    /// One song could not be played (it is named, with why), or `several`: the words for several
    /// take the place of those for one still on screen (its next in the queue failed a moment
    /// later), and stand for every one that fails while they are shown. Another single failure
    /// takes the place of the one before it.
    fn tell_files_failed(&mut self, several: bool) -> Task<Message> {
        let more = s::files_cannot_play().to_string();
        let one = (self.ps.failed_file.as_ref())
            .map_or_else(|| s::file_cannot_play().to_string(), s::song_cannot_play);
        let before = self.x.file_told.replace(one.clone());
        let words = if several { more.clone() } else { one };
        if let Some(snack) = self.x.snack.take() {
            let showing = |words: &str| snack.text.lines().any(|l| l == words);
            let old = before.filter(|b| *b != words && showing(b));
            if let Some(old) = old.filter(|_| !showing(&more)) {
                let lines: Vec<&str> = (snack.text.lines())
                    .map(|l| if l == old { words.as_str() } else { l })
                    .collect();
                return self.snack_again(lines.join("\n"), snack);
            }
            let covered = showing(&more);
            self.x.snack = Some(snack);
            if covered {
                return Task::none();
            }
        }
        self.tell(words)
    }

    fn restore_hidden(&mut self, ids: &[String]) -> Task<Message> {
        if let Err(e) = self.x.stores.unhide(ids) {
            return self.not_saved("hidden tracks", &e);
        }
        self.rebuild_library()
    }

    /// Whether there is something for "Clear history" to clear.
    pub fn can_clear_history(&self) -> bool {
        self.x.plays.events > 0 || self.x.plays.to_clear || self.x.history_left
    }

    fn history_off(&mut self, c: HistoryChoice) -> Task<Message> {
        self.settings.save_history = false;
        let saved = self.save_settings_or_tell();
        self.send(Command::SetHistoryEnabled(false));
        if c == HistoryChoice::Delete {
            return Task::batch([saved, self.update_x(X::ClearHistory)]);
        }
        saved
    }

    fn remember_searches(&mut self, on: bool) -> Task<Message> {
        self.settings.remember_searches = on;
        let saved = self.save_settings_or_tell();
        self.send(Command::SetRememberSearches(on));
        saved
    }

    fn clear_searches(&mut self) -> Task<Message> {
        let cleared = self.x.stores.clear_searches();
        self.searches_cleared(cleared)
    }

    /// Says so when recent searches that were to go are still there.
    fn searches_cleared(&mut self, cleared: bool) -> Task<Message> {
        if cleared {
            Task::none()
        } else {
            self.tell(s::privacy_clear_failed().to_string())
        }
    }

    fn submit(&mut self) -> Task<Message> {
        match self.x.dialog.take() {
            Some(Dialog::Name {
                rename,
                songs,
                value,
                ..
            }) => {
                let name = value.trim().to_string();
                // Not saved: the dialog stays, with the name typed, and says so (App.kt:4419).
                let again = |rename, songs, failed| Dialog::Name {
                    rename,
                    songs,
                    value,
                    failed,
                };
                match rename {
                    Some(id) => {
                        if name.is_empty() {
                            self.x.dialog = Some(again(Some(id), songs, false));
                            return Task::none();
                        }
                        if let Err(e) = self.x.stores.rename_playlist(&id, &name) {
                            eprintln!("[ui] playlist not renamed: {e}");
                            self.x.dialog = Some(again(Some(id), songs, true));
                            return Task::none();
                        }
                        self.rebuild();
                        Task::none()
                    }
                    None => match self.x.stores.create_playlist(
                        // Left empty: the name the field showed.
                        if name.is_empty() {
                            s::untitled_playlist()
                        } else {
                            name.as_str()
                        },
                        &songs,
                    ) {
                        Ok(pl) => {
                            if self.page == Page::Playlists {
                                self.rebuild();
                            }
                            self.snack_of_edit(s::playlist_created(&pl.name), None)
                        }
                        Err(e) => {
                            eprintln!("[ui] playlist not created: {e}");
                            self.x.dialog = Some(again(None, songs, true));
                            Task::none()
                        }
                    },
                }
            }
            Some(Dialog::Tags {
                song,
                form: Some(form),
                error,
                saving: false,
                discard,
            }) => {
                if !form.can_save() {
                    self.x.dialog = Some(Dialog::Tags {
                        song,
                        form: Some(form),
                        error,
                        saving: false,
                        discard,
                    });
                    return Task::none();
                }
                let edits = form.edits();
                let (path, id, seen) = (form.path.clone(), form.id.clone(), form.seen.clone());
                self.x.dialog = Some(Dialog::Tags {
                    song,
                    form: Some(form),
                    error: None,
                    saving: true,
                    discard: false,
                });
                let g = self.x.dialog_for;
                let recovery = self.deps.dirs.data.join("tag-recovery");
                let moved = self.reread();
                let name = tagform::name_of(&path);
                self.run_writing(
                    move |_| {
                        let saved =
                            tagform::save_and_tell(&recovery, &path, &id, &edits, &seen, &moved);
                        vec![saved]
                    },
                    move |r| tagform::last_words(r, &[name]),
                    move |r| xm(X::Saved(g, r)),
                )
            }
            Some(Dialog::Bulk {
                count,
                scope,
                form: Some(mut form),
                error,
                saving: false,
                discard,
                reading,
            }) => {
                if !form.can_save() {
                    self.x.dialog = Some(Dialog::Bulk {
                        count,
                        scope,
                        form: Some(form),
                        error,
                        saving: false,
                        discard,
                        reading,
                    });
                    return Task::none();
                }
                let edits = form.edits();
                let (files, seen) = (form.files.clone(), form.seen.clone());
                form.done = 0;
                form.stop = Arc::default();
                let stop = Arc::clone(&form.stop);
                self.x.dialog = Some(Dialog::Bulk {
                    count,
                    scope,
                    form: Some(form),
                    error: None,
                    saving: true,
                    discard: false,
                    reading,
                });
                let g = self.x.dialog_for;
                let recovery = self.deps.dirs.data.join("tag-recovery");
                let moved = self.reread();
                let (tx, rx) = iced::futures::channel::mpsc::unbounded();
                let names: Vec<String> = files.iter().map(|(p, _)| tagform::name_of(p)).collect();
                let save = self.run_writing(
                    move |writing| {
                        let mut results = Vec::with_capacity(files.len());
                        for ((p, id), seen) in files.iter().zip(&seen) {
                            // Between two files only: the one being written is always finished.
                            if stop.load(Ordering::Relaxed) || writing.ending() {
                                break;
                            }
                            let saved =
                                tagform::save_and_tell(&recovery, p, id, &edits, seen, &moved);
                            results.push(saved);
                            let _ = tx.unbounded_send(results.len());
                        }
                        results
                    },
                    move |r| tagform::last_words(r, &names),
                    move |r| xm(X::Saved(g, r)),
                );
                // Small files are saved faster than the window draws: the newest count only.
                let counted = Task::run(rx.ready_chunks(256), move |n| {
                    xm(X::BulkProgress(g, n.last().copied().unwrap_or(0)))
                });
                Task::batch([save, counted])
            }
            Some(Dialog::HistoryOff) => {
                self.x.dialog = Some(Dialog::HistoryOff);
                Task::none()
            }
            Some(Dialog::ClearHistory) => self.update_x(X::ClearHistory),
            Some(Dialog::ClearSearches) => self.update_x(X::ClearSearches),
            Some(Dialog::RebuildSmart) => self.update_smart(super::smart_page::Sp::Rebuild),
            Some(d @ Dialog::EqPreset(_)) => {
                self.x.dialog = Some(d);
                self.update_eq_presets(super::eq_presets::Ep::Confirm)
            }
            other => {
                self.x.dialog = other;
                Task::none()
            }
        }
    }

    fn playlist_drag(&mut self, d: PlDrag) -> Task<Message> {
        match d {
            PlDrag::Start(i) => {
                self.menu = None;
                if self.page == Page::Playlists {
                    let lifted = self.x.stores.playlist_list.get(i);
                    self.x.pl_lifted = lifted.map(|p| p.id.clone());
                } else {
                    self.x.pl_drag = Some(i);
                }
                self.list.sel.clear();
                Task::none()
            }
            PlDrag::Cancel => {
                self.x.pl_drag = None;
                self.x.pl_lifted = None;
                Task::none()
            }
            PlDrag::Scroll(dy) => operation::scroll_by(
                super::MAIN_LIST,
                operation::AbsoluteOffset { x: 0.0, y: dy },
            ),
            PlDrag::Drop(_, to) => {
                // The lifted row, wherever it is now; none when it is gone (`keep_drag`).
                if self.page != Page::Playlists {
                    return match self.x.pl_drag.take() {
                        Some(from) => self.move_playlist_row(from, to),
                        None => Task::none(),
                    };
                }
                let from = self.lifted_playlist();
                match (self.x.pl_lifted.take(), from) {
                    (Some(id), Some(from)) if from != to => self.update_x(X::MovePlaylist(id, to)),
                    _ => Task::none(),
                }
            }
        }
    }

    /// Where the playlist lifted on the Playlists page is in the list now.
    pub fn lifted_playlist(&self) -> Option<usize> {
        let id = self.x.pl_lifted.as_ref()?;
        (self.x.stores.playlist_list.iter()).position(|p| p.id == *id)
    }

    /// Says how many of `ids` a change of several hearts gave or took, with Undo.
    pub(super) fn favorites_told(
        &mut self,
        ids: &[String],
        change: FavoritesChange,
    ) -> Task<Message> {
        let removed = change.removed_count();
        let text = if removed > 0 {
            s::favorites_removed(removed)
        } else {
            let asked: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let already = (change.before.iter())
                .filter(|t| asked.contains(t.as_str()))
                .count();
            let added = s::favorites_added(change.added_count());
            if already > 0 {
                crate::i18n::dots(&[added, s::favorites_already(already)])
            } else {
                added
            }
        };
        let undo = change.changed().then(|| Undo::Favorites(Box::new(change)));
        self.snack(text, undo)
    }

    fn exclusions_saved(&mut self, r: std::io::Result<()>) -> Task<Message> {
        match r {
            Ok(()) => Task::none(),
            Err(e) => {
                eprintln!("[ui] SMART exclusions not saved: {e}");
                self.snack(s::exclusion_failed().to_string(), None)
            }
        }
    }

    /// Takes tracks off a playlist, with Undo.
    fn take_off_playlist(&mut self, id: String, ids: &[String]) -> Task<Message> {
        let name = (self.x.stores.playlist(&id)).map_or_else(String::new, |p| p.name.clone());
        match self.x.stores.remove_from_playlist(&id, ids) {
            Ok(Some(change)) => {
                self.list.sel.clear();
                self.rebuild();
                self.snack_of_edit(
                    s::removed_from_playlist(&name),
                    Some(Undo::Removed(id, Box::new(change))),
                )
            }
            Ok(None) => Task::none(),
            Err(e) => self.not_saved("playlist", &e),
        }
    }

    /// Moves a row of a playlist in Custom order (drag, Alt+↑/↓).
    pub(super) fn move_playlist_row(&mut self, from: usize, to: usize) -> Task<Message> {
        let Page::Playlist(PlRef::User(id)) = self.page.clone() else {
            return Task::none();
        };
        if from == to {
            return Task::none();
        }
        let (Some(&a), Some(&b)) = (self.x.pl_positions.get(from), self.x.pl_positions.get(to))
        else {
            return Task::none();
        };
        match self.x.stores.move_in_playlist(&id, a, b) {
            Ok(true) => {
                self.rebuild();
                self.list.sel.clear();
                self.list.sel.move_to(to, false);
                self.reveal(to)
            }
            Ok(false) => Task::none(),
            Err(e) => self.not_saved("playlist", &e),
        }
    }

    /// The heart of the bar and the big player: filled when the playing track is a favorite.
    pub fn heart<'a>(&self, size: f32, isz: f32, fg: iced::Color) -> iced::Element<'a, Message> {
        let p = self.look.p;
        let song = self.playing_standing();
        let on = song.is_some_and(|i| {
            self.lib
                .core
                .get(i)
                .is_some_and(|t| self.x.stores.is_favorite(&t.id.0))
        });
        crate::ui::components::icon_button(
            crate::ui::icons::Icon::Favorite,
            size,
            isz,
            fg,
            None,
            on,
            song.map(|i| xm(X::Favorite(Arc::from([i])))),
            if on {
                s::remove_favorite()
            } else {
                s::favorite()
            },
            p,
        )
    }

    /// The anchor for a page's ⋮ (used by views).
    pub fn page_menu_message(r: Rectangle) -> Message {
        Message::Menu(super::MenuKind::Page, r)
    }

    /// Folder rows' page.
    pub fn folder_at(&self, i: usize) -> Option<&Arc<FolderNode>> {
        self.list.folders.get(i)
    }
}

/// The form of the editor of several files, from the tags `read` finds in them. Once the dialog
/// that waits for it is gone (`open`) no further file is read, and the answer reaches nobody.
fn read_for_bulk(
    files: Vec<(PathBuf, String)>,
    open: &Weak<()>,
    read: impl Fn(&Path) -> Result<TagSnapshot, String>,
) -> Result<Box<BulkForm>, String> {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    for (p, id) in files {
        if open.strong_count() == 0 {
            return Err(s::tag_stopped().to_string());
        }
        match read(&p) {
            Ok(tags) => found.push((p, id, tags)),
            Err(why) => unread.push((id, why)),
        }
    }
    let mut form = BulkForm::new(found);
    form.left_out.extend(unread);
    if form.files.is_empty() {
        Err(s::bulk_nothing().to_string())
    } else {
        Ok(Box::new(form))
    }
}

pub const DIALOG_FIELD: &str = "dialog-field";
/// The list of a form's fields, in the one dialog that has it.
pub const FORM_LIST: &str = "form-list";

/// Where Folders starts: the tree's root, or below it while a folder holds nothing but one other
/// folder. A computer's paths start at `/`, so a library in /home/me/Music opens on Music, not
/// on "home" (the phone's volume roots already sit at the storage's top).
pub fn folder_top(tree: &FolderTree) -> Arc<FolderNode> {
    let mut node = tree.root.clone();
    while node.tracks.is_empty() && node.folders.len() == 1 {
        node = node.folders[0].clone();
    }
    node
}

/// Those of `ids` whose files still are not there, looked for now: a drive may have come or
/// gone since the scan. As the scan has it (`lj_core::reach`), a file is gone only when the
/// library folder it was in is there and the folder nearest to it lists something.
fn still_gone(ids: Vec<String>, folders: &[PathBuf]) -> Vec<String> {
    let lists = |dir: &Path| std::fs::read_dir(dir).is_ok_and(|mut d| d.any(|e| e.is_ok()));
    let gone = |id: &String| {
        let Some(path) = lj_core::pathcodec::decode(id) else {
            return false;
        };
        let missing = std::fs::symlink_metadata(&path)
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let near = || path.ancestors().skip(1).find(|d| d.exists());
        let at_home = |near: &Path| {
            (folders.iter()).any(|f| {
                let prefix = lj_core::reach::dir_prefix(f);
                id.starts_with(&prefix) && lj_core::reach::dir_prefix(near).starts_with(&prefix)
            })
        };
        missing && near().is_some_and(|d| at_home(d) && lists(d))
    };
    ids.into_iter().filter(gone).collect()
}

/// The phone's rule for the output level: steps of 0.5 dB; a raise moves 3 dB at most at once
/// (a loud surprise is worse than a second click); -30..0 dB.
pub fn preamp_step(current: i32, wanted: i32) -> i32 {
    let wanted = ((wanted as f32 / 50.0).round() as i32) * 50;
    let wanted = if wanted > current {
        wanted.min(current + 300)
    } else {
        wanted
    };
    wanted.clamp(-3000, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_of_several_files_reads_none_further_once_it_is_closed() {
        let files = || -> Vec<(PathBuf, String)> {
            (0..3)
                .map(|i| (PathBuf::from(format!("{i}.mp3")), i.to_string()))
                .collect()
        };
        let asked = std::cell::Cell::new(0);
        let dialog = std::cell::RefCell::new(Some(Arc::new(())));
        let open = Arc::downgrade(dialog.borrow().as_ref().unwrap());
        let count = |_: &Path| {
            asked.set(asked.get() + 1);
            Err::<TagSnapshot, _>(String::new())
        };
        assert!(read_for_bulk(files(), &open, count).is_err());
        assert_eq!(asked.replace(0), 3);
        // Closed while the first file is read.
        let closed = |p: &Path| {
            drop(dialog.take());
            count(p)
        };
        assert!(read_for_bulk(files(), &open, closed).is_err());
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_file_that_is_not_shown_says_why() {
        let file = std::env::temp_dir().join(format!("lj-show-{}, 'one'.mp3", std::process::id()));
        let mut asked = None;
        let show = |p: &Path| {
            asked = Some(p.to_path_buf());
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        };
        let why = show_file(file.clone(), show).unwrap_err();
        assert_eq!(asked.as_ref(), Some(&file));
        assert_eq!(why, FileTrouble::Missing(file.clone()));
        // The file is there: what was not found is the file manager.
        std::fs::write(&file, "x").unwrap();
        let none = |_: &Path| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        let why = show_file(file.clone(), none).unwrap_err();
        assert_eq!(why, FileTrouble::NotOpened(file.clone()));
        assert!(why.words().contains(&*file.to_string_lossy()));
        assert_eq!(show_file(file.clone(), |_| Ok(())), Ok(()));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn folders_start_below_the_single_chain_from_the_root() {
        let track = |path: &str| -> lj_library::Track {
            Arc::new(lj_library::TrackDescriptor {
                id: lj_library::TrackId(format!("{path}/a.mp3")),
                folder_path: Some(path.to_string()),
                ..lj_library::TrackDescriptor::default()
            })
        };
        let tree = FolderTree::build(&[track("/home/me/Music/Rock"), track("/home/me/Music/Jazz")]);
        assert_eq!(folder_top(&tree).path, "home/me/Music");
        let tree = FolderTree::build(&[track("/home/me/Music"), track("/home/me/Music/Jazz")]);
        assert_eq!(folder_top(&tree).path, "home/me/Music");
        let tree = FolderTree::build(&[track("/a/x"), track("/b/y")]);
        assert_eq!(folder_top(&tree).path, "");
    }

    #[test]
    fn a_hidden_file_not_there_shows_its_name_as_it_is_written() {
        let id = lj_core::pathcodec::encode(std::path::Path::new("/m/100% Pure.mp3"));
        let rows = hidden_rows(&[], &BTreeSet::from([id]));
        assert_eq!(rows[0].title, "100% Pure.mp3");
    }

    #[test]
    fn the_flat_list_of_folders_goes_by_name() {
        let track = |path: &str| -> lj_library::Track {
            Arc::new(lj_library::TrackDescriptor {
                id: lj_library::TrackId(format!("{path}/a.mp3")),
                folder_path: Some(path.to_string()),
                ..lj_library::TrackDescriptor::default()
            })
        };
        let paths = [
            "/m/b/Abba",
            "/m/a/Zebra",
            "/m/a/beatles",
            "/m/a/Élan",
            "/m/a/!!!",
        ];
        let tree = FolderTree::build(&paths.map(track));
        let names = |dir| -> Vec<String> {
            let folders = flat_folders(&tree, dir);
            folders.iter().map(|f| f.name().to_string()).collect()
        };
        assert_eq!(
            names(SongSortDirection::Ascending),
            ["Abba", "beatles", "Élan", "Zebra", "!!!"]
        );
        assert_eq!(
            names(SongSortDirection::Descending),
            ["Zebra", "Élan", "beatles", "Abba", "!!!"]
        );
    }

    #[test]
    fn hidden_tracks_go_by_the_alphabet() {
        let hidden = ["/m/Zebra.mp3", "/m/Élan.mp3", "/m/abba.mp3"].map(String::from);
        let rows = hidden_rows(&[], &BTreeSet::from(hidden));
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["abba.mp3", "Élan.mp3", "Zebra.mp3"]);
    }

    #[test]
    fn a_file_is_gone_only_from_a_folder_that_is_there() {
        let dir = std::env::temp_dir().join(format!("lj-gone-{}", std::process::id()));
        let (here, away) = (dir.join("here"), dir.join("away"));
        std::fs::create_dir_all(here.join("empty")).unwrap();
        std::fs::write(here.join("kept.mp3"), b"x").unwrap();
        let id = |p: PathBuf| lj_core::pathcodec::key(&p);
        let gone = id(here.join("was").join("a.mp3"));
        let asked = vec![
            gone.clone(),
            id(here.join("kept.mp3")),
            // A mount point left empty, a drive that is out, a place off the list, no path.
            id(here.join("empty").join("b.mp3")),
            id(away.join("c.mp3")),
            id(dir.join("d.mp3")),
            "phone:42".to_string(),
        ];
        assert_eq!(still_gone(asked, &[here, away]), [gone]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn output_level_moves_in_half_decibels_and_raises_slowly() {
        assert_eq!(preamp_step(-1000, -1020), -1000);
        assert_eq!(preamp_step(-1000, -1030), -1050);
        assert_eq!(preamp_step(-3000, 0), -2700);
        assert_eq!(preamp_step(0, -5000), -3000);
        assert_eq!(preamp_step(-100, 400), 0);
    }

    #[test]
    fn information_format_line() {
        assert_eq!(
            format_line("FLAC", 34_200_000, 271_000),
            "FLAC \u{b7} 1\u{2009}010 kbps \u{b7} 34.2 MB"
        );
        assert_eq!(size_words(850_000), "850 KB");
    }

    #[test]
    fn sort_names_round_trip() {
        for f in [FolderSort::Name, FolderSort::Recent, FolderSort::Modified] {
            assert_eq!(folder_sort_of(folder_sort_name(f)), f);
        }
    }
}
