// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A device for the tests: a fresh data folder under the system's temporary folder, the desktop's
//! own file stores over it, a library of synthetic tracks, and the desktop settings a restore
//! hands back (`LocalBackupTest.fixture`).

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lj_backup::codec::{self, BackupListen, BackupPlaylist, Snapshot, TrackReference};
use lj_backup::settings::{
    BackupSettings, CloudStrength, PageLayout, PlayerBackground, ShapeStyle, StartPage, ThemeMode,
    TrackColorMode, CUSTOM_ACCENT_PALETTE, DEFAULT_ALBUM_SORT, DEFAULT_SMART_QUEUE_LENGTH,
    DEFAULT_SONG_SORT,
};
use lj_backup::{
    BackupError, DesktopSettings, KnownTracks, RestoreMode, RestoreReport, Sections,
    BACKUP_SETTINGS_FILE, DUPLICATE_DISMISSALS_FILE,
};
use lj_history::favorites::Favorites;
use lj_history::files::{names, FileHistoryStore, LinesFile};
use lj_history::recent_searches::{RecentSearchFile, RecentSearches};
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::{ListenEvent, ListeningHistory};
use lj_library::hidden_tracks::HiddenTracks;
use lj_library::{DefaultPlaylists, FilePlaylistStore, Playlist, TrackDescriptor, TrackId};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A temporary folder removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "lj-backup-test-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The desktop settings of a phone never changed (`FakeSettings`' defaults).
pub fn default_desktop() -> DesktopSettings {
    DesktopSettings {
        theme: ThemeMode::System,
        shape: ShapeStyle::Round,
        song_sort: DEFAULT_SONG_SORT,
        album_sort: DEFAULT_ALBUM_SORT,
        artist_album_sort: None,
        group_sort_orders: None,
        save_listening_history: true,
        remember_searches: true,
        album_folders: BTreeSet::new(),
        smart_enabled: true,
        smart_queue_length: DEFAULT_SMART_QUEUE_LENGTH,
        artist_variety: 2,
        learn_from_habits: true,
        crossfade_seconds: 0,
        normalize_volume: false,
        adaptive_crossfade: false,
        include_novelty_mixes: false,
        output_levels: None,
        custom_equalizer_presets: Vec::new(),
        playlist_orders: Default::default(),
        track_color_mode: TrackColorMode::Dynamic,
        custom_accent: CUSTOM_ACCENT_PALETTE[0],
        pure_black: false,
        cloud: CloudStrength::Normal,
        player_background: PlayerBackground::Cloud,
        page_layout: PageLayout::default(),
        start_page: StartPage::Tracks,
    }
}

pub struct Device {
    pub dir: TempDir,
    pub library: KnownTracks,
    pub desktop: DesktopSettings,
    pub now_ms: i64,
}

pub fn device(tracks: Vec<TrackDescriptor>) -> Device {
    Device {
        dir: TempDir::new("device"),
        library: KnownTracks {
            tracks,
            missing: HashSet::new(),
        },
        desktop: default_desktop(),
        now_ms: 1_000,
    }
}

pub fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

/// [`ids`] as a backup names them.
pub fn refs(values: &[&str]) -> Vec<std::sync::Arc<str>> {
    values.iter().map(|v| (*v).into()).collect()
}

pub fn hid(value: &str) -> lj_history::TrackId {
    lj_history::TrackId::new(value)
}

pub fn titled(id: &str, title: &str) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(title.to_string()),
        ..TrackDescriptor::new(id)
    }
}

/// `track(id, title, artist, album, durationMs)`.
pub fn track(
    id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_ms: i64,
) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(title.to_string()),
        artist: Some(artist.to_string()),
        album: Some(album.to_string()),
        duration_ms: Some(duration_ms),
        ..TrackDescriptor::new(id)
    }
}

/// `event(id, startedAtMs)`.
pub fn event(id: &str, started_at_ms: i64) -> ListenEvent {
    ListenEvent::new(hid(id), started_at_ms, 60_000, Some(120_000), false, false)
        .with_shuffle_mode("SMART")
}

