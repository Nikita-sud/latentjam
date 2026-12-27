// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's state, its messages, start-up and subscriptions. `update.rs` changes the state,
//! `crate::views` draws it.

pub mod add_file;
pub mod backup;
mod chooser;
pub mod clock;
pub mod cover_edit;
#[cfg(test)]
mod cover_shots;
pub mod coverpick;
pub mod data;
pub mod delete;
#[cfg(test)]
mod delete_tests;
pub mod duplicates;
#[cfg(test)]
mod edit_tests;
pub mod eq_presets;
#[cfg(test)]
mod exit_tests;
pub mod extra;
#[cfg(test)]
mod file_tests;
mod focus;
pub mod foryou;
pub mod gate;
pub mod hearts;
pub mod interrupted;
#[cfg(all(test, unix))]
mod interrupted_tests;
pub mod keys;
pub mod library;
pub mod listens;
pub mod look;
pub mod lyrics;
pub mod m3u;
pub mod map;
mod menus;
pub mod outbox;
pub mod outputs;
#[cfg(test)]
mod own_use_tests;
pub mod pace;
pub mod page_order;
mod picked;
pub mod playlist_edits;
#[cfg(test)]
mod privacy_tests;
pub mod queue_edits;
pub mod release;
pub mod search;
pub mod smart_page;
mod source;
#[cfg(test)]
mod source_tests;
pub mod stats;
#[cfg(test)]
mod tag_e2e;
pub mod tagform;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod threads_tests;
mod tour;
mod update;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced::futures::channel::mpsc;
use iced::futures::StreamExt as _;
use iced::widget::scrollable;
use iced::{keyboard, window, Point, Rectangle, Size, Subscription, Task};
use lj_core::library::{Library, ScanEvent, ScanProgress, ScanStats};
use lj_library::{AlbumSort, SongSort, SongSortDirection};
use lj_player::{Command, PlayerState, SleepRequest, TrackDescriptor, TrackId};

use crate::covers::{self, Covers, FileKey, Memory, Thumb};
use crate::patch::{self, Route};
use crate::settings::{Settings, ThemePref};
use crate::theme::accent::{identity_seed, Accent, Fade};
use crate::theme::{rgb, Look, Shape};
use crate::ui::layout::Frame;
use crate::ui::menu::Entry;
use crate::ui::selection::{Mods, Selection};
use crate::Deps;
use library::{Lib, Sections};

/// Every page. The first nine are the sidebar's, in its order (Ctrl+1…9).
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    ForYou,
    Map,
    Playlists,
    Tracks,
    Albums,
    Artists,
    Genres,
    Folders,
    Statistics,
    Settings,
    Search,
    Album(String),
    /// By the name in the tags, `None` for the songs that name none: a place in the library is
    /// another artist's after the next scan.
    Artist(Option<String>),
    Genre(Option<String>),
    Playlist(extra::PlRef),
    /// A folder of the tree, by its key.
    Folder(String),
    /// A collection opened from a For You card, by its key.
    Mix(String),
}

impl Page {
    pub const SIDEBAR: [Page; 9] = [
        Page::ForYou,
        Page::Map,
        Page::Playlists,
        Page::Tracks,
        Page::Albums,
        Page::Artists,
        Page::Genres,
        Page::Folders,
        Page::Statistics,
    ];

    /// Pages that show a list of tracks the selection and the keyboard work on.
    pub fn is_track_list(&self) -> bool {
        matches!(
            self,
            Page::Tracks
                | Page::Search
                | Page::Album(_)
                | Page::Artist(_)
                | Page::Genre(_)
                | Page::Playlist(_)
                | Page::Folder(_)
                | Page::Folders
                | Page::Mix(_)
        )
    }

