// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Local backup, as the phone's page (BackupSettings in SettingsScreens.kt) over
//! `lj_backup`: Export writes the data folder's backup to a file chosen in the system's "save as"
//! chooser; Import reads a picked file, asks the phone's question (merge or replace, which
//! sections, the replace warning) and restores it off the window's thread. The listening history
//! is held by the player while the restore rewrites it; afterwards the window reads its lists
//! again, takes the restored settings and says what came of it in the phone's words.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;
use lj_backup::settings::{GroupSortOrders, ShapeStyle, SortChoice, ThemeMode};
use lj_backup::{
    export_to_path, read_backup, restore_from_path, restore_outcome, suggested_file_name,
    BackupLibrary, DesktopSettings, RestoreMessage, RestoreMode, RestoreOutcome, RestoreReport,
    RestoredSettings, Section, Sections,
};
use lj_library::{AlbumSort, SongSort, SongSortDirection, TrackDescriptor, TrackId};
use lj_player::Command;

use super::extra::{run_blocking, Dialog};
use super::library::direction;
use super::{App, Message};
use crate::settings::ThemePref;
use crate::strings as s;
use crate::theme::Shape;

/// The file type the choosers offer.
const EXTENSIONS: [&str; 1] = [lj_backup::FILE_EXTENSION];

#[derive(Debug, Clone)]
pub enum Bk {
    /// "Export backup": the system's "save as" chooser.
    Export,
    ExportTo(Option<PathBuf>),
    /// The export ended: written, or why not.
    /// How many kept lines did not fit in the backup (`ExportReport::kept_lines_left_out`), or
    /// why it was not written.
    Exported(Result<(usize, Option<String>), String>),
    /// "Import backup": the system's chooser.
    Import,
    Picked(Option<Vec<PathBuf>>),
    /// The picked file was read: a backup, or what to say instead.
    Read(PathBuf, Result<(), RestoreMessage>),
    /// A section of the restore's question, on or off.
    Toggle(Part),
    /// "Merge": the restore, at once.
    Merge,
    /// "Replace": the warning first.
    AskReplace,
    /// The warning's Cancel: back to the question.
    Back,
    /// The warning's "Replace".
    Replace,
    Restored(Arc<Restored>),
    /// What was chosen and waits for the library is let go.
    CancelWait,
}

/// The sections of the restore's question, in the phone's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Settings,
    Playlists,
    Favorites,
    ListeningHistory,
    RecentSearches,
    HiddenTracks,
    SmartExclusions,
    DuplicateDecisions,
}

impl Part {
    pub const ALL: [Part; 8] = [
        Part::Settings,
        Part::Playlists,
        Part::Favorites,
        Part::ListeningHistory,
        Part::RecentSearches,
        Part::HiddenTracks,
        Part::SmartExclusions,
        Part::DuplicateDecisions,
    ];

    /// The phone's label for it.
    pub fn label(self) -> &'static str {
        match self {
            Part::Settings => s::tab_settings(),
            Part::Playlists => s::tab_playlists(),
            Part::Favorites => s::auto_favorites(),
            Part::ListeningHistory => s::listening_history(),
            Part::RecentSearches => s::remember_searches(),
            Part::HiddenTracks => s::hidden_tracks(),
            Part::SmartExclusions => s::exclusions(),
            Part::DuplicateDecisions => s::backup_duplicate_decisions(),
        }
    }

    fn flag(self, sections: &mut Sections) -> &mut bool {
        match self {
            Part::Settings => &mut sections.settings,
            Part::Playlists => &mut sections.playlists,
            Part::Favorites => &mut sections.favorites,
            Part::ListeningHistory => &mut sections.listening_history,
            Part::RecentSearches => &mut sections.recent_searches,
            Part::HiddenTracks => &mut sections.hidden_tracks,
            Part::SmartExclusions => &mut sections.smart_exclusions,
            Part::DuplicateDecisions => &mut sections.duplicate_decisions,
        }
    }

    pub fn chosen(self, sections: &Sections) -> bool {
        let mut copy = *sections;
        *self.flag(&mut copy)
    }
}