pub fn reference(track: &TrackDescriptor) -> TrackReference {
    TrackReference {
        original_id: track.id.0.as_str().into(),
        title: track.title.as_deref().map(Into::into),
        artist: track.artist.as_deref().map(Into::into),
        album: track.album.as_deref().map(Into::into),
        duration_ms: track.duration_ms,
    }
}

pub fn backup_event(event: &ListenEvent) -> BackupListen {
    BackupListen {
        track_reference_id: event.track_id.0.clone(),
        started_at_ms: event.started_at_ms,
        played_ms: event.played_ms,
        track_duration_ms: event.track_duration_ms,
        completed: event.completed,
        skipped: event.skipped,
        shuffle_mode: event.shuffle_mode.clone(),
        listened_ms: event.listened_ms,
        origin: None,
    }
}

/// `emptySnapshot()`.
pub fn empty_snapshot() -> Snapshot {
    Snapshot::empty(1, BackupSettings::phone_defaults())
}

/// `noSections()`.
pub fn no_sections() -> Sections {
    Sections {
        settings: false,
        playlists: false,
        listening_history: false,
        recent_searches: false,
        hidden_tracks: false,
        smart_exclusions: false,
        favorites: false,
        duplicate_decisions: false,
    }
}

pub fn playlist(id: &str, name: &str, tracks: &[&str], added: &[&str]) -> Playlist {
    Playlist {
        added_track_ids: ids(added),
        ..Playlist::new(id, name, ids(tracks))
    }
}

impl Device {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn playlists(&self) -> DefaultPlaylists<FilePlaylistStore> {
        DefaultPlaylists::new(FilePlaylistStore::in_dir(self.path()))
    }

    pub fn favorites(&self) -> Favorites<LinesFile> {
        Favorites::new(LinesFile::new(self.path().join(names::FAVORITES)))
    }

    pub fn history(&self) -> ListeningHistory<FileHistoryStore> {
        ListeningHistory::new(FileHistoryStore::in_directory(self.path()))
    }

    pub fn searches(&self) -> RecentSearches<RecentSearchFile> {
        RecentSearches::new(RecentSearchFile::new(
            self.path().join(names::RECENT_SEARCHES),
        ))
    }

    pub fn hidden(&self) -> HiddenTracks {
        HiddenTracks::in_dir(self.path())
    }

    pub fn exclusions(&self) -> SmartExclusions<LinesFile> {
        SmartExclusions::new(LinesFile::new(self.path().join(names::SMART_EXCLUSIONS)))
    }

    pub fn hide(&self, id: &str) {
        self.hidden().hide(&[id.to_string()]).unwrap();
    }

    pub fn hidden_ids(&self) -> BTreeSet<String> {
        self.hidden().load().unwrap()
    }

    pub fn record(&self, event: ListenEvent) {
        self.history().record(event).unwrap();
    }

    pub fn events(&self) -> Vec<ListenEvent> {
        self.history()
            .all_events()
            .unwrap()
            .iter()
            .map(|e| (**e).clone())
            .collect()
    }

    pub fn replace_playlists(&self, playlists: &[Playlist]) {
        self.playlists().replace_all(playlists).unwrap();
    }

    pub fn all_playlists(&self) -> Vec<Playlist> {
        self.playlists().all().unwrap()
    }