    /// The sidebar entry a page belongs to.
    pub fn section(&self) -> Option<Page> {
        match self {
            Page::Album(_) => Some(Page::Albums),
            Page::Artist(_) => Some(Page::Artists),
            Page::Genre(_) => Some(Page::Genres),
            Page::Playlist(_) => Some(Page::Playlists),
            Page::Folder(_) => Some(Page::Folders),
            // A region's tracks, opened from the Map.
            Page::Mix(k) if k.starts_with("map:") => Some(Page::Map),
            Page::Mix(_) => Some(Page::ForYou),
            Page::Search => None,
            p => Some(p.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Queue,
    Lyrics,
}

/// What a click on a track row did.
#[derive(Clone, Copy, Debug)]
pub enum RowEvent {
    Press(usize, Mods),
    Double(usize),
    Context(usize, Point),
    More(usize, Rectangle),
    /// The play glyph over the cover.
    Play(usize),
    /// A click on an album, an artist, a genre or a folder.
    Open(usize, Mods),
}

#[derive(Clone, Copy, Debug)]
pub enum QueueEvent {
    Press(usize),
    Double(usize),
    Context(usize, Point),
    More(usize, Rectangle),
    DragStart(usize),
    Drop(usize, usize),
    DragCancel,
    AutoScroll(f32),
}

/// What a menu item does. Lists are song indices into [`Lib::songs`].
#[derive(Clone, Debug)]
pub enum Act {
    Play(Arc<[usize]>, usize),
    Shuffle(Arc<[usize]>),
    PlayNext(Arc<[usize]>),
    AddToQueue(Arc<[usize]>),
    Album(String),
    Artist(usize),
    QueuePlay(usize),
    QueueRemove(usize),
    QueueMove(usize, usize),
    Sleep(SleepRequest),
    SortTracks(SongSort),
    /// An artist page's albums.
    SortArtistAlbums(AlbumSort),
    SortAlbums(AlbumSort),
    SelectAll,
    /// The playback mode, from the mode button's menu.
    Mode(lj_player::ShuffleMode),
    /// How many tracks SMART keeps queued ahead.
    SmartQueueLength(i32),
    /// "SMART from here": SMART mode, then this list played from this track.
    SmartFrom(Arc<[usize]>, usize),
    X(extra::X),
    ForYou(foryou::Fy),
    Map(map::Mp),
    M3u(m3u::M3),
}

/// Menus that open under a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    Sort,
    Player,
    Album,
    Selection,
    /// The ⋮ of the page that is open (a playlist, a folder).
    Page,
    /// The mode button's own menu (a right-click: the phone's hold).
    Mode,
    /// The queue's "Add to playlist": the whole queue.
    SaveQueue,
    /// Under an artist line that names several: which of this song's.
    Artists(usize),
}

#[derive(Debug, Clone)]
pub enum Message {
    Player(Box<PlayerState>),
    ScanProgress(u64, ScanProgress),
    /// A scan's files (already shared: the window's thread copies nothing) and its counts.
    ScanFinished(
        u64,
        Arc<[lj_core::Track]>,
        Arc<ScanStats>,
        Arc<lj_core::ScanReach>,
    ),
    LibraryReady(u64, Arc<Lib>),
    AddFolder,
    FolderPicked(Option<PathBuf>),
    /// A file or folder dialog could not be shown: nothing on this system shows one (Linux).
    NoFileChooser,
    Refresh,
    Go(Page),
    /// The album at this place in the Albums page's order (the tour, which knows no keys).
    GoAlbumAt(usize),
    Back,
    Scrolled(scrollable::Viewport),
    QueueScrolled(scrollable::Viewport),
    Row(RowEvent),
    Queue(QueueEvent),
    /// Scroll the list so this item is at the top.
    Jump(usize),
    ToggleSortDir,
    ShuffleAll,
    ClearSelection,
    Menu(MenuKind, Rectangle),
    CloseMenu,
    Submenu(usize),
    /// The open menu's entries were scrolled, to this offset.
    MenuScrolled(f32),
    Act(Act),
    Toggle,
    Next,
    Previous,
    CycleRepeat,
    CycleMode,
    SeekPreview(f32),
    SeekCommit,
    SeekWheel(f32),
    ToggleTime,
    Volume(f32),
    Mute,
    TogglePanel(Panel),
    ClosePanel,
    BigPlayer(bool),
    /// "Playing from" was clicked.
    OpenSource,
    Covers(Vec<covers::Done>),
    Lyrics(String, Option<lj_tags::Lyrics>),
    /// The file of this song could not be read for its words.
    LyricsUnread(String),
    /// A hand on the lyrics list (`true`: its scrollbar pressed) or leaving it.
    LyricsHand(bool),
    /// The timer of a hand's hold on the lyrics list is due.
    LyricsHoldOver,
    /// A timed lyric line clicked: play from its time.
    LyricsSeek(i64),
    /// Where the lyrics list is and where the line being sung wants it (`lyrics::follow_line`).
    LyricsAimed(lyrics::Aimed),
    /// A frame while the accent changes or the lyrics list travels.
    Frame,
    Resized(Size),
    Scale(f32),
    /// The window moved (its top-left corner, logical pixels).
    Moved(Point),
    /// Esc that a focused field took for itself (it only drops the focus there): with a dialog
    /// open it still closes the dialog.
    FieldEscape,
    /// Write the window's place if nothing moved it since the request of that number.
    SavePlace(u64),
    /// What the window is, asked as it moved, or (with the request's number) before its place is
    /// written.
    WindowNow(Option<u64>, crate::place::Now),
    /// The screen the window opened on: fit a remembered place to it.
    Screen(Option<Size>),
    /// The desktop's own light/dark answer on Linux (gsettings), used when the window system
    /// gave none.
    DesktopTheme(Option<bool>),
    Window(window::Id),
    SystemTheme(iced::theme::Mode),
    SetTheme(ThemePref),
    SetShape(Shape),
    /// Settings → Appearance's colours, cloud and player background.
    Look(look::Lk),
    Pages(page_order::Po),
    /// The window's language: one of the phone's, or none for the system's.
    SetLanguage(Option<crate::i18n::Lang>),
    ToggleRemaining,
    SearchInput(String),
    /// Enter in the search field; the system repeats it while the key is held.
    SearchSubmit,
    /// Enter let go, wherever it was pressed.
    EnterReleased,
    /// The search's threads answer.
    Search(search::Sx),
    /// The listening history changed (`ListeningHistory::watch`).
    HistoryChanged,
    Key(keyboard::Key, keyboard::Modifiers),
    /// The key is still held: the system repeats it.
    KeyHeld(keyboard::Key, keyboard::Modifiers),
    /// A command of the system menu bar (macOS), as the action its shortcut would give.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MenuAction(keys::Action),
    /// The window was asked to close (macOS only: elsewhere closing ends the program).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    CloseRequested,
    /// The window got the keyboard, or lost it.
    Focus(bool),
    /// The window is on screen again (macOS tells: it was covered, hidden or on another Space).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Returned,
    /// Round two: favorites, playlists, folders, statistics, settings, dialogs.
    X(extra::X),
    /// The For You page.
    ForYou(foryou::Fy),
    /// The Map page.
    Map(map::Mp),
    /// M3U playlists in and out.
    M3u(m3u::M3),
    /// Settings → Local backup: export and restore.
    Backup(backup::Bk),
    /// Settings → Local backup: a listening history imported.
    Listens(listens::Ls),
    /// Settings → Library → Audio duplicates.
    Duplicates(duplicates::Dp),
    /// Settings → Library → Interrupted saves.
    Interrupted(interrupted::Is),
    /// A request from outside the window (a playlist file opened with the app, the system's
    /// media controls).
    Outside(crate::Outside),
    /// A press the anchor widget took before the button under it.
    Nothing,
    /// Settings → Sound's sound devices.
    Output(outputs::Out),
}

/// An open menu: where it is and what it holds.
pub struct OpenMenu {
    pub entries: Vec<Entry<Act>>,
    pub at: Point,
    pub width: f32,
    /// How far its entries are scrolled, when they are more than the window holds.
    pub scroll: f32,
    /// The submenu that is open: the entry's index, where its box goes and how wide it is.
    pub sub: Option<(usize, Point, f32)>,
    /// The queue's row it is of: the queue may move on under it (`queue_changed`).
    pub queue_row: Option<(usize, TrackId)>,
}

/// The rows of the page shown, when it is a list.
#[derive(Default)]
pub struct ListState {
    /// Song indices in display order (track pages), or group indices (Artists, Genres).
    pub sections: Sections<usize>,
    /// The folder rows of a Folders page, as `Item::Folder` counts them.
    pub folders: Vec<Arc<lj_library::FolderNode>>,
    pub sel: Selection,
    /// The songs of the selected rows, and the selection's revision they are of.
    pub picked: (u64, Arc<[usize]>),
    pub scroll: f32,
    pub height: f32,
}

/// A submenu is this wide at least; wider when an item needs it ([`crate::ui::menu::width`]).
pub const SUBMENU_MIN: f32 = 220.0;
pub const MAIN_LIST: &str = "main-list";
/// The entries of the open menu and of its submenu, where they scroll.
pub const MENU_LIST: &str = "menu-list";
pub const SUBMENU_LIST: &str = "submenu-list";
pub const QUEUE_LIST: &str = "queue-list";
pub const LYRICS_LIST: &str = "lyrics-list";
pub const SEARCH_FIELD: &str = "search-field";

pub struct App {
    pub deps: Deps,
    /// The commands to the player ([`App::send`]).
    outbox: outbox::Outbox,
    /// The file opened from outside the library that plays, and its key, looked at on the disk
    /// once: the pages ask at every redraw.
    outside_key: std::cell::RefCell<Option<(String, Option<FileKey>)>>,
    pub library: Library,
    pub lib: Arc<Lib>,
    pub scanning: Option<ScanProgress>,
    pub scan_generation: u64,
    pub settings: Settings,
    pub system_dark: Option<bool>,
    /// The system's preferred languages, read at the start ("System default" follows them).
    pub system_languages: Vec<String>,
    pub look: Look,
    pub window: Option<window::Id>,
    pub size: Size,
    /// The window's top-left corner as last reported, and the requests to save it.
    pub at: Option<Point>,
    pub place_gen: u64,
    /// The request at which the window was asked what it is, until it answers.
    pub place_asked: Option<u64>,
    pub scale: f32,
    pub page: Page,
    pub back: Vec<(Page, f32)>,
    pub list: ListState,
    pub track_sort: (SongSort, SongSortDirection),
    pub album_sort: (AlbumSort, SongSortDirection),
    pub search: String,
    /// The search engine's state (`search`).
    pub searching: search::Searching,
    pub ps: PlayerState,
    /// Where the seek line is held while it is dragged (ms), and the drag itself: one that began
    /// in a song before this one goes on with no place.
    pub seeking: Option<f32>,
    pub held_line: Option<keys::HeldLine>,
    /// Where the volume's move going on began, and when it last changed.
    volume_move: Option<(f32, i64)>,
    /// The seek of an arrow held down, and that of the wheel over the seek line with the time of
    /// its last turn (`Clock::steady_ms`).
    pub seek_key: keys::HeldSeek,
    pub seek_wheel: keys::HeldSeek,
    pub wheel_at: Option<i64>,
    /// Enter pressed in the search field is still down.
    pub enter_held: bool,
    pub panel: Option<Panel>,
    /// Which of the player's reports are drawn.
    pub gate: gate::Gate,
    /// The seek line and the clock as a picture of their own (macOS; see `crate::patch`).
    pub patch: Arc<patch::Shared>,
    /// The analysis' own card (or its failures) is on screen: its status comes at once.
    pub analysis_watched: Arc<std::sync::atomic::AtomicBool>,
    /// Rings the analysis' thread (`analysis_updates`); the thread ends with the window.
    pub analysis_wake: pace::WakeGuard,
    /// The window has the keyboard.
    pub focused: bool,
    pub big: bool,
    pub menu: Option<OpenMenu>,
    pub queue_scroll: f32,
    pub queue_height: f32,
    pub queue_sel: Option<usize>,
    /// Its song: rows move when the queue changes (`queue_changed`).
    pub queue_sel_id: Option<TrackId>,
    /// The listener's edits of it the player has not answered yet (`ps.queue` shows them).
    pub queue_edits: queue_edits::QueueEdits,
    pub drag: Option<usize>,
    pub lyrics: Option<(String, Option<lj_tags::Lyrics>)>,
    /// How many reads of lyrics were asked for: only the last one's answer counts.
    lyrics_asked: Arc<std::sync::atomic::AtomicU64>,
    /// The playing song's file could not be read for its words: tried again as it plays.
    lyrics_unread: bool,
    /// How the lyrics list follows the line being sung.
    pub lyrics_follow: lyrics::Follow,
    /// The lyrics list's travel to that line.
    pub lyrics_glide: lyrics::Glide,
    pub covers: Covers,
    pub memory: Memory,
    pub no_picture: HashSet<FileKey>,
    pub seeds: HashMap<FileKey, Option<[u8; 3]>>,
    pub fade: Fade,
    /// The track the accent is for, and whether its colour is known yet.
    pub accent_for: Option<(String, bool)>,
    /// Round two's state: lists, dialogs, pages.
    pub x: extra::State,
    /// What SMART and the player were last told of SMART (see [`App::sync_smart`]).
    pub smart_sent: SmartSent,
    /// The newest start of For You's or the Map's, one that waits for SMART's plan or a row SMART
    /// goes on after: an older one's plan is dropped (`ForYouPlaybackLauncher`, which both share).
    launch: u64,
    /// The For You page's model and state.
    pub fy: foryou::ForYou,
    /// The Map page's state.
    pub map: map::MapState,
    /// The Map's layout and the library's regions, found on a thread of their own (its inputs
    /// are passed on by `App::sync_map_service`, its snapshots come as `Mp::Snapshot`).
    pub map_service: Arc<lj_smart_service::map_service::MapService>,
    /// The time and zone For You and Statistics are built for (the machine's; tests pin it).
    pub clock: clock::Clock,
    /// The sound devices Settings → Sound offers.
    pub outputs: outputs::Outputs,
    /// Settings → Local backup: an export or a restore under way.
    pub backup: backup::BackupState,
    /// Settings → Local backup: a listening history import under way.
    pub listens: listens::ListensState,
    /// Settings → Library → Audio duplicates: what the finder found.
    pub dups: duplicates::DupState,
    /// Settings → Library → Interrupted saves: the tag saves that were cut off.
    pub interrupted: interrupted::Interrupted,
    /// When each heart was given (`hearts`).
    pub hearts: hearts::Hearts,
    /// Settings → Appearance: the blurred cover behind the big player.
    pub look_state: look::LookState,
    /// Settings → Pages: the chosen and the dragged row.
    pub page_state: page_order::PageState,
}

/// What the window last passed on about SMART, so only a change is passed on.
#[derive(Debug, Default)]
pub struct SmartSent {
    pub lists: Option<u64>,
    pub exclusions: Option<u64>,
    pub available: Option<bool>,
    pub settings: Option<lj_smart_service::SmartSettings>,
    pub queue_length: Option<i32>,
}

/// Thumbnail sizes (logical px) and their designed radius.
pub const ROW_COVER: (f32, f32) = (40.0, 10.0);
pub const BAR_COVER: (f32, f32) = (56.0, 12.0);
pub const TILE_COVER: (f32, f32) = (44.0, 10.0);
pub const HERO_COVER: (f32, f32) = (200.0, 24.0);
pub const BIG_COVER: (f32, f32) = (380.0, 24.0);

impl App {
    pub fn boot(deps: Deps) -> (App, Task<Message>) {
        let library = Library::open(&deps.dirs);
        let x = extra::State::open(&deps.dirs.data);
        let fy = foryou::ForYou::new(&deps.dirs.data, lj_platform::LocalZone::system());
        let hearts = hearts::Hearts::in_dir(&deps.dirs.data);
        let settings = Settings::load(&deps.dirs.data);
        let opening = page_order::opening_page(&settings);
        // The tests speak English whatever this computer's languages are.
        let system_languages = if cfg!(test) {
            Vec::new()
        } else {
            lj_platform::languages::preferred_languages()
        };
        crate::i18n::set(crate::i18n::choose(&settings.language, &system_languages));
        // The tests that draw set the faces up themselves (`lang_shots`).
        if !cfg!(test) {
            crate::fonts::install(crate::i18n::lang(), &system_languages);
        }
        let (player_tx, player_rx) = mpsc::unbounded();
        // Not every report of the player is drawn: see `gate`. With the seek line a picture of
        // its own (`patch`), a steady report only moves the picture, here on the player's thread.
        let gate = gate::Gate::new(x.window_shown.clone());
        let picture = patch::Shared::new(patch::Mode::get());
        deps.player.subscribe(Box::new({
            let gate = gate.clone();
            let player_tx = player_tx.clone();
            let picture = picture.clone();
            move |s: &PlayerState| {
                picture.note_position(s.position_ms);
                match gate.route(s, picture.live_at(s.position_ms)) {
                    Route::Update => {
                        let _ = player_tx.unbounded_send(s.clone());
                    }
                    Route::Patch => picture.steady(s.position_ms),
                    Route::Drop => {}
                }
            }
        }));
        let (covers, done_rx) = Covers::start(&deps.dirs.cache);
        let shape = Shape::from_name(&settings.shape).unwrap_or_default();
        let dark = settings.theme != ThemePref::Light;
        let p = look::palette(dark, &settings);
        let track_sort = (
            match settings.track_sort.as_str() {
                "artist" => SongSort::Artist,
                "recent" => SongSort::Recent,
                "modified" => SongSort::Modified,
                _ => SongSort::Title,
            },
            if settings.track_desc {
                SongSortDirection::Descending
            } else {
                SongSortDirection::Ascending
            },
        );
        let album_sort = (
            match settings.album_sort.as_str() {
                "artist" => AlbumSort::Artist,
                "year" => AlbumSort::Year,
                "recent" => AlbumSort::Recent,
                _ => AlbumSort::Title,
            },
            if settings.album_desc {
                SongSortDirection::Descending
            } else {
                SongSortDirection::Ascending
            },
        );
        let (map_service, map_updates) = start_map_service(&deps.dirs.data, &deps.player);
        let mut app = App {
            ps: deps.player.state(),
            outbox: outbox::Outbox::new(deps.player.sender()),
            outside_key: Default::default(),
            deps,
            library,
            lib: Arc::new(Lib::default()),
            scanning: None,
            scan_generation: 0,
            settings,
            system_dark: None,
            system_languages,
            look: Look { p, shape },
            window: None,
            size: Size::new(
                crate::ui::layout::DEFAULT_WINDOW.0,
                crate::ui::layout::DEFAULT_WINDOW.1,
            ),
            at: None,
            place_gen: 0,
            place_asked: None,
            scale: 1.0,
            page: opening,
            back: Vec::new(),
            list: ListState::default(),
            track_sort,
            album_sort,
            search: String::new(),
            searching: Default::default(),
            seeking: None,
            held_line: None,
            volume_move: None,
            seek_key: keys::HeldSeek::default(),
            seek_wheel: keys::HeldSeek::default(),
            wheel_at: None,
            enter_held: false,
            panel: None,
            big: false,
            menu: None,
            queue_scroll: 0.0,
            queue_height: 600.0,
            queue_sel: None,
            drag: None,
            queue_sel_id: None,
            queue_edits: Default::default(),
            lyrics: None,
            lyrics_asked: Default::default(),
            lyrics_unread: false,
            lyrics_follow: lyrics::Follow::default(),
            lyrics_glide: lyrics::Glide::default(),
            covers,
            memory: Memory::new(48 << 20),
            no_picture: HashSet::new(),
            seeds: HashMap::new(),
            fade: Fade::settled(Accent::target(None, &p)),
            accent_for: None,
            x,
            gate,
            patch: picture,
            analysis_watched: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            analysis_wake: pace::WakeGuard(Arc::new(pace::Wake::default())),
            focused: true,
            smart_sent: SmartSent::default(),
            launch: 0,
            fy,
            map: map::MapState::default(),
            map_service,
            clock: clock::Clock::system(),
            // The tests give their own devices; none of this computer's is listed.
            outputs: outputs::Outputs::new(if cfg!(test) {
                outputs::Source::none()
            } else {
                outputs::Source::system()
            }),
            backup: backup::BackupState::default(),
            dups: duplicates::DupState::default(),
            interrupted: interrupted::Interrupted::default(),
            hearts,
            listens: listens::ListensState::default(),
            look_state: look::LookState::default(),
            page_state: page_order::PageState::default(),
        };
        // The settings a restore left untaken (a stop during it, or just after): taken first, so
        // all below starts from them.
        let restored = app.take_settings_left_by_a_restore();
        app.sync_smart();
        app.list.height = app.size.height;
        let player_updates = Task::run(player_rx, |s| Message::Player(Box::new(s)));
        let lists_written = Task::run(app.x.stores.listen_written(), |()| {
            Message::X(extra::X::ListsWritten)
        });
        let analysis_updates = Task::batch([analysis_updates(&app), map_updates, lists_written]);
        let cover_results = Task::run(done_rx.ready_chunks(64), Message::Covers);
        #[cfg(target_os = "macos")]
        let menu = {
            let (tx, rx) = mpsc::unbounded();
            lj_platform::install_app_menu(page_order::menu_titles(&app.settings), move |c| {
                use keys::Action;
                use lj_platform::MenuCommand as C;
                let _ = tx.unbounded_send(Message::MenuAction(match c {
                    C::Settings => Action::Settings,
                    C::AddFolder => Action::AddFolder,
                    C::Refresh => Action::Refresh,
                    C::Search => Action::Search,
                    C::Queue => Action::Queue,
                    C::Lyrics => Action::Lyrics,
                    C::BigPlayer => Action::BigPlayer,
                    C::Page(n) => Action::Tab(usize::from(n)),
                    C::Back => Action::Back,
                    C::TogglePlay => Action::Toggle,
                    C::Next => Action::Next,
                    C::Previous => Action::Previous,
                    C::VolumeUp => Action::Volume(0.05),
                    C::VolumeDown => Action::Volume(-0.05),
                    C::Mute => Action::Mute,
                    C::Shuffle => Action::Mode,
                    C::Repeat => Action::Repeat,
                    C::Favorite => Action::Favorite,
                    C::Information => Action::Info,
                    C::EditTags => Action::EditTags,
                }));
            });
            Task::run(rx, |m| m)
        };
        #[cfg(not(target_os = "macos"))]
        let menu = Task::none();
        let scan = if app.library.folders().is_empty() {
            Task::none()
        } else {
            app.start_scan()
        };
        let window = window::latest().and_then(|id| Task::done(Message::Window(id)));
        // macOS: a click on the Dock icon, or Window > LatentJam, brings back the window that
        // closing only hid.
        #[cfg(target_os = "macos")]
        let window = Task::batch([
            window,
            window::latest().and_then(window::raw_id::<Message>).then({
                let gate = app.gate.clone();
                let player = app.deps.player.clone();
                let player_tx = player_tx.clone();
                let picture = app.patch.clone();
                let analysis_wake = app.analysis_wake.0.clone();
                move |raw| {
                    // The seek line's picture can be laid from the next frame on.
                    picture.set_window(raw);
                    lj_platform::on_reopen(move || lj_platform::show_window(raw));
                    // The title bar over the window's top: gone in full screen, back after it.
                    // The window is laid out again with what is true now.
                    {
                        let player = player.clone();
                        let player_tx = player_tx.clone();
                        lj_platform::on_title_bar_height(raw, move |height| {
                            crate::ui::layout::set_title_bar(height);
                            let _ = player_tx.unbounded_send(player.state());
                        });
                    }
                    // Closed, hidden (⌘H), in the Dock, wholly covered, on another Space, or the
                    // screen asleep: nothing is drawn. Back on screen: one frame with what is
                    // true now.
                    let gate = gate.clone();
                    let player = player.clone();
                    let player_tx = player_tx.clone();
                    let analysis_wake = analysis_wake.clone();
                    let (back_tx, back_rx) = mpsc::unbounded();
                    lj_platform::on_window_visibility(raw, move |seen| {
                        gate.shown.store(seen, std::sync::atomic::Ordering::Relaxed);
                        if seen {
                            // A status held while the window was away goes now.
                            analysis_wake.ring();
                            let now = player.state();
                            gate.reset();
                            if gate.take(&now) {
                                let _ = player_tx.unbounded_send(now);
                            }
                            let _ = back_tx.unbounded_send(());
                        }
                    });
                    Task::run(back_rx, |()| Message::Returned)
                }
            }),
        ]);
        // On Windows the title bar and the taskbar show the program's icon only when the window is
        // given it; elsewhere the package carries it.
        #[cfg(target_os = "windows")]
        let window = Task::batch([
            window,
            window::latest()
                .and_then(window::raw_id::<Message>)
                .then(|raw| {
                    lj_platform::set_window_icons(raw);
                    // The start went by last time's answer about the graphics card: now that
                    // the window is up, the system is asked again for the next start.
                    lj_platform::ask_graphics_card_again();
                    Task::none()
                }),
        ]);
        let theme = Task::batch([
            iced::system::theme().map(Message::SystemTheme),
            if cfg!(target_os = "linux") {
                extra::run_blocking(crate::ui::desktop_theme::ask, Message::DesktopTheme)
            } else {
                Task::none()
            },
        ]);
        app.on_player_change();
        // The privacy switch reaches the player before anything plays from the window.
        app.send(Command::SetHistoryEnabled(app.settings.save_history));
        app.send(Command::SetRememberSearches(app.settings.remember_searches));
        let plays = match app.page {
            Page::Statistics => Task::batch([app.load_plays(), app.load_history()]),
            _ => app.load_plays(),
        };
        // The song left from last time: its lyrics are read now, so its Lyrics button shows.
        let lyrics = app.load_lyrics();
        // The tag saves a closed program cut off, read once now (Settings lists them).
        let interrupted = app.update_interrupted(interrupted::Is::Refresh);
        // A backup restore the last stop cut off, which the start finished before the window:
        // which way it went, said once.
        let left_restore = app.tell_left_restore();
        // A "Clear history" the last stop cut off that the start could not finish.
        let left_clearing = app.tell_left_clearing();
        // What the last run's work on music files had to say once its window was gone.
        let last_words = app.tell_last_words();
        // A duplicate merge the last stop cut off part-way: its record finishes it now, off the
        // window's thread. Nothing is read when no record is there.
        let leftover_merge = app.finish_interrupted_merges();
        // The system says when a sound device comes or goes, on a thread of its own: the window
        // is only sent word.
        let devices = if cfg!(test) {
            Task::none()
        } else {
            let (tx, rx) = mpsc::unbounded();
            lj_audio::on_output_devices_changed(move || {
                let _ = tx.unbounded_send(Message::Output(outputs::Out::Changed));
            });
            Task::run(rx, |m| m)
        };
        // Told by the log itself, on the thread that changed it: a listen recorded, an import, a
        // merge, the log cleared or restored. The watcher lets go once the window is gone.
        let history_news = match app.deps.player.shared_history() {
            Some(history) => {
                let (tx, rx) = mpsc::unbounded();
                history.watch(Box::new(move || tx.unbounded_send(()).is_ok()));
                Task::run(rx.ready_chunks(16), |_| Message::HistoryChanged)
            }
            None => Task::none(),
        };
        let outside = match app.deps.outside.take() {
            Some(rx) => Task::run(rx, Message::Outside),
            None => Task::none(),
        };
        (
            app,
            Task::batch([
                restored,
                outside,
                history_news,
                devices,
                player_updates,
                analysis_updates,
                cover_results,
                scan,
                menu,
                window,
                theme,
                plays,
                lyrics,
                interrupted,
                left_restore,
                left_clearing,
                last_words,
                leftover_merge,
                tour::start(),
            ]),
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed {
                    key,
                    modified_key,
                    physical_key,
                    modifiers,
                    repeat,
                    ..
                } => {
                    let key = keys::layout_free(key, &modified_key, physical_key, modifiers);
                    Some(if repeat {
                        Message::KeyHeld(key, modifiers)
                    } else {
                        Message::Key(key, modifiers)
                    })
                }
                _ => None,
            }),
            window::resize_events().map(|(_, s)| Message::Resized(s)),
            iced::event::listen_with(|e, s, _| match e {
                iced::Event::Window(window::Event::Rescaled(s)) => Some(Message::Scale(s)),
                iced::Event::Window(window::Event::Moved(p)) => Some(Message::Moved(p)),
                iced::Event::Window(window::Event::Focused) => Some(Message::Focus(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Focus(false)),
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) if s == iced::event::Status::Captured => Some(Message::FieldEscape),
                iced::Event::Keyboard(keyboard::Event::KeyReleased {
                    key: keyboard::Key::Named(keyboard::key::Named::Enter),
                    ..
                }) => Some(Message::EnterReleased),
                _ => None,
            }),
            iced::system::theme_changes().map(Message::SystemTheme),
        ];
        #[cfg(target_os = "macos")]
        subs.push(window::close_requests().map(|_| Message::CloseRequested));
        // Ticks only while the accent changes or the lyrics list travels: an idle window draws
        // nothing.
        if self.ticking() {
            subs.push(Subscription::run(ticks));
        }
        Subscription::batch(subs)
    }

