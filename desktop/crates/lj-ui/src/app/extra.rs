// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Round two of the window: favorites, playlists, folders, "Remove from LatentJam", statistics,
//! settings, recent searches, and the Information / Edit tags dialogs. Its state lives in
//! [`State`] (`App::x`), its messages in [`X`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::widget::operation;
use iced::{Rectangle, Task};
use lj_backup::clearing::LeftClearing;
use lj_dsp::EqSettings;
use lj_library::{
    AutoPlaylist, AutoPlaylistKind, FolderNode, FolderSort, FolderTree, Playlist, PlaylistSort,
    PlaylistTrackChange, SongSortDirection,
};
use lj_player::{ClearOutcome, Command, PlayerErrorKind};

use super::data::{Plays, Stores};
use super::library::{Lib, Sections};
use super::m3u::M3;
use super::stats::{Period, StatsData};
use super::tagform::{self, BulkForm, Field, Saved, TagForm};
use super::{Act, App, Message, Page};
use crate::strings as s;
use crate::ui::menu::{Entry, Item as MenuItem};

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

/// What Undo on the snackbar puts back.
#[derive(Clone, Debug)]
pub enum Undo {
    Hide(Vec<String>),
    Playlist(Box<Playlist>, usize),
    Removed(String, Box<PlaylistTrackChange>),
    /// A duplicate merge or a "Not duplicates".
    Duplicates(super::duplicates::Undone),
}

pub struct Snack {
    pub id: u64,
    pub text: String,
    pub undo: Option<Undo>,
}

/// What Information shows of a file.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub song: usize,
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
    /// New playlist (with these songs) or Rename (that playlist).
    Name {
        rename: Option<String>,
        songs: Arc<[usize]>,
        value: String,
    },
    Info(Info),
    Tags {
        song: usize,
        form: Option<Box<TagForm>>,
        error: Option<String>,
        saving: bool,
        discard: bool,
    },
    Bulk {
        count: usize,
        /// Opened as "Edit album": the album's fields lead.
        album: bool,
        form: Option<Box<BulkForm>>,
        error: Option<String>,
        saving: bool,
        discard: bool,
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
    /// "Forget this save?"
    ForgetSave(Box<super::interrupted::InterruptedSave>),
}

impl Dialog {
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
            } => f.changed_count() > 0,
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
    PlayFolder(FolderPlay),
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
    /// Changing a cover: the editors' and a playlist's.
    Cover(super::cover_edit::Ce),
    TagsReady(u64, Result<Box<TagForm>, String>),
    BulkReady(u64, Result<Box<BulkForm>, String>),
    Input(Field, String),
    BulkRemove(Field),
    BulkKeep(Field),
    Name(String),
    Submit,
    Cancel,
    Discard,
    KeepEditing,
    Saved(u64, Vec<Saved>),
    SnackAction,
    SnackGone(u64),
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
    ExcludeArtist(String),
    /// Settings' exclusions list: let this track (by id) back in.
    IncludeTrackId(String),
    /// Settings' exclusions list: let this artist back in.
    IncludeArtist(String),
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
    pub pl_drag: Option<usize>,
    /// For each row of a playlist page, its place in the playlist's own order.
    pub pl_positions: Vec<usize>,
    /// How many of the playlist's tracks are not in the library.
    pub pl_missing: usize,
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
    /// Playlist files that came before the first library was read (opened with the program
    /// at its start): they are looked up once the library is here (`LibraryReady`).
    pub m3u_waiting: Vec<PathBuf>,
    /// The library was last built while the hidden tracks could not be read (never read in this
    /// run): the listener was told so once (`hidden_unreadable`), not at every rebuild.
    pub hidden_unread_said: bool,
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
            hidden_shown: HIDDEN_STEP,
            eq_scale: std::cell::Cell::new(EQ_SCALE_MIN),
            plays: Arc::new(Plays::default()),
            autos: Vec::new(),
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
            pl_positions: Vec::new(),
            pl_missing: 0,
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
            hidden_unread_said: false,
            clearing_history: None,
            history_left: false,
            plays_asked: 0,
            error_told: None,
            file_told: None,
            smart: Default::default(),
            eq_presets: Default::default(),
            delete: Default::default(),
        }
    }

    fn id(&mut self) -> u64 {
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

pub fn playlist_sort_name(p: PlaylistSort) -> &'static str {
    match p {
        PlaylistSort::Custom => "custom",
        PlaylistSort::Recent => "recent",
        PlaylistSort::Title => "title",
        PlaylistSort::Artist => "artist",
        PlaylistSort::Album => "album",
        PlaylistSort::Duration => "duration",
        PlaylistSort::Plays => "plays",
    }
}