/// Whether any section is chosen (`LocalBackupSections.hasAnySelection`).
pub fn any_chosen(sections: &Sections) -> bool {
    Part::ALL.iter().any(|p| p.chosen(sections))
}

/// The restore's question over a file that read as a backup.
#[derive(Debug, Clone)]
pub struct Ask {
    pub path: PathBuf,
    pub sections: Sections,
    /// The replace warning is up.
    pub replace: bool,
}

/// What a restore came to.
#[derive(Debug)]
pub struct Restored {
    pub outcome: RestoreOutcome,
    /// What the backup brings for the settings, with the settings section.
    pub settings: Option<RestoredSettings>,
    /// The sections a replace left as they were (`RestoreReport::sections_kept`).
    pub kept: Vec<Section>,
    /// The sections a replace merged instead (`RestoreReport::sections_merged`).
    pub merged: Vec<Section>,
}

/// An export or a restore runs.
#[derive(Debug, Default)]
pub struct BackupState {
    pub busy: bool,
    /// A backup read while a dialog with work in it was open: asked about once that closes.
    held: Option<PathBuf>,
    /// Chosen while the library is being read: begins once its songs are known.
    waiting: Option<Waiting>,
}

/// An export or a restore that waits for the library.
#[derive(Debug)]
enum Waiting {
    Export(PathBuf),
    Restore(Box<Ask>, RestoreMode),
}

impl BackupState {
    /// Whether what was chosen waits for the library.
    pub fn waits(&self) -> bool {
        self.waiting.is_some()
    }
}

/// What an export or a restore works on: the data folder, the library and the settings now.
pub struct Job {
    pub data: PathBuf,
    pub library: ScannedLibrary,
    pub desktop: DesktopSettings,
}

/// The songs of the last scan, and what it can say of the ones it did not find.
pub struct ScannedLibrary {
    tracks: Vec<TrackDescriptor>,
    reach: Arc<lj_core::ScanReach>,
    /// Files with a save that was interrupted: never taken as gone.
    unfinished: HashSet<String>,
}

impl BackupLibrary for ScannedLibrary {
    fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        Ok(self.tracks.clone())
    }

    /// Gone for the scan, and not back since. All else (a drive unplugged, a folder taken off the
    /// list, a file that cannot be looked at) may still be somewhere, and a replace keeps it.
    fn missing_track_ids(&mut self, ids: &[TrackId]) -> io::Result<HashSet<TrackId>> {
        let absent = |id: &str| {
            lj_core::pathcodec::decode(id).is_some_and(|path| {
                std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            })
        };
        Ok(ids
            .iter()
            .filter(|id| self.reach.vouches_gone(&id.0) && !self.unfinished.contains(&id.0))
            .filter(|id| absent(&id.0))
            .cloned()
            .collect())
    }
}

/// A scanned file as the backup matches it: its id and the tags a reference carries.
fn descriptor(t: &lj_core::Track) -> lj_library::TrackDescriptor {
    let artist = t.credit_line();
    lj_library::TrackDescriptor {
        id: lj_library::TrackId(t.id.0.clone()),
        title: Some(t.title.clone()),
        artist: (!artist.is_empty()).then_some(artist),
        album: t.album.clone(),
        genre: t.genre.clone(),
        duration_ms: Some(t.duration_ms as i64),
        year: t.year,
        artists: t.artists.clone(),
        album_artist: t.album_artist.clone(),
        added_at_ms: Some(t.added_ms),
        modified_at_ms: Some(t.mtime_ms),
        ..Default::default()
    }
}