    /// The window wants frames: the accent changes, or the lyrics list travels to its line.
    pub fn ticking(&self) -> bool {
        self.fade.running(Instant::now()) || self.lyrics_glide.running()
    }

    pub fn title(&self) -> String {
        match &self.ps.track {
            Some(t) if self.ps.playing => format!(
                "{} \u{2014} {}",
                t.title.as_deref().unwrap_or_default(),
                crate::strings::APP
            ),
            _ => crate::strings::APP.to_string(),
        }
    }

    pub fn theme(&self) -> iced::Theme {
        let p = self.look.p;
        iced::Theme::custom(
            "LatentJam".to_string(),
            iced::theme::Palette {
                background: p.bg,
                text: p.on,
                primary: p.primary,
                success: p.smart,
                warning: p.smart,
                danger: p.err,
            },
        )
    }

    pub fn send(&self, c: Command) {
        self.outbox.send(c);
    }

    /// [`App::send`] of a command that names `songs`.
    pub fn send_songs(
        &self,
        songs: &Arc<[usize]>,
        command: impl FnOnce(Vec<TrackDescriptor>) -> Command + Send + 'static,
    ) {
        let (lib, songs) = (Arc::clone(&self.lib), Arc::clone(songs));
        self.outbox
            .send_made(songs.len(), move || command(lib.descriptors(&songs)));
    }