pub fn playlist_sort_of(name: &str) -> PlaylistSort {
    PlaylistSort::ALL
        .into_iter()
        .find(|p| playlist_sort_name(*p) == name)
        .unwrap_or(PlaylistSort::Custom)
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

/// A hidden track in Settings' list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenRow {
    pub id: String,
    pub title: String,
    /// Empty where it is not known: the file is away, or carries no artist.
    pub artist: String,
}

/// How many hidden tracks the list shows at first, and more at each "Show more".
pub const HIDDEN_STEP: usize = 100;

/// The hidden tracks by title; one whose file the last scan did not see, by its file's name.
fn hidden_rows(scanned: &[lj_core::Track], hidden: &BTreeSet<String>) -> Vec<HiddenRow> {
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
                artist: t.artist_line(),
            },
            None => HiddenRow {
                id: id.clone(),
                title: (std::path::Path::new(id).file_name())
                    .map_or_else(|| id.clone(), |n| n.to_string_lossy().into_owned()),
                artist: String::new(),
            },
        })
        .collect();
    rows.sort_by_cached_key(|r| r.title.to_lowercase());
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

fn xm(x: X) -> Message {
    Message::X(x)
}

/// The size of a file in words: "34.2 MB".
pub fn size_words(bytes: u64) -> String {
    s::size_words(bytes)
}

/// "FLAC · 1 010 kbps · 34.2 MB": the bitrate is the file's size over its length.
pub fn format_line(kind: &str, bytes: u64, duration_ms: i64) -> String {
    let mut out = kind.to_string();
    if duration_ms > 0 {
        let kbps = (bytes as f64 * 8.0 / (duration_ms as f64 / 1000.0) / 1000.0).round() as u64;
        out.push_str(&format!(
            " \u{b7} {}",
            s::kbps_words(&group_thousands(kbps))
        ));
    }
    out.push_str(&format!(" \u{b7} {}", size_words(bytes)));
    out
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
        // "Matroska" or "WebM".
        F::Matroska => t.version.clone(),
    }
}