/// Writes the backup to `path` (on a worker thread): how many kept lines it left out, and the
/// name the phone's settings file was kept aside under when it could not be read
/// (`ExportReport::settings_kept_aside`); or what to say when there is none.
pub fn export_job(
    mut job: Job,
    now_ms: i64,
    path: &Path,
) -> Result<(usize, Option<String>), String> {
    super::playlist_edits::wait_until_written();
    export_to_path(&job.data, &mut job.library, &job.desktop, now_ms, path)
        .map(|r| {
            let aside = r.settings_kept_aside.as_deref().map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string())
            });
            (r.kept_lines_left_out, aside)
        })
        .map_err(|e| {
            eprintln!("[backup] not written: {e}");
            message_text(restore_outcome(&Err::<RestoreReport, _>(e)).message, 0)
        })
}

/// Reads the picked file: a backup, or the message the phone gives for it.
pub fn read_job(path: &Path) -> Result<(), RestoreMessage> {
    match read_backup(path) {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!("[backup] {} not read: {e}", path.display());
            Err(restore_outcome(&Err::<RestoreReport, _>(e)).message)
        }
    }
}

/// Restores the backup at `path` (on a worker thread).
pub fn restore_job(mut job: Job, path: &Path, mode: RestoreMode, sections: Sections) -> Restored {
    super::playlist_edits::wait_until_written();
    let result = restore_from_path(
        path,
        &job.data,
        &mut job.library,
        &job.desktop,
        mode,
        &sections,
    );
    if let Err(e) = &result {
        eprintln!("[backup] not restored: {e}");
    }
    let kept = result
        .as_ref()
        .map(|r| r.sections_kept.clone())
        .unwrap_or_default();
    let merged = result
        .as_ref()
        .map(|r| r.sections_merged.clone())
        .unwrap_or_default();
    Restored {
        outcome: restore_outcome(&result),
        settings: result.ok().and_then(|r| r.settings),
        kept,
        merged,
    }
}

/// The snackbar after a restore (`BackupSettings.restore`): the outcome, the duplicate finder's
/// decisions that could not be kept, the sections a replace left as they were (`kept`) and the
/// ones it merged instead (`merged`), each on a line of its own.
pub fn outcome_text(o: &RestoreOutcome, kept: &[Section], merged: &[Section]) -> String {
    let mut message = message_text(o.message, o.unmatched_track_references);
    if o.duplicate_decisions_not_kept > 0 {
        message = format!(
            "{message}\n{}",
            s::backup_decisions_not_kept(o.duplicate_decisions_not_kept)
        );
    }
    if !kept.is_empty() {
        let names: Vec<&str> = kept.iter().map(|k| section_label(*k)).collect();
        message = format!(
            "{message}\n{}",
            crate::i18n::fmt(
                crate::i18n::tmpl::backup_sections_kept(),
                &[&names.join(", ")]
            )
        );
    }
    if !merged.is_empty() {
        let names: Vec<&str> = merged.iter().map(|k| section_label(*k)).collect();
        message = format!(
            "{message}\n{}",
            crate::i18n::fmt(
                crate::i18n::tmpl::backup_sections_merged(),
                &[&names.join(", ")]
            )
        );
    }
    message
}

/// A section's name, as the restore's question shows it.
fn section_label(section: Section) -> &'static str {
    match section {
        Section::Settings => Part::Settings,
        Section::Playlists => Part::Playlists,
        Section::Favorites => Part::Favorites,
        Section::ListeningHistory => Part::ListeningHistory,
        Section::RecentSearches => Part::RecentSearches,
        Section::HiddenTracks => Part::HiddenTracks,
        Section::SmartExclusions => Part::SmartExclusions,
        Section::DuplicateDecisions => Part::DuplicateDecisions,
    }
    .label()
}

fn message_text(m: RestoreMessage, unmatched: usize) -> String {
    match m {
        RestoreMessage::Restored => s::backup_restored().to_string(),
        RestoreMessage::RestoredUnmatched => s::backup_restored_unmatched(unmatched),
        RestoreMessage::Partial => s::backup_partial().to_string(),
        RestoreMessage::Failed => s::backup_failed().to_string(),
        RestoreMessage::TooManyListens { held, max } => format!(
            "{}\n{}",
            s::backup_failed(),
            crate::i18n::fmt(crate::i18n::tmpl::backup_too_many_listens(), &[&held, &max])
        ),
        RestoreMessage::Invalid => s::backup_invalid().to_string(),
    }
}