    /// Tells the player of a file written anew, from any thread.
    fn reread(&self) -> impl Fn(&std::path::Path) + Send + 'static {
        let player = self.deps.player.sender();
        move |path| {
            let _ = player.send(Command::Reread(vec![path.to_path_buf()]));
        }
    }

    /// SMART can be chosen: "Use SMART" is on and this copy has the analysis models.
    pub fn smart_available(&self) -> bool {
        self.settings.smart_enabled
            && !matches!(self.x.analysis.state, lj_app_analysis::State::NoModels)
    }

    /// Passes on to SMART and the player what changed of SMART's inputs since the last time:
    /// the hearts and playlists, the exclusions, the settings, whether SMART can be chosen.
    /// Called after every message; a comparison of a few numbers when nothing changed.
    pub fn sync_smart(&mut self) {
        let smart = self.deps.smart.clone();
        let first_favorites = self.x.stores.take_first_favorites();
        let stores = &self.x.stores;
        if self.smart_sent.lists != Some(stores.lists_revision) {
            self.smart_sent.lists = Some(stores.lists_revision);
            // A list that could not be read is not an empty one: nothing is diffed against it
            // (it would take every heart back, with its time) until it reads, which moves the
            // revision on again.
            if stores.favorites_known {
                // The heart times follow the same changes (`launchFavoriteRecorder`,
                // AppGraph.kt:359). The list as first read goes first: a heart given with that
                // read is a change to it, and gets its time.
                if let Some(first) = &first_favorites {
                    self.hearts
                        .observe(first, self.settings.save_history, self.clock.now_ms());
                }
                self.hearts.observe(
                    &stores.favorite_list,
                    self.settings.save_history,
                    self.clock.now_ms(),
                );
                smart.set_favourites(stores.favorite_list.clone());
            }
            if stores.playlists_known {
                smart.set_playlists(
                    stores
                        .playlist_list
                        .iter()
                        .map(|p| lj_smart::SmartPlaylist {
                            track_ids: p.track_ids.clone(),
                            include_in_smart: p.include_in_smart,
                        })
                        .collect(),
                );
            }
        }
        if self.smart_sent.exclusions != Some(stores.exclusions_revision) {
            // The first time the service read the file itself.
            if self.smart_sent.exclusions.is_some() {
                smart.exclusions_changed();
            }
            self.smart_sent.exclusions = Some(stores.exclusions_revision);
        }
        let settings = lj_smart_service::SmartSettings {
            enabled: self.settings.smart_enabled,
            learn_from_habits: self.settings.learn_from_habits,
            artist_variety: self.settings.artist_variety,
        };
        if self.smart_sent.settings != Some(settings) {
            // "Use SMART" off stops the analysis too, as on the phone (AppGraph.setSmartEnabled):
            // it is SMART's, and nothing else of the desktop app uses it yet.
            if self
                .smart_sent
                .settings
                .is_none_or(|s| s.enabled != settings.enabled)
            {
                self.deps.analysis.set_enabled(settings.enabled);
            }
            self.smart_sent.settings = Some(settings);
            smart.set_settings(settings);
        }
        let available = self.smart_available();
        if self.smart_sent.available != Some(available) {
            self.smart_sent.available = Some(available);
            self.send(Command::SetSmartAvailable(available));
        }
        let length = self.settings.smart_queue_length;
        if self.smart_sent.queue_length != Some(length) {
            self.smart_sent.queue_length = Some(length);
            self.send(Command::SetSmartQueueLength(length));
        }
    }

    /// The seek line and the clock are drawn as a picture of their own in this frame: a mode is
    /// on, the window is known, and nothing that would spoil it lies over them. Under the
    /// window's drawing that is a dialog: its shade over the hole is mixed with the picture by
    /// the system, in another way than the window mixes it with the surface around, and the
    /// place showed as a darker block. Over the window's drawing it is anything at all.
    pub fn picture_on(&self) -> bool {
        self.patch.open()
            && match self.patch.mode() {
                patch::Mode::Off => false,
                patch::Mode::Under => self.x.dialog.is_none(),
                patch::Mode::Over => {
                    self.menu.is_none() && self.x.dialog.is_none() && self.x.snack.is_none()
                }
            }
    }

    /// The seek line on screen that can be held; the narrow bar's only shows.
    pub(super) fn seek_line(&self) -> Option<keys::SeekLine> {
        if self.ps.track.is_none()
            || (!self.big && self.frame().mode == crate::ui::layout::Mode::Narrow)
        {
            return None;
        }
        Some(keys::SeekLine {
            big: self.big,
            picture: self.picture_on(),
            // Only where a picture can stand for it is it another widget over the cover.
            backdrop: self.big
                && self.patch.mode() == crate::patch::Mode::Under
                && self.backdrop().is_some(),
        })
    }

    /// The positions between which the window shows the same, the seek line and clock aside:
    /// with the words of a song that know their times on screen, from the line being sung to
    /// the next one; else always.
    pub fn quiet(&self) -> (i64, i64) {
        let all = (i64::MIN, i64::MAX);
        if self.panel != Some(Panel::Lyrics) {
            return all;
        }
        let Some((_, Some(l))) = &self.lyrics else {
            return all;
        };
        // The rows light up a little before their time (`lyrics::LEAD_MS`).
        patch::quiet(
            lyrics::Timeline::new(&l.lines).changes(),
            self.ps.position_ms,
        )
    }

    /// The line sung at `position_ms` in the playing song's lyrics, for the bubble over the seek
    /// line while it is dragged: only lyrics that know their times and are already read, and
    /// never a blank line (PlayerSeekBar.kt:126-133).
    pub fn lyric_at(&self, position_ms: i64) -> Option<&str> {
        let playing = &self.ps.track.as_ref()?.id.0;
        let Some((id, Some(l))) = &self.lyrics else {
            return None;
        };
        if id != playing || !l.synced() {
            return None;
        }
        let line = &l.lines[lyrics::Timeline::new(&l.lines).active_at(position_ms)?].text;
        (!lj_tags::kt::is_blank(line)).then_some(line.as_str())
    }

    /// The Lyrics button is shown: the song playing has lyrics with a word in them, read (the
    /// phone shows its button only then, NowPlayingScreen.kt:400-411 and 542-553), or the panel
    /// is open, so the button that closes it stays.
    pub fn lyrics_button(&self) -> bool {
        let playing = self.ps.track.as_ref().map(|t| &t.id.0);
        self.panel == Some(Panel::Lyrics)
            || matches!(&self.lyrics, Some((id, Some(_))) if Some(id) == playing)
    }

    /// The analysis' card in Settings, or the list of its failures, is on screen.
    pub fn analysis_on_screen(&self) -> bool {
        let card = !self.page_hidden()
            && self.page == Page::Settings
            && self.x.section == extra::Section::Smart;
        card || matches!(self.x.dialog, Some(extra::Dialog::AnalysisFailures))
            || self.map_indexing()
    }

    /// The page is out of sight: under the big player, or in a narrow window with the queue or the
    /// lyrics in its place. No key acts on what it has selected then.
    pub fn page_hidden(&self) -> bool {
        self.big || (self.panel.is_some() && self.frame().mode == crate::ui::layout::Mode::Narrow)
    }

    pub fn frame(&self) -> Frame {
        Frame::new(
            self.size.width,
            self.size.height,
            self.panel.is_some() && !self.big,
        )
    }

    /// No song is known yet because the library is being read: nothing is "empty" for now.
    pub fn first_reading(&self) -> bool {
        self.scanning.is_some() && self.lib.core.is_empty()
    }

    pub fn start_scan(&mut self) -> Task<Message> {
        let (tx, rx) = mpsc::unbounded();
        self.scanning = Some(ScanProgress::default());
        self.scan_generation += 1;
        let generation = self.scan_generation;
        self.library
            .start_scan(self.deps.tag_reader.clone(), move |ev| {
                let msg = match ev {
                    ScanEvent::Progress(p) => Message::ScanProgress(generation, p),
                    // Made shared here, on the scan's thread.
                    ScanEvent::Finished(r) => {
                        let tracks: Arc<[lj_core::Track]> = Arc::from(r.tracks);
                        // The scan's cache file and tag buffers are freed by now.
                        crate::prio::give_back_freed_memory();
                        Message::ScanFinished(
                            generation,
                            tracks,
                            Arc::new(r.stats),
                            Arc::new(r.reach),
                        )
                    }
                };
                let _ = tx.unbounded_send(msg);
            });
        Task::run(rx, |m| m)
    }

    /// The accent's colours for this frame.
    pub fn paints(&self) -> crate::theme::accent::Paints {
        self.fade
            .at(Instant::now())
            .paints_at(&self.look.p, self.cloud_scale())
    }

    /// The ring around what the keys are on (a For You card): the accent's ink, the colour of
    /// the Map's ring around a chosen dot and of the playing row's title, in either theme.
    pub fn focus_ring(&self) -> iced::Color {
        self.paints().ink
    }

    /// The thumbnail of song `i` at a size, asking for it when it is not ready.
    pub fn thumb(
        &self,
        song: usize,
        (side, radius): (f32, f32),
    ) -> Option<iced::widget::image::Handle> {
        let s = self.lib.songs.get(song)?;
        self.thumb_of(s.key, &self.lib.core[song].path, side, radius, false)
    }

    /// The same for a song [`first_with_picture`](Self::first_with_picture) chose: the window is
    /// told should it have none, and goes on to the next one.
    pub fn thumb_or_next(
        &self,
        song: usize,
        (side, radius): (f32, f32),
    ) -> Option<iced::widget::image::Handle> {
        let s = self.lib.songs.get(song)?;
        self.thumb_of(s.key, &self.lib.core[song].path, side, radius, true)
    }

    /// The thumbnail of a song kept outside the library's list (an open dialog's).
    pub fn thumb_of_track(
        &self,
        t: &lj_core::Track,
        (side, radius): (f32, f32),
    ) -> Option<iced::widget::image::Handle> {
        let key = FileKey::of(&t.path, t.file_size, t.mtime_ms);
        self.thumb_of(key, &t.path, side, radius, false)
    }

    pub fn thumb_of(
        &self,
        key: FileKey,
        path: &std::path::Path,
        side: f32,
        radius: f32,
        accent: bool,
    ) -> Option<iced::widget::image::Handle> {
        if self.has_no_picture(key) {
            return None;
        }
        let t = self.thumb_key(key, side, radius);
        if let Some(h) = self.memory.peek(&t) {
            return Some(h.clone());
        }
        self.covers.request(t, path, accent);
        // While this size is read, another size of the same picture, scaled (the big player's
        // cover changes size with the window; the bar's small one is always there).
        self.memory.nearest(&t).cloned()
    }

    /// Whether the file is known to have no picture.
    pub fn has_no_picture(&self, key: FileKey) -> bool {
        self.no_picture.contains(&key) || self.covers.has_no_picture(key)
    }

    pub fn thumb_key(&self, key: FileKey, side: f32, radius: f32) -> Thumb {
        let px = (side * self.scale).round().clamp(1.0, 2048.0) as u16;
        let r = (self.look.r(radius) * self.scale).round() as u16;
        Thumb { key, px, radius: r }
    }

    /// Re-aims the accent and the lyrics at the playing track.
    pub fn on_player_change(&mut self) {
        let id = self.ps.track.as_ref().map(|t| t.id.0.clone());
        let known = match &id {
            None => true,
            Some(id) => match self.standing_song(id) {
                None => true,
                Some(i) => {
                    let key = self.lib.songs[i].key;
                    self.has_no_picture(key) || self.seeds.contains_key(&key)
                }
            },
        };
        let same = self.accent_for.as_ref().map(|(a, k)| (Some(a), *k))
            == Some((id.as_ref(), known))
            || (self.accent_for.is_none() && id.is_none());
        if same {
            return;
        }
        self.accent_for = id.clone().map(|i| (i, known));
        self.forget_outside_key();
        let seed = self.seed_for_playing();
        match seed {
            Some(s) => self
                .fade
                .go(Accent::target(s, &self.look.p), Instant::now()),
            // Not known yet: keep the old colour until the cover answers.
            None => {
                if let Some(t) = &self.ps.track {
                    if let Some(i) = self.standing_song(&t.id.0) {
                        let key = self.lib.songs[i].key;
                        let path = self.lib.core[i].path.clone();
                        let thumb = self.thumb_key(key, BAR_COVER.0, BAR_COVER.1);
                        self.covers.request(thumb, &path, true);
                    } else {
                        // A file opened from outside the library: its own path names it.
                        let path = t.file().unwrap_or_default();
                        if let Some(key) = self.playing_key() {
                            let thumb = self.thumb_key(key, BAR_COVER.0, BAR_COVER.1);
                            self.covers.request(thumb, &path, true);
                        }
                    }
                }
            }
        }
    }

    /// `Some(seed)` when the accent of the playing track is decided (`Some(None)`: neutral);
    /// `None` while its cover is still being read.
    pub(super) fn seed_for_playing(&self) -> Option<Option<iced::Color>> {
        let Some(t) = &self.ps.track else {
            return Some(None);
        };
        if let Some(seed) = self.fixed_seed() {
            return Some(seed);
        }
        let key = self.playing_key()?;
        if self.has_no_picture(key) {
            return Some(Some(identity_seed(&t.id.0)));
        }
        let seed = self.seeds.get(&key)?;
        Some(seed.map(|[r, g, b]| rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32)))
    }

    /// The playing track's file key; of a merged copy, whose own file may be gone, the kept
    /// song's.
    pub fn playing_key(&self) -> Option<FileKey> {
        let t = self.ps.track.as_ref()?;
        if let Some(i) = self.standing_song(&t.id.0) {
            return Some(self.lib.songs[i].key);
        }
        let uri = t.audio_uri.as_deref()?;
        if let Some((of, key)) = &*self.outside_key.borrow() {
            if of == uri {
                return *key;
            }
        }
        let path = t.file()?;
        let key = std::fs::metadata(&path).ok().map(|meta| {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            FileKey::of(&path, meta.len(), mtime)
        });
        *self.outside_key.borrow_mut() = Some((uri.to_string(), key));
        key
    }

    /// The file may have changed: looked at again when next asked for.
    pub(super) fn forget_outside_key(&self) {
        *self.outside_key.borrow_mut() = None;
    }

    /// The playing track's length: the player's word, else the tags'.
    pub fn duration_ms(&self) -> i64 {
        let tags = self
            .ps
            .track
            .as_ref()
            .and_then(|t| t.duration_ms)
            .unwrap_or(0);
        if self.ps.duration_ms > 0 {
            self.ps.duration_ms
        } else {
            tags
        }
    }

    /// The playing track's cover at a size, when it is ready.
    pub fn playing_thumb(&self, (side, radius): (f32, f32)) -> Option<iced::widget::image::Handle> {
        let t = self.ps.track.as_ref()?;
        if let Some(i) = self.playing_standing() {
            return self.thumb(i, (side, radius));
        }
        let key = self.playing_key()?;
        let path = t.file()?;
        self.thumb_of(key, &path, side, radius, false)
    }

    #[cfg(test)]
    pub fn descriptors(&self, songs: &[usize]) -> Vec<TrackDescriptor> {
        self.lib.descriptors(songs)
    }

    /// Song index of the playing track, when it is in the library.
    pub fn playing_song(&self) -> Option<usize> {
        let t = self.ps.track.as_ref()?;
        self.lib.by_id.get(&t.id.0).copied()
    }

    /// The track that stands for `id`: itself while the library shows it, else the one a merge of
    /// duplicates kept for it. A merged copy that plays on, or still stands in the queue, is the
    /// kept track's song: a heart or a playlist row under its own id would be in no list.
    pub(super) fn standing_id(&self, id: &str) -> String {
        // Between a merge and the library built after it the copy is still in the old one.
        let hidden = &self.x.stores.hidden_set;
        let shown = |id: &str| self.lib.by_id.contains_key(id) && !hidden.contains(id);
        self.dups.merges.survivor_of(id, &shown)
    }

    /// Song index of the track that stands for `id` ([`Self::standing_id`]), when it is in the
    /// library. Not for what is done to the file itself (its tags, the Trash): that is the kept
    /// track's file.
    pub(super) fn standing_song(&self, id: &str) -> Option<usize> {
        self.lib.by_id.get(&self.standing_id(id)).copied()
    }

    /// [`Self::standing_song`] of the playing track.
    pub(super) fn playing_standing(&self) -> Option<usize> {
        self.standing_song(&self.ps.track.as_ref()?.id.0)
    }

    pub fn is_dark(&self) -> bool {
        match self.settings.theme {
            ThemePref::Dark => true,
            ThemePref::Light => false,
            ThemePref::System => self.system_dark.unwrap_or(true),
        }
    }
}