/// Reads what Information shows (on a thread).
fn read_info(song: usize, t: lj_core::Track, plays: Option<i32>) -> Info {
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
    rows.push((s::info_duration(), s::time(t.duration_ms as i64)));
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
    Info {
        song,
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
        let notice = if hidden_known {
            self.x.hidden_unread_said = false;
            Task::none()
        } else if std::mem::replace(&mut self.x.hidden_unread_said, true) {
            Task::none()
        } else {
            eprintln!("[ui] hidden tracks not read: the analysis and SMART wait for them");
            self.show_snack(s::hidden_unreadable().to_string())
        };
        let scanned = self.x.scanned.clone();
        self.x.hidden_rows = hidden_rows(&self.x.scanned, &self.x.stores.hidden_set);
        let mut hidden = self.x.stores.hidden_set.clone();
        // A file caught mid-replace is not played until it is finished (`withoutFilesUnderRepair`).
        hidden.extend(self.interrupted.repairing());
        // The analysis gets every scanned file (hidden ones keep their analysis but are not
        // analysed), once a scan of this session has finished. Rows of files no longer there are
        // dropped only where the scan itself saw that they are gone (`ScanReach`): a drive
        // unplugged, unmounted or come back since is not a deletion, and neither is a folder
        // taken off the list.
        if self.x.scanned_once && hidden_known {
            self.deps.analysis.set_library(
                self.x.scanned.clone(),
                self.x.stores.hidden_set.iter().cloned(),
                (*self.x.scan_reach).clone(),
            );
        }
        // SMART reads the same list (shared, not copied) as soon as there is one: before the
        // first scan of this session it is the one remembered from the last.
        if hidden_known && (!self.x.scanned.is_empty() || self.x.scanned_once) {
            // Before the first scan of this session the reach vouches for nothing.
            self.deps.smart.set_library(
                self.x.scanned.clone(),
                self.x.stores.hidden_set.iter().cloned().collect(),
                (*self.x.scan_reach).clone(),
            );
        }
        let marks: HashSet<String> = self.settings.album_folders.iter().cloned().collect();
        let g = self.scan_generation;
        let build = blocking(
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
                let lib = Arc::new(Lib::build_with(tracks, &marks));
                // The build's scratch (descriptors, keys, maps) is freed by now.
                crate::prio::give_back_freed_memory();
                lib
            },
            move |lib| Message::LibraryReady(g, lib),
        );
        Task::batch([build, notice])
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
            Some(showing) => self.snack(format!("{}\n{text}", showing.text), showing.undo),
            None => self.show_snack(text),
        }
    }

    pub(crate) fn snack(&mut self, text: String, undo: Option<Undo>) -> Task<Message> {
        let id = self.x.id();
        self.x.snack = Some(Snack { id, text, undo });
        blocking(
            move || std::thread::sleep(std::time::Duration::from_secs(6)),
            move |_| xm(X::SnackGone(id)),
        )
    }

    fn refresh_autos(&mut self) {
        let plays = &self.x.plays;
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
    }

    pub fn auto(&self, k: AutoPlaylistKind) -> Option<&AutoPlaylist> {
        self.x.autos.iter().find(|a| a.kind == k)
    }

    pub fn playlist_sort(&self) -> (PlaylistSort, SongSortDirection) {
        let by = playlist_sort_of(&self.settings.playlist_sort);
        let dir = if !by.has_direction() {
            SongSortDirection::Ascending
        } else if self.settings.playlist_desc {
            SongSortDirection::Descending
        } else {
            SongSortDirection::Ascending
        };
        (by, dir)
    }

    pub fn folder_sort(&self) -> (FolderSort, SongSortDirection) {
        (
            folder_sort_of(&self.settings.folder_sort),
            if self.settings.folder_desc {
                SongSortDirection::Descending
            } else {
                SongSortDirection::Ascending
            },
        )
    }

    fn tree(&mut self) -> Arc<FolderTree> {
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
                self.refresh_autos();
                let (by, dir) = self.playlist_sort();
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
                                self.x.pl_missing = ids.len() - tracks.len();
                                (tracks, false, pos)
                            }
                            None => (Vec::new(), false, Vec::new()),
                        },
                        PlRef::Auto(k) => {
                            self.x.pl_missing = 0;
                            let t = self.auto(*k).map(|a| a.tracks.clone()).unwrap_or_default();
                            let n = t.len();
                            (t, *k == AutoPlaylistKind::Favorites, (0..n).collect())
                        }
                    };
                // Auto playlists other than Favorites keep their own order.
                let sortable =
                    matches!(r, PlRef::User(_)) || r == PlRef::Auto(AutoPlaylistKind::Favorites);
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
                Some(one(self.lib.indices(&sorted)))
            }
            Page::Folders | Page::Folder(_) => {
                let tree = self.tree();
                let (_, dir) = self.folder_sort();
                let node = match &self.page {
                    Page::Folder(k) => tree.node(k).cloned(),
                    _ => None,
                };
                if self.page == Page::Folders && self.settings.folders_as_list {
                    // Every folder that holds tracks, flat.
                    let mut nodes: Vec<Arc<FolderNode>> = Vec::new();
                    fn walk(n: &Arc<FolderNode>, out: &mut Vec<Arc<FolderNode>>) {
                        if !n.tracks.is_empty() && !n.path.is_empty() {
                            out.push(n.clone());
                        }
                        for c in &n.folders {
                            walk(c, out);
                        }
                    }
                    walk(&tree.root, &mut nodes);
                    nodes.sort_by(|a, b| lj_library::kt::compare_utf16(&a.path, &b.path));
                    if dir == SongSortDirection::Descending {
                        nodes.reverse();
                    }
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
                if self.x.stats.is_none() {
                    // Asked for in `go`.
                }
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
        let x = |a: X| Some(Act::X(a));
        match &self.page {
            Page::Playlist(PlRef::User(id)) => {
                let smart = self
                    .x
                    .stores
                    .playlist(id)
                    .is_some_and(|p| p.include_in_smart);
                let mut v = vec![MenuItem::new(
                    s::rename(),
                    crate::ui::icons::Icon::Edit,
                    x(X::RenamePlaylist(id.clone())),
                )
                .hint("F2")
                .into()];
                v.extend(self.playlist_cover_items(id));
                v.extend([
                    MenuItem::new(
                        s::add_all_favorites(),
                        crate::ui::icons::Icon::Favorite,
                        (!songs.is_empty()).then(|| Act::X(X::AddAllFavorites(id.clone()))),
                    )
                    .into(),
                    MenuItem::new(
                        s::export_m3u(),
                        crate::ui::icons::Icon::PlaylistPlay,
                        Some(Act::M3u(M3::Export(Some(id.clone())))),
                    )
                    .into(),
                    MenuItem::new(
                        s::keep_together(),
                        crate::ui::icons::Icon::QueueMusic,
                        x(X::ToggleSmart(id.clone())),
                    )
                    .checked(smart)
                    .into(),
                    Entry::Divider,
                    MenuItem::new(
                        s::delete(),
                        crate::ui::icons::Icon::Delete,
                        x(X::DeletePlaylist(id.clone())),
                    )
                    .hint("Del")
                    .danger()
                    .into(),
                ]);
                v
            }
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
            Page::Folder(key) => {
                let marked = self.settings.album_folders.contains(key);
                let mut v = self.play_shuffle_all(songs);
                v.truncate(2);
                v.push(
                    MenuItem::new(
                        s::smart_from_here(),
                        crate::ui::icons::Icon::Mark,
                        self.smart_available()
                            .then_some(Act::X(X::PlayFolder(FolderPlay::Smart))),
                    )
                    .into(),
                );
                v.push(Entry::Divider);
                v.push(
                    MenuItem::new(
                        if marked {
                            s::stop_as_album()
                        } else {
                            s::show_as_album()
                        },
                        crate::ui::icons::Icon::Album,
                        x(X::MarkAlbum(key.clone(), !marked)),
                    )
                    .into(),
                );
                v
            }
            _ => Vec::new(),
        }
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

    pub(super) fn x_sort_menu(&self) -> Option<Vec<Entry<Act>>> {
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
            Page::Playlist(_) => {
                let (cur, dir) = self.playlist_sort();
                Some(
                    PlaylistSort::ALL
                        .into_iter()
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
            }
            Page::Playlist(_) => {
                if !self.playlist_sort().0.has_direction() {
                    return true;
                }
                self.settings.playlist_desc = !self.settings.playlist_desc;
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
        let songs: Vec<usize> = if self.page.is_track_list() && !self.list.sel.is_empty() {
            self.selected()
        } else {
            self.playing_song().into_iter().collect()
        };
        if songs.is_empty() {
            return Task::none();
        }
        self.update_x(X::Favorite(songs.into()))
    }

    pub(super) fn selected(&self) -> Vec<usize> {
        let songs = self.page_songs();
        self.list
            .sel
            .rows()
            .filter_map(|n| songs.get(n).copied())
            .collect()
    }

    pub(super) fn key_info(&mut self) -> Task<Message> {
        let song = if self.page.is_track_list() {
            self.list
                .sel
                .cursor()
                .and_then(|n| self.page_songs().get(n).copied())
        } else {
            None
        }
        .or_else(|| self.playing_song());
        match song {
            Some(s) => self.update_x(X::Info(s)),
            None => Task::none(),
        }
    }

    pub(super) fn key_edit(&mut self) -> Task<Message> {
        let mut songs = if self.page.is_track_list() {
            self.selected()
        } else {
            Vec::new()
        };
        if songs.is_empty() {
            songs.extend(self.playing_song());
        }
        if songs.is_empty() {
            return Task::none();
        }
        self.update_x(X::EditTags(songs.into()))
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
        if !self.page.is_track_list() || self.list.sel.is_empty() {
            return Task::none();
        }
        let songs: Arc<[usize]> = self.selected().into();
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
        match m {
            X::Favorite(songs) => {
                let ids = self.ids(&songs);
                match self.x.stores.toggle_favorites(&ids) {
                    Ok((added, removed)) => {
                        if self.page == Page::Playlist(PlRef::Auto(AutoPlaylistKind::Favorites))
                            || self.page == Page::Playlists
                        {
                            self.rebuild();
                        }
                        let text = if removed > 0 {
                            s::favorites_removed(removed)
                        } else {
                            s::favorites_added(added)
                        };
                        if songs.len() > 1 {
                            return self.snack(text, None);
                        }
                    }
                    Err(e) => eprintln!("[ui] favorites not saved: {e}"),
                }
                Task::none()
            }
            X::Hide(songs) => {
                let ids = self.ids(&songs);
                if ids.is_empty() {
                    return Task::none();
                }
                if let Err(e) = self.x.stores.hide(&ids) {
                    eprintln!("[ui] hidden tracks not saved: {e}");
                    return Task::none();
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
                    songs,
                    value: String::new(),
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
                    songs: Arc::from([]),
                    value,
                });
                Task::batch([
                    operation::focus(DIALOG_FIELD),
                    operation::select_all(DIALOG_FIELD),
                ])
            }
            X::Name(v) => {
                if let Some(Dialog::Name { value, .. }) = &mut self.x.dialog {
                    *value = v;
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
                        self.snack(s::added_to_playlist(&name), None)
                    }
                    Err(e) => {
                        eprintln!("[ui] playlist not saved: {e}");
                        Task::none()
                    }
                }
            }
            X::RemoveFromPlaylist(songs) => {
                let Page::Playlist(PlRef::User(id)) = self.page.clone() else {
                    return Task::none();
                };
                let ids = self.ids(&songs);
                let name = self
                    .x
                    .stores
                    .playlist(&id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                match self.x.stores.remove_from_playlist(&id, &ids) {
                    Ok(Some(change)) => {
                        self.list.sel.clear();
                        self.rebuild();
                        self.snack(
                            s::removed_from_playlist(&name),
                            Some(Undo::Removed(id, Box::new(change))),
                        )
                    }
                    Ok(None) => Task::none(),
                    Err(e) => {
                        eprintln!("[ui] playlist not saved: {e}");
                        Task::none()
                    }
                }
            }
            X::DeletePlaylist(id) => {
                self.menu = None;
                match self.x.stores.delete_playlist(&id) {
                    Ok(Some((pl, at))) => {
                        let text = s::playlist_deleted(&pl.name);
                        let go = if self.page == Page::Playlist(PlRef::User(id)) {
                            self.go_to(Page::Playlists)
                        } else {
                            self.rebuild();
                            Task::none()
                        };
                        let snack = self.snack(text, Some(Undo::Playlist(Box::new(pl), at)));
                        Task::batch([go, snack])
                    }
                    Ok(None) => Task::none(),
                    Err(e) => {
                        eprintln!("[ui] playlist not deleted: {e}");
                        Task::none()
                    }
                }
            }
            X::ToggleSmart(id) => {
                if let Err(e) = self.x.stores.toggle_smart(&id) {
                    eprintln!("[ui] playlist not saved: {e}");
                }
                let on = self
                    .x
                    .stores
                    .playlist(&id)
                    .is_some_and(|p| p.include_in_smart);
                if on {
                    return self.snack(s::keep_together_note().to_string(), None);
                }
                Task::none()
            }
            X::AddAllFavorites(id) => {
                let Some(pl) = self.x.stores.playlist(&id) else {
                    return Task::none();
                };
                let ids: Vec<lj_history::types::TrackId> = pl
                    .track_ids
                    .iter()
                    .filter(|t| self.lib.by_id.contains_key(t))
                    .map(lj_history::types::TrackId::new)
                    .collect();
                let missing: Vec<String> = ids
                    .iter()
                    .map(|t| t.as_str().to_string())
                    .filter(|t| !self.x.stores.is_favorite(t))
                    .collect();
                if missing.is_empty() {
                    return Task::none();
                }
                match self.x.stores.add_favorites(&missing) {
                    Ok(added) => self.snack(s::favorites_added(added), None),
                    Err(e) => {
                        eprintln!("[ui] favorites not saved: {e}");
                        Task::none()
                    }
                }
            }
            X::SortPlaylist(by) => {
                let (cur, dir) = self.playlist_sort();
                let desc = if by == cur && by.has_direction() {
                    dir == SongSortDirection::Ascending
                } else {
                    by.default_direction() == SongSortDirection::Descending
                };
                self.settings.playlist_sort = playlist_sort_name(by).to_string();
                self.settings.playlist_desc = desc;
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                Task::none()
            }
            X::PlDrag(d) => self.playlist_drag(d),
            X::PlaysReady(asked, p) => {
                // A read asked for before a later one (one from before a "Clear history") may
                // land after it: its counts are older, and dropped.
                if asked != self.x.plays_asked {
                    return Task::none();
                }
                self.x.plays = p;
                if matches!(self.page, Page::Playlists | Page::Playlist(_)) {
                    self.rebuild();
                }
                Task::none()
            }
            X::PlayFolder(how) => {
                let Some(node) = self.x.folder.clone() else {
                    return Task::none();
                };
                let (_, dir) = self.folder_sort();
                let songs: Arc<[usize]> = self.lib.indices(&node.all_tracks(dir)).into();
                let source = self.folder_tree_source();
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
                self.go_to(Page::Folders)
            }
            X::SortFolders(by) => {
                let (cur, dir) = self.folder_sort();
                self.settings.folder_desc = if by == cur {
                    dir == SongSortDirection::Ascending
                } else {
                    false
                };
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
                Task::none()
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
                    self.settings.save(&self.deps.dirs.data);
                    self.send(Command::SetHistoryEnabled(true));
                    return Task::none();
                }
                // The phone asks what happens to the history there is; with none, it does not ask.
                if self.x.plays.events == 0 {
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
            X::RememberSearches(on) => {
                self.remember_searches(on);
                Task::none()
            }
            X::SearchesChoice(c) => {
                self.x.dialog = None;
                self.remember_searches(false);
                match c {
                    HistoryChoice::Keep => Task::none(),
                    HistoryChoice::Delete => self.clear_searches(),
                }
            }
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
            X::WebFailed(address) => self.snack(format!("{}\n{address}", s::manage_failed()), None),
            X::RecentPick(q) => self.update(Message::SearchInput(q)),
            X::RecentForget(q) => {
                self.x.stores.forget_search(&q);
                Task::none()
            }
            X::RecentClear => self.clear_searches(),
            X::Info(song) => {
                self.menu = None;
                let Some(t) = self.lib.core.get(song).cloned() else {
                    return Task::none();
                };
                self.x.dialog_for += 1;
                let g = self.x.dialog_for;
                self.x.dialog = Some(Dialog::Info(Info {
                    song,
                    rows: Vec::new(),
                    loading: true,
                }));
                let plays = self.x.plays.count.get(&t.id.0).copied();
                blocking(
                    move || read_info(song, t, plays),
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
                let files: Vec<(PathBuf, String)> = songs
                    .iter()
                    .filter_map(|&i| self.lib.core.get(i))
                    .map(|t| (t.path.clone(), t.id.0.clone()))
                    .collect();
                if files.is_empty() {
                    return Task::none();
                }
                if files.len() == 1 {
                    self.x.dialog = Some(Dialog::Tags {
                        song: songs[0],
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
                self.x.dialog = Some(Dialog::Bulk {
                    count: files.len(),
                    album: false,
                    form: None,
                    error: None,
                    saving: false,
                    discard: false,
                });
                blocking(
                    move || {
                        let read: Vec<_> = files
                            .into_iter()
                            .filter_map(|(p, id)| tagform::read(&p).ok().map(|s| (p, id, s)))
                            .collect();
                        let form = BulkForm::new(read);
                        if form.files.is_empty() {
                            Err(s::bulk_nothing().to_string())
                        } else {
                            Ok(Box::new(form))
                        }
                    },
                    move |r| xm(X::BulkReady(g, r)),
                )
            }
            X::EditAlbum(songs) => {
                let t = self.update_x(X::EditTags(songs));
                if let Some(Dialog::Bulk { album, .. }) = &mut self.x.dialog {
                    *album = true;
                }
                t
            }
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
                    _ => self.x.dialog = None,
                }
                Task::none()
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
                // The save's files are closed: the journal is read again, and swept.
                if g == self.x.dialog_for {
                    if let Some(Dialog::Tags { saving, .. }) | Some(Dialog::Bulk { saving, .. }) =
                        &mut self.x.dialog
                    {
                        *saving = false;
                    }
                }
                let saves = self.update_interrupted(super::interrupted::Is::Refresh);
                if g != self.x.dialog_for {
                    return saves;
                }
                let done = results.iter().filter(|r| **r == Saved::Done).count();
                let failed: Vec<&String> = results
                    .iter()
                    .filter_map(|r| match r {
                        Saved::Failed(w) => Some(w),
                        _ => None,
                    })
                    .collect();
                let rescan = if done > 0 && !self.library.folders().is_empty() {
                    // The scan reads again only the files whose size or time changed.
                    self.start_scan()
                } else {
                    Task::none()
                };
                if failed.is_empty() {
                    self.x.dialog = None;
                    let text = if results.len() > 1 {
                        s::bulk_result(done, results.len())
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
                let words = if results.len() > 1 {
                    format!("{} {}", s::bulk_result(done, results.len()), failed[0])
                } else {
                    failed[0].clone()
                };
                match &mut self.x.dialog {
                    Some(Dialog::Tags { error, saving, .. })
                    | Some(Dialog::Bulk { error, saving, .. }) => {
                        *error = Some(words);
                        *saving = false;
                    }
                    _ => {}
                }
                Task::batch([rescan, saves])
            }
            X::SnackAction => {
                let Some(snack) = self.x.snack.take() else {
                    return Task::none();
                };
                match snack.undo {
                    Some(Undo::Hide(ids)) => {
                        if let Err(e) = self.x.stores.unhide(&ids) {
                            eprintln!("[ui] hidden tracks not saved: {e}");
                            return Task::none();
                        }
                        self.rebuild_library()
                    }
                    Some(Undo::Playlist(pl, at)) => {
                        if let Err(e) = self.x.stores.restore_playlist(&pl, at) {
                            eprintln!("[ui] playlist not restored: {e}");
                        }
                        self.rebuild();
                        Task::none()
                    }
                    Some(Undo::Removed(id, change)) => {
                        if let Err(e) = self.x.stores.undo_remove(&id, &change) {
                            eprintln!("[ui] playlist not restored: {e}");
                        }
                        self.rebuild();
                        Task::none()
                    }
                    Some(Undo::Duplicates(undone)) => self.undo_duplicates(undone),
                    None => Task::none(),
                }
            }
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
                match self.x.stores.toggle_track_exclusion(&[id]) {
                    Ok(true) => self.snack(s::track_excluded().to_string(), None),
                    Ok(false) => self.snack(s::track_included().to_string(), None),
                    Err(e) => {
                        eprintln!("[ui] SMART exclusions not saved: {e}");
                        self.snack(s::exclusion_failed().to_string(), None)
                    }
                }
            }
            X::ExcludeArtist(credit) => match self.x.stores.toggle_artist_exclusion(&credit) {
                Ok(true) => self.snack(s::artist_excluded().to_string(), None),
                Ok(false) => self.snack(s::artist_included().to_string(), None),
                Err(e) => {
                    eprintln!("[ui] SMART exclusions not saved: {e}");
                    self.snack(s::exclusion_failed().to_string(), None)
                }
            },
            X::IncludeTrackId(id) => self.include(Some(&id), None),
            X::IncludeArtist(name) => self.include(None, Some(&name)),
            X::ClearExclusions => match self.x.stores.clear_exclusions() {
                Ok(()) => Task::none(),
                Err(e) => {
                    eprintln!("[ui] SMART exclusions not cleared: {e}");
                    self.snack(s::exclusion_failed().to_string(), None)
                }
            },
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
        match self.x.stores.include(track, artist) {
            Ok(()) => Task::none(),
            Err(e) => {
                eprintln!("[ui] SMART exclusions not saved: {e}");
                self.snack(s::exclusion_failed().to_string(), None)
            }
        }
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
        self.x.plays = Arc::new(Plays::default());
        // Statistics being read from before the clearing are dropped when they come.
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
                return self.snack(lines.join("\n"), snack.undo);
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
            eprintln!("[ui] hidden tracks not saved: {e}");
            return self.snack(s::manage_failed().to_string(), None);
        }
        self.rebuild_library()
    }

    /// Whether there is something for "Clear history" to clear.
    pub fn can_clear_history(&self) -> bool {
        self.x.plays.events > 0 || self.x.plays.to_clear || self.x.history_left
    }

    fn history_off(&mut self, c: HistoryChoice) -> Task<Message> {
        self.settings.save_history = false;
        self.settings.save(&self.deps.dirs.data);
        self.send(Command::SetHistoryEnabled(false));
        if c == HistoryChoice::Delete {
            return self.update_x(X::ClearHistory);
        }
        Task::none()
    }

    fn remember_searches(&mut self, on: bool) {
        self.settings.remember_searches = on;
        self.settings.save(&self.deps.dirs.data);
        self.send(Command::SetRememberSearches(on));
    }

    fn clear_searches(&mut self) -> Task<Message> {
        if self.x.stores.clear_searches() {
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
            }) => {
                let name = value.trim().to_string();
                match rename {
                    Some(id) => {
                        if name.is_empty() {
                            self.x.dialog = Some(Dialog::Name {
                                rename: Some(id),
                                songs,
                                value,
                            });
                            return Task::none();
                        }
                        if let Err(e) = self.x.stores.rename_playlist(&id, &name) {
                            eprintln!("[ui] playlist not renamed: {e}");
                        }
                        self.rebuild();
                        Task::none()
                    }
                    None => {
                        let ids = self.ids(&songs);
                        match self.x.stores.create_playlist(&name, &ids) {
                            Ok(pl) => {
                                if self.page == Page::Playlists {
                                    self.rebuild();
                                }
                                self.snack(s::playlist_created(&pl.name), None)
                            }
                            Err(e) => {
                                eprintln!("[ui] playlist not created: {e}");
                                Task::none()
                            }
                        }
                    }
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
                blocking(
                    move || vec![tagform::save(&recovery, &path, &id, &edits, &seen)],
                    move |r| xm(X::Saved(g, r)),
                )
            }
            Some(Dialog::Bulk {
                count,
                album,
                form: Some(form),
                error,
                saving: false,
                discard,
            }) => {
                if !form.can_save() {
                    self.x.dialog = Some(Dialog::Bulk {
                        count,
                        album,
                        form: Some(form),
                        error,
                        saving: false,
                        discard,
                    });
                    return Task::none();
                }
                let edits = form.edits();
                let (files, seen) = (form.files.clone(), form.seen.clone());
                self.x.dialog = Some(Dialog::Bulk {
                    count,
                    album,
                    form: Some(form),
                    error: None,
                    saving: true,
                    discard: false,
                });
                let g = self.x.dialog_for;
                let recovery = self.deps.dirs.data.join("tag-recovery");
                blocking(
                    move || {
                        files
                            .iter()
                            .zip(&seen)
                            .map(|((p, id), seen)| tagform::save(&recovery, p, id, &edits, seen))
                            .collect()
                    },
                    move |r| xm(X::Saved(g, r)),
                )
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
                self.x.pl_drag = Some(i);
                self.list.sel.clear();
                Task::none()
            }
            PlDrag::Cancel => {
                self.x.pl_drag = None;
                Task::none()
            }
            PlDrag::Scroll(dy) => operation::scroll_by(
                super::MAIN_LIST,
                operation::AbsoluteOffset { x: 0.0, y: dy },
            ),
            PlDrag::Drop(from, to) => {
                self.x.pl_drag = None;
                self.move_playlist_row(from, to);
                Task::none()
            }
        }
    }

    /// Moves a row of a playlist in Custom order (drag, Alt+↑/↓).
    pub(super) fn move_playlist_row(&mut self, from: usize, to: usize) -> bool {
        let Page::Playlist(PlRef::User(id)) = self.page.clone() else {
            return false;
        };
        if from == to {
            return false;
        }
        let (Some(&a), Some(&b)) = (self.x.pl_positions.get(from), self.x.pl_positions.get(to))
        else {
            return false;
        };
        match self.x.stores.move_in_playlist(&id, a, b) {
            Ok(true) => {
                self.rebuild();
                self.list.sel.clear();
                self.list.sel.move_to(to, false);
                true
            }
            Ok(false) => false,
            Err(e) => {
                eprintln!("[ui] playlist not saved: {e}");
                false
            }
        }
    }

    /// The heart of the bar and the big player: filled when the playing track is a favorite.
    pub fn heart<'a>(&self, size: f32, isz: f32, fg: iced::Color) -> iced::Element<'a, Message> {
        let p = self.look.p;
        let song = self.playing_song();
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

pub const DIALOG_FIELD: &str = "dialog-field";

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
        for p in PlaylistSort::ALL {
            assert_eq!(playlist_sort_of(playlist_sort_name(p)), p);
        }
        for f in [FolderSort::Name, FolderSort::Recent, FolderSort::Modified] {
            assert_eq!(folder_sort_of(folder_sort_name(f)), f);
        }
    }
}