fn theme_mode(t: ThemePref) -> ThemeMode {
    match t {
        ThemePref::System => ThemeMode::System,
        ThemePref::Light => ThemeMode::Light,
        ThemePref::Dark => ThemeMode::Dark,
    }
}

fn theme_pref(t: ThemeMode) -> ThemePref {
    match t {
        ThemeMode::System => ThemePref::System,
        ThemeMode::Light => ThemePref::Light,
        ThemeMode::Dark => ThemePref::Dark,
    }
}

fn song_sort_name(by: SongSort) -> &'static str {
    match by {
        SongSort::Title => "title",
        SongSort::Artist => "artist",
        SongSort::Recent => "recent",
        SongSort::Modified => "modified",
    }
}

fn album_sort_name(by: AlbumSort) -> &'static str {
    match by {
        AlbumSort::Title => "title",
        AlbumSort::Artist => "artist",
        AlbumSort::Year => "year",
        AlbumSort::Recent => "recent",
    }
}

fn bk(b: Bk) -> Message {
    Message::Backup(b)
}

impl App {
    /// The settings the backup carries, as the window and the player hold them now.
    pub fn backup_settings(&self) -> DesktopSettings {
        DesktopSettings {
            theme: theme_mode(self.settings.theme),
            shape: ShapeStyle::from_persisted(&self.settings.shape).unwrap_or(ShapeStyle::Round),
            song_sort: SortChoice::new(self.track_sort.0, self.track_sort.1),
            album_sort: SortChoice::new(self.album_sort.0, self.album_sort.1),
            artist_album_sort: lj_backup::settings::strict_artist_album_sort(
                &self.settings.artist_album_sort,
            ),
            group_sort_orders: self.settings.group_orders_chosen.then(|| GroupSortOrders {
                artists: direction(self.settings.artists_desc),
                genres: direction(self.settings.genres_desc),
                folders: self.folder_names_direction(),
            }),
            save_listening_history: self.settings.save_history,
            remember_searches: self.settings.remember_searches,
            album_folders: self.settings.album_folders.iter().cloned().collect(),
            smart_enabled: self.settings.smart_enabled,
            smart_queue_length: self.settings.smart_queue_length,
            artist_variety: self.settings.artist_variety,
            learn_from_habits: self.settings.learn_from_habits,
            crossfade_seconds: self.ps.crossfade_seconds,
            normalize_volume: self.ps.normalize_volume,
            adaptive_crossfade: self.ps.adaptive_crossfade,
            include_novelty_mixes: self.settings.include_novelty_mixes,
            custom_equalizer_presets: lj_backup::eq_presets::decode(
                &self.settings.equalizer_presets,
            ),
            playlist_orders: self.settings.playlist_orders.clone(),
            output_levels: lj_player::levels::for_backup(self.ps.output_levels.as_deref()),
            track_color_mode: self.track_color_mode(),
            custom_accent: self.settings.custom_accent,
            pure_black: self.settings.pure_black,
            cloud: self.cloud_strength(),
            player_background: self.player_background(),
            page_layout: super::page_order::layout(&self.settings),
            start_page: super::page_order::start_page(&self.settings),
        }
    }

    /// What an export or a restore needs, read on the window's thread.
    pub fn backup_job(&mut self) -> Job {
        // An earlier version's one order for all playlists, else given out over what a restore
        // brings.
        self.settle_playlist_orders();
        // Before a scan of this session has ended, and without a song found, none is known gone.
        let reach = if self.x.scanned_once && !self.x.scanned.is_empty() {
            Arc::clone(&self.x.scan_reach)
        } else {
            Arc::new(lj_core::ScanReach::nowhere())
        };
        let unfinished = self.interrupted.records.iter().map(|r| r.target.clone());
        Job {
            data: self.deps.dirs.data.clone(),
            library: ScannedLibrary {
                tracks: self.x.scanned.iter().map(descriptor).collect(),
                reach,
                unfinished: unfinished.collect(),
            },
            desktop: self.backup_settings(),
        }
    }