/// About 60 ticks a second while subscribed. Not `window::frames()`: a renderer without vsync
/// (tiny-skia, Xvfb) answers every redraw at once, and the 220 ms fade became a busy loop of
/// hundreds of redraws. The thread ends at the first tick after the subscription is dropped.
/// The analysis' status, read twice a second on a thread of its own and passed on only when it
/// changed and the window is on screen: at most two updates a second while its card is shown,
/// one in four seconds otherwise (the sidebar's line; a change of state comes at once), none
/// while idle or hidden. See `pace`.
/// Starts the map service over the data folder, and the task that brings its snapshots in as
/// `Mp::Snapshot` (the service tells at most four times a second while a layout runs; a burst of
/// tellings comes in as one snapshot, the newest).
fn start_map_service(
    data: &std::path::Path,
    player: &lj_player::Player,
) -> (
    Arc<lj_smart_service::map_service::MapService>,
    Task<Message>,
) {
    use lj_smart_service::map_service::{MapService, MapServiceConfig};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let (tx, rx) = mpsc::unbounded::<()>();
    let mut config = MapServiceConfig::new(data.to_path_buf());
    config.on_change = Some(Box::new(move || {
        let _ = tx.unbounded_send(());
    }));
    let playing = Arc::new(AtomicBool::new(false));
    config.playing = Some({
        let playing = Arc::clone(&playing);
        Arc::new(move || playing.load(Relaxed))
    });
    player.subscribe(Box::new(move |s| playing.store(s.playing, Relaxed)));
    let service = Arc::new(MapService::start(config));
    let reader = service.reader();
    let updates = Task::run(rx.ready_chunks(16), move |_| {
        Message::Map(map::Mp::Snapshot(reader.snapshot()))
    });
    (service, updates)
}