    pub fn hearts(&self) -> Vec<String> {
        self.favorites()
            .all()
            .unwrap()
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    pub fn set_hearts(&self, hearts: &[&str]) {
        let ids: Vec<lj_history::TrackId> = hearts.iter().map(|h| hid(h)).collect();
        self.favorites().replace(&ids).unwrap();
    }

    pub fn dismissals_payload(&self) -> Option<String> {
        fs::read_to_string(self.path().join(DUPLICATE_DISMISSALS_FILE)).ok()
    }

    pub fn set_dismissals_payload(&self, payload: &str) {
        fs::write(self.path().join(DUPLICATE_DISMISSALS_FILE), payload).unwrap();
    }

    pub fn verdicts(&self) -> Vec<Vec<String>> {
        lj_backup::dismissals::verdicts(self.dismissals_payload().as_deref())
    }

    /// The finder's "Not duplicates" (`DuplicateDismissals.rememberIn`).
    pub fn remember_verdict(&self, group: &[&str]) {
        let payload =
            lj_backup::dismissals::remember(self.dismissals_payload().as_deref(), &ids(group));
        self.set_dismissals_payload(&payload);
    }

    /// The phone settings kept beside the data (`backup_settings.txt`), or a never-changed phone's.
    pub fn phone_settings(&self) -> BackupSettings {
        fs::read_to_string(self.path().join(BACKUP_SETTINGS_FILE))
            .ok()
            .and_then(|t| codec::decode(&t).ok())
            .map_or_else(BackupSettings::phone_defaults, |s| s.settings)
    }

    /// Settings as the backup would carry them now: the kept phone settings under the desktop's.
    pub fn settings(&self) -> BackupSettings {
        lj_backup::engine::with_desktop(self.phone_settings(), &self.desktop)
    }

    /// Sets phone settings the desktop has no switch for, as a restore of them would.
    pub fn set_phone_settings(&self, settings: &BackupSettings) {
        fs::write(
            self.path().join(BACKUP_SETTINGS_FILE),
            codec::encode(&Snapshot::empty(0, settings.clone())).unwrap(),
        )
        .unwrap();
    }

    pub fn export(&mut self) -> String {
        self.now_ms += 1;
        lj_backup::export_text(
            self.dir.path(),
            &mut self.library,
            &self.desktop,
            self.now_ms,
        )
        .unwrap()
        .text
    }

    pub fn import_sections(
        &mut self,
        text: &str,
        mode: RestoreMode,
        sections: Sections,
    ) -> Result<RestoreReport, BackupError> {
        let snapshot = codec::decode(text)?;
        self.restore(&snapshot, mode, sections)
    }

    pub fn import(&mut self, text: &str, mode: RestoreMode) -> RestoreReport {
        self.import_sections(text, mode, Sections::default())
            .unwrap()
    }

    pub fn restore(
        &mut self,
        snapshot: &Snapshot,
        mode: RestoreMode,
        sections: Sections,
    ) -> Result<RestoreReport, BackupError> {
        let report = lj_backup::restore_snapshot(
            snapshot,
            self.dir.path(),
            &mut self.library,
            &self.desktop,
            mode,
            &sections,
        )?;
        if let Some(restored) = &report.settings {
            // The player folds the levels into its own.
            let own = self.desktop.output_levels.take();
            self.desktop = restored.over(&self.desktop);
            self.desktop.output_levels = lj_backup::output_levels::lowest(
                own.as_deref(),
                self.desktop.output_levels.as_deref(),
            );
        }
        Ok(report)
    }

    /// Restores one playlist that names every reference of `snapshot`, for what matched: only
    /// references the restored sections use are counted. A merge, since a replace is refused when
    /// nothing matched.
    pub fn restore_a_playlist_of_all(&mut self, snapshot: &mut Snapshot) -> RestoreReport {
        let all: Vec<std::sync::Arc<str>> = (snapshot.tracks.iter())
            .map(|t| (*t.original_id).into())
            .collect();
        snapshot.playlists = vec![BackupPlaylist::new("all", "All", 1, all)];
        let sections = Sections {
            playlists: true,
            ..no_sections()
        };
        self.restore(snapshot, RestoreMode::Merge, sections)
            .unwrap()
    }

    /// Every file of the data folder and its bytes.
    pub fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in fs::read_dir(self.path()).unwrap() {
            let entry = entry.unwrap();
            out.insert(
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            );
        }
        out
    }
}

pub fn layout_default() -> PageLayout {
    PageLayout::default()
}

pub fn start(page: StartPage) -> StartPage {
    page
}

pub fn arc(s: &str) -> Arc<str> {
    Arc::from(s)
}

pub fn track_id(value: &str) -> TrackId {
    TrackId::new(value)
}