    /// Makes `d` the settings: the window's own, then the player's.
    pub(crate) fn apply_backup_settings(&mut self, d: &DesktopSettings) {
        let st = &mut self.settings;
        st.theme = theme_pref(d.theme);
        st.shape = Shape::from_name(d.shape.persisted())
            .unwrap_or_default()
            .name()
            .to_string();
        self.track_sort = (d.song_sort.sort, d.song_sort.direction);
        st.track_sort = song_sort_name(d.song_sort.sort).to_string();
        st.track_desc = d.song_sort.direction == SongSortDirection::Descending;
        self.album_sort = (d.album_sort.sort, d.album_sort.direction);
        st.album_sort = album_sort_name(d.album_sort.sort).to_string();
        st.album_desc = d.album_sort.direction == SongSortDirection::Descending;
        if let Some(chosen) = d.artist_album_sort {
            st.artist_album_sort = lj_backup::settings::encode_album_sort(chosen);
        }
        if let Some(chosen) = d.group_sort_orders {
            let desc = |d| d == SongSortDirection::Descending;
            st.group_orders_chosen = true;
            st.artists_desc = desc(chosen.artists);
            st.genres_desc = desc(chosen.genres);
            // Folders run Z to A only when ordered by name (LocalBackup.kt): a date order gives
            // way to that, and stays with A to Z.
            if desc(chosen.folders) || st.folder_sort == "name" {
                st.folder_sort = "name".to_string();
                st.folder_desc = desc(chosen.folders);
            }
        }
        let history_was = st.save_history;
        st.save_history = d.save_listening_history;
        st.remember_searches = d.remember_searches;
        st.album_folders = d.album_folders.iter().cloned().collect();
        st.smart_enabled = d.smart_enabled;
        st.smart_queue_length = d.smart_queue_length;
        st.artist_variety = d.artist_variety;
        st.learn_from_habits = d.learn_from_habits;
        st.include_novelty_mixes = d.include_novelty_mixes;
        st.equalizer_presets = lj_backup::eq_presets::encode(&d.custom_equalizer_presets);
        st.playlist_orders = d.playlist_orders.clone();
        st.track_colors = d.track_color_mode.persisted().to_string();
        st.custom_accent = d.custom_accent;
        st.pure_black = d.pure_black;
        st.cloud = d.cloud.persisted().to_string();
        st.player_background = d.player_background.persisted().to_string();
        st.page_layout = if d.page_layout.normalized() == lj_backup::settings::PageLayout::default()
        {
            String::new()
        } else {
            d.page_layout.encode()
        };
        st.start_page = d.start_page.persisted().to_string();
        st.save(&self.deps.dirs.data);
        self.send(Command::SetRememberSearches(d.remember_searches));
        if history_was != d.save_listening_history {
            self.send(Command::SetHistoryEnabled(d.save_listening_history));
        }
        if let Some(levels) = &d.output_levels {
            self.send(Command::RestoreOutputLevels(levels.clone()));
        }
        self.ps.crossfade_seconds = d.crossfade_seconds;
        self.send(Command::SetCrossfadeSeconds(d.crossfade_seconds));
        self.ps.normalize_volume = d.normalize_volume;
        self.send(Command::SetNormalizeVolume(d.normalize_volume));
        self.ps.adaptive_crossfade = d.adaptive_crossfade;
        self.send(Command::SetAdaptiveCrossfade(d.adaptive_crossfade));
        #[cfg(target_os = "macos")]
        self.relabel_menu();
        // The palette, and the accent under the restored Player colors.
        self.apply_look();
        self.accent_for = None;
        self.on_player_change();
    }