fn analysis_updates(app: &App) -> Task<Message> {
    use std::sync::atomic::Ordering::Relaxed;
    let (tx, rx) = mpsc::unbounded();
    let shown = app.x.window_shown.clone();
    let watched = app.analysis_watched.clone();
    let wake = app.analysis_wake.0.clone();
    let first = app.deps.analysis.status();
    let mut latest = first.state.clone();
    let mut pace = pace::Pace::new(first.state.clone(), Instant::now());
    let _ = tx.unbounded_send(Box::new(first));
    let mut seen = app.deps.analysis.revision();
    // Each new status rings the thread; the watcher lets go once the thread is gone.
    let bell = Arc::downgrade(&wake);
    app.deps
        .analysis
        .watch_while(Box::new(move |_| match bell.upgrade() {
            Some(bell) => {
                bell.ring();
                true
            }
            None => false,
        }));
    // Held weakly, and the loop ends with the window (`WakeGuard`) or its listener: this thread
    // must not keep the analysis (and its scheduler's thread) alive after the window that asked
    // is gone. It sleeps until rung, or until a waiting status is due (`pace`).
    let analysis = Arc::downgrade(&app.deps.analysis);
    std::thread::Builder::new()
        .name("lj-ui-analysis".into())
        .spawn(move || loop {
            let due = if shown.load(Relaxed) {
                pace.due(watched.load(Relaxed), &latest)
            } else {
                None
            };
            if wake.wait(due) == pace::Woke::Closed || tx.is_closed() {
                break;
            }
            let Some(analysis) = analysis.upgrade() else {
                break;
            };
            let now = analysis.revision();
            if now != seen {
                seen = now;
                pace.changed();
            }
            if !shown.load(Relaxed) || !pace.pending() {
                continue;
            }
            let status = analysis.status();
            drop(analysis);
            latest = status.state.clone();
            let at = Instant::now();
            let watched = watched.load(Relaxed);
            if pace.due(watched, &latest).is_some_and(|d| d <= at)
                && pace.send(watched, &status.state, at)
                && tx.unbounded_send(Box::new(status)).is_err()
            {
                break;
            }
        })
        .ok();
    Task::run(rx, |s| Message::X(extra::X::Analysis(s)))
}

fn ticks() -> impl iced::futures::Stream<Item = Message> {
    let (tx, rx) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("lj-ui-ticks".into())
        .spawn(move || {
            let mut tx = tx;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(16));
                match tx.try_send(Message::Frame) {
                    Ok(()) => {}
                    Err(e) if e.is_full() => {}
                    Err(_) => break,
                }
            }
        })
        .ok();
    rx
}