    /// Takes the settings a restore left ([`lj_backup::pending_settings`]), then, once the
    /// window's settings file and the player's hold them on disk, removes the note of them: a
    /// stop before that leaves the note, and the next start takes them again. The same after a
    /// restore and at a start after one a stop cut off, so both end in the same settings. They
    /// go over the settings of now: one changed while the restore ran stays, unless the backup
    /// says otherwise.
    fn take_restored_settings(&mut self, restored: RestoredSettings) -> Task<Message> {
        let d = restored.over(&self.backup_settings());
        self.apply_backup_settings(&d);
        let data = self.deps.dirs.data.clone();
        let player = Arc::clone(&self.deps.player);
        run_blocking(
            move || {
                let window = crate::settings::Settings::wait_saved(&data);
                if !(window && player_holds(&player, &d) && player_saved(&player, &data)) {
                    eprintln!(
                        "[backup] the restored settings are not all saved: they are taken again \
                         at the next start"
                    );
                    return;
                }
                if let Err(e) = lj_backup::settings_taken(&data, &restored) {
                    eprintln!("[backup] the note of the restored settings stays: {e}");
                }
            },
            |()| Message::Nothing,
        )
    }

    /// At the start: the settings a restore left and the window did not take yet (the program
    /// was stopped during the restore, which `recover` finished, or right after it).
    pub(super) fn take_settings_left_by_a_restore(&mut self) -> Task<Message> {
        match lj_backup::pending_settings(&self.deps.dirs.data) {
            Ok(Some(restored)) => {
                eprintln!("[backup] the settings of a restore cut off are taken now");
                let task = self.take_restored_settings(restored);
                self.page = super::page_order::opening_page(&self.settings);
                task
            }
            Ok(None) => Task::none(),
            Err(e) => {
                eprintln!("[backup] {e}");
                Task::none()
            }
        }
    }

    /// A restore or an export runs, or a history import, or a duplicate merge or its undo: one
    /// at a time, as each rewrites the history (and a merge the lists) the other reads. A restore
    /// started while a merge runs would only find the files changed under it and stop.
    pub fn transfer_busy(&self) -> bool {
        self.backup.busy || self.listens.running() || self.dups.busy
    }

    /// What a merge of duplicates, or its undo, says when it waits for what
    /// [`App::transfer_busy`] sees.
    pub(super) fn busy_words(&self) -> &'static str {
        if self.dups.busy {
            s::lists_busy()
        } else {
            s::transfer_busy()
        }
    }

    /// What a snackbar whose Undo has to wait says: its own words `said`, then why, once.
    pub(super) fn said_busy(&self, said: &str) -> String {
        let busy = self.busy_words();
        if said.ends_with(busy) {
            said.to_string()
        } else {
            format!("{said}\n{busy}")
        }
    }

    /// Asks what to restore from the backup at `path`.
    fn ask_restore(&mut self, path: PathBuf) {
        self.menu = None;
        self.x.dialog = Some(Dialog::Backup(Box::new(Ask {
            path,
            sections: Sections::default(),
            replace: false,
        })));
    }

    /// The backup held back by a dialog that has closed since is asked about now.
    pub(super) fn held_backup(&mut self) {
        if self.x.dialog.is_none() {
            if let Some(path) = self.backup.held.take() {
                self.ask_restore(path);
            }
        }
    }

    /// Writes the backup to `target`: once the library is read, as the songs it does not know yet
    /// would go into the file without a name to find them by elsewhere.
    fn start_export(&mut self, target: PathBuf) -> Task<Message> {
        self.backup.busy = true;
        if self.scanning.is_some() {
            self.backup.waiting = Some(Waiting::Export(target));
            return Task::none();
        }
        let job = self.backup_job();
        let now = self.clock.now_ms();
        run_blocking(
            move || export_job(job, now, &target),
            |r| bk(Bk::Exported(r)),
        )
    }

    /// Restores what was asked for: once the library is read, as nothing of the backup would be
    /// found among songs that are not known yet.
    fn start_restore(&mut self, ask: Box<Ask>, mode: RestoreMode) -> Task<Message> {
        self.backup.busy = true;
        if self.scanning.is_some() {
            self.backup.waiting = Some(Waiting::Restore(ask, mode));
            return Task::none();
        }
        // The player writes no listen into the log while it is replaced.
        self.send(Command::HoldHistory(true));
        let job = self.backup_job();
        run_blocking(
            move || Arc::new(restore_job(job, &ask.path, mode, ask.sections)),
            |r| bk(Bk::Restored(r)),
        )
    }

    /// The library has been read: the export or the restore that waited for it begins.
    pub(super) fn backup_after_library(&mut self) -> Task<Message> {
        if self.scanning.is_some() {
            return Task::none();
        }
        match self.backup.waiting.take() {
            Some(Waiting::Export(target)) => self.start_export(target),
            Some(Waiting::Restore(ask, mode)) => self.start_restore(ask, mode),
            None => Task::none(),
        }
    }

    pub(super) fn update_backup(&mut self, b: Bk) -> Task<Message> {
        match b {
            Bk::CancelWait => {
                if self.backup.waiting.take().is_some() {
                    self.backup.busy = false;
                }
                Task::none()
            }
            Bk::Export => {
                if self.transfer_busy() {
                    return Task::none();
                }
                let offered = suggested_file_name(self.clock.now_ms());
                super::chooser::ask(
                    async move {
                        lj_platform::save_file(
                            s::backup_export(),
                            &offered,
                            s::set_backup(),
                            &EXTENSIONS,
                        )
                        .await
                    },
                    |target| bk(Bk::ExportTo(target)),
                )
            }
            Bk::ExportTo(None) => Task::none(),
            Bk::ExportTo(Some(target)) => {
                if self.transfer_busy() {
                    // Begun while the chooser was open: no backup is written, and it is said.
                    return self.tell(self.busy_words().to_string());
                }
                self.start_export(target)
            }
            Bk::Exported(r) => {
                self.backup.busy = false;
                match r {
                    Ok((left_out, aside)) => {
                        let mut text = if left_out == 0 {
                            s::backup_exported().to_string()
                        } else {
                            eprintln!("[backup] {left_out} kept lines did not fit and stay here");
                            s::backup_exported_left_out(left_out)
                        };
                        if let Some(name) = aside {
                            eprintln!(
                                "[backup] the phone's settings were unreadable: kept as {name}"
                            );
                            text = format!(
                                "{text}\n{}",
                                crate::i18n::fmt(
                                    crate::i18n::tmpl::backup_settings_aside(),
                                    &[&name]
                                )
                            );
                        }
                        self.tell_result(text)
                    }
                    Err(text) => self.tell_result(text),
                }
            }
            Bk::Import => {
                if self.transfer_busy() {
                    return Task::none();
                }
                super::chooser::ask(
                    lj_platform::pick_files(s::backup_import(), s::set_backup(), &EXTENSIONS),
                    |p| bk(Bk::Picked(p)),
                )
            }
            Bk::Picked(None) => Task::none(),
            Bk::Picked(Some(paths)) => {
                let Some(path) = paths.into_iter().next() else {
                    return Task::none();
                };
                if self.transfer_busy() {
                    return self.tell(self.busy_words().to_string());
                }
                self.backup.busy = true;
                run_blocking(
                    move || {
                        let r = read_job(&path);
                        (path, r)
                    },
                    |(path, r)| bk(Bk::Read(path, r)),
                )
            }
            Bk::Read(path, r) => {
                self.backup.busy = false;
                match r {
                    Ok(()) => {
                        if self.x.dialog.as_ref().is_some_and(|d| d.holds_work()) {
                            self.backup.held = Some(path);
                        } else {
                            self.ask_restore(path);
                        }
                        Task::none()
                    }
                    Err(m) => self.tell_result(message_text(m, 0)),
                }
            }
            Bk::Toggle(part) => {
                if let Some(Dialog::Backup(ask)) = &mut self.x.dialog {
                    let flag = part.flag(&mut ask.sections);
                    *flag = !*flag;
                }
                Task::none()
            }
            Bk::AskReplace => {
                if let Some(Dialog::Backup(ask)) = &mut self.x.dialog {
                    ask.replace = any_chosen(&ask.sections);
                }
                Task::none()
            }
            Bk::Back => {
                if let Some(Dialog::Backup(ask)) = &mut self.x.dialog {
                    ask.replace = false;
                }
                Task::none()
            }
            Bk::Merge | Bk::Replace => {
                let mode = if matches!(b, Bk::Merge) {
                    RestoreMode::Merge
                } else {
                    RestoreMode::Replace
                };
                if matches!(self.x.dialog, Some(Dialog::Backup(_))) && self.transfer_busy() {
                    // The question stays for when that is done.
                    return self.tell(self.busy_words().to_string());
                }
                let ask = match self.x.dialog.take() {
                    Some(Dialog::Backup(ask)) if any_chosen(&ask.sections) => ask,
                    other => {
                        self.x.dialog = other;
                        return Task::none();
                    }
                };
                self.start_restore(ask, mode)
            }
            Bk::Restored(r) => {
                self.backup.busy = false;
                // The player reads the log again and writes what finished meanwhile.
                self.send(Command::HoldHistory(false));
                let text = outcome_text(&r.outcome, &r.kept, &r.merged);
                if !r.outcome.reload_app {
                    return self.tell_result(text);
                }
                // Read anew from the files (the stores keep what they read): the revisions move on,
                // so SMART and For You take the restored lists.
                let mut stores =
                    super::data::Stores::reopened(&self.deps.dirs.data, &self.x.stores);
                stores.lists_revision += self.x.stores.lists_revision + 1;
                stores.exclusions_revision += self.x.stores.exclusions_revision + 1;
                self.x.stores = stores;
                let settings = match r.settings.clone() {
                    Some(restored) => self.take_restored_settings(restored),
                    None => Task::none(),
                };
                self.rebuild();
                Task::batch([
                    settings,
                    self.rebuild_library(),
                    self.reread_history(),
                    self.show_snack(text),
                ])
            }
        }
    }
}

/// Whether the player holds `d`'s crossfade, normalization, Smart crossfade and output levels, waited for as it
/// takes the commands. A player that never shows them in half a minute is taken as not holding
/// them (the note then stays for the next start).
fn player_holds(player: &lj_player::Player, d: &DesktopSettings) -> bool {
    let want = (
        lj_playback::crossfade::sanitize_crossfade_seconds(d.crossfade_seconds),
        d.normalize_volume,
        d.adaptive_crossfade,
    );
    let levels = d.output_levels.clone();
    let holds = move |s: &lj_player::PlayerState| {
        (
            s.crossfade_seconds,
            s.normalize_volume,
            s.adaptive_crossfade,
        ) == want
            && levels
                .as_deref()
                .is_none_or(|l| lj_player::levels::holds(s.output_levels.as_deref(), l))
    };
    let now = holds.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut tx = Some(tx);
    player.subscribe(Box::new(move |s| {
        // Told until the wait is over, then silent.
        if tx.as_ref().is_some_and(|t| t.send(holds(s)).is_err()) {
            tx = None;
        }
    }));
    if now(&player.state()) {
        return true;
    }
    loop {
        match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(_) => return false,
        }
    }
}

/// Whether the player's file has the settings the player holds, waited for: it writes a setting
/// only once it has rested, after it told of it. As they are now, not as restored: the listener
/// may have changed one since.
fn player_saved(player: &lj_player::Player, data: &Path) -> bool {
    let path = data.join(lj_player::persist::FILE_NAME);
    for _ in 0..300 {
        let held = player.state();
        let saved = lj_player::persist::load(&path);
        if saved.is_some_and(|s| {
            s.crossfade_seconds == held.crossfade_seconds
                && s.normalize_volume == held.normalize_volume
                && s.adaptive_crossfade == held.adaptive_crossfade
                && s.output_levels.as_deref() == held.output_levels.as_deref()
        }) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
