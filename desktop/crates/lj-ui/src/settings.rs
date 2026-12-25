// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's own settings, kept in `ui-settings.json` in the data folder; the defaults are what
//! the memo asks for (dark theme, round shapes). A file that does not parse gives the defaults and
//! is kept aside as `ui-settings.json.bad` (then `.bad.2`, ...), so a save does not silently reset
//! every setting over it; one that cannot even be kept aside is not written over this session. A
//! file that cannot be read at all gives the defaults and stays where it is, not written over
//! while it cannot be read (`lj_core::atomic_file::read_stored`). Saves go through
//! `lj_core::atomic_file` (temporary file, forced, renamed, folder forced).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

use lj_core::atomic_file::Stored;
use lj_library::{PlaylistSortOrders, SongSortDirection};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    System,
    Light,
    #[default]
    Dark,
}

/// The orders as one text; whatever is there reads (at worst as the defaults).
mod playlist_orders {
    use super::{Deserialize, PlaylistSortOrders};

    pub fn serialize<S: serde::Serializer>(
        o: &PlaylistSortOrders,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.serialize_str(&o.encode())
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<PlaylistSortOrders, D::Error> {
        Ok(PlaylistSortOrders::decode(&String::deserialize(d)?))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemePref,
    /// "round", "soft" or "sharp".
    pub shape: String,
    /// "title", "artist", "recent", "modified".
    pub track_sort: String,
    pub track_desc: bool,
    /// "title", "artist", "year", "recent".
    pub album_sort: String,
    pub album_desc: bool,
    /// An artist page's albums in the phone's words ("year:descending"); empty: never chosen.
    pub artist_album_sort: String,
    /// Artists and Genres run Z to A.
    pub artists_desc: bool,
    pub genres_desc: bool,
    /// The two above, or the Folders page's name order, were chosen: until then a backup keeps
    /// the ones a phone's backup brought.
    pub group_orders_chosen: bool,
    /// The player shows the time left instead of the length.
    pub time_remaining: bool,
    /// The volume before Mute, or before it was brought to nothing.
    pub unmuted_volume: f32,
    /// The volume is at nothing by Mute.
    pub muted: bool,
    /// The phone's privacy switch `save_listening_history`: off, no listen is written.
    pub save_history: bool,
    /// The phone's `remember_searches`.
    pub remember_searches: bool,
    /// Folders page: the flat list instead of the tree.
    pub folders_as_list: bool,
    /// "name", "recent", "modified".
    pub folder_sort: String,
    pub folder_desc: bool,
    /// Folders marked "show as an album" (FolderTree keys), as the phone's `album_folders`.
    pub album_folders: Vec<String>,
    /// Each playlist's own order and that of Favorites, in the phone's stored form.
    #[serde(with = "playlist_orders")]
    pub playlist_orders: PlaylistSortOrders,
    /// The one order every playlist page had before [`Self::playlist_orders`]; "custom" once
    /// it was given to each of them ([`Settings::share_out_playlist_order`]).
    pub playlist_sort: String,
    pub playlist_desc: bool,
    /// The phone's "Use SMART" (`smartEnabled`): off, there is no SMART mode.
    pub smart_enabled: bool,
    /// Tracks SMART keeps queued ahead (10, 20 or 40; the phone's `smartQueueLength`).
    pub smart_queue_length: i32,
    /// "Artist variety", 0..=4 (the phone's `artistVariety`).
    pub artist_variety: i32,
    /// "Learn from my habits" (the phone's `learnFromHabits`).
    pub learn_from_habits: bool,
    /// The window's language: "system" (the system's list of preferred languages) or a tag
    /// ("de", "pt-BR", "zh-Hans").
    pub language: String,
    /// "Relative paths in exported playlists" (the phone's `relativePlaylistPaths`, off).
    pub relative_playlist_paths: bool,
    /// "Include novelty mixes" (the phone's `include_novelty_mixes`, off): For You shows the
    /// regions of meme, viral and sound-effect tracks as mixes of their own.
    pub include_novelty_mixes: bool,
    /// The equalizer curves saved under names of their own, in the phone's stored form
    /// (`custom_equalizer_presets`, CustomEqualizerPresets.encode).
    pub equalizer_presets: String,
    /// Player colors in the phone's words (`track_color_mode`: "dynamic", "smart", "theme",
    /// "custom"); Artwork ("dynamic") as on the phone (AppSettings.kt:158).
    pub track_colors: String,
    /// The custom colour, ARGB, one of the phone's ten (Appearance `customAccent`, the first by
    /// default, Appearance.kt:57).
    pub custom_accent: i64,
    /// Pure black (Appearance `pureBlack`, off).
    pub pure_black: bool,
    /// The cloud's strength: "off", "soft", "normal" (the phone's default) or "vivid".
    pub cloud: String,
    /// The big player's background: "cloud" (the phone's default) or "cover".
    pub player_background: String,
    /// The sidebar's order in the phone's stored form (`page_layout`, "LJPL1|order|hidden");
    /// empty: never changed, the phone's default (AppSettings.kt:33-36).
    pub page_layout: String,
    /// The page the window opens on (`start_page`), Tracks as on the phone (AppSettings.kt:156).
    pub start_page: String,
}

impl Settings {
    /// Gives the one order all playlist pages had to each of the playlists there are and to
    /// Favorites, so every page still looks as it was left; whether there was one to give.
    pub fn share_out_playlist_order<'a>(&mut self, ids: impl Iterator<Item = &'a str>) -> bool {
        use lj_library::{playlist_orders::sort_of, PlaylistSort};
        let old = std::mem::replace(&mut self.playlist_sort, "custom".to_string());
        let desc = std::mem::take(&mut self.playlist_desc);
        let Some(by) = sort_of(&old).filter(|by| *by != PlaylistSort::Custom) else {
            return old != "custom" || desc;
        };
        let direction = if desc {
            SongSortDirection::Descending
        } else {
            SongSortDirection::Ascending
        };
        self.playlist_orders.set_favorites((by, direction));
        for id in ids {
            self.playlist_orders.set_playlist(id, (by, direction));
        }
        true
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::Dark,
            shape: "round".to_string(),
            track_sort: "title".to_string(),
            track_desc: false,
            album_sort: "title".to_string(),
            album_desc: false,
            artist_album_sort: String::new(),
            artists_desc: false,
            genres_desc: false,
            group_orders_chosen: false,
            time_remaining: false,
            unmuted_volume: 1.0,
            muted: false,
            save_history: true,
            remember_searches: true,
            folders_as_list: false,
            folder_sort: "name".to_string(),
            folder_desc: false,
            language: "system".to_string(),
            album_folders: Vec::new(),
            playlist_orders: PlaylistSortOrders::default(),
            playlist_sort: "custom".to_string(),
            playlist_desc: false,
            smart_enabled: true,
            smart_queue_length: lj_player::smart::DEFAULT_SMART_LOOKAHEAD,
            artist_variety: 2,
            learn_from_habits: true,
            relative_playlist_paths: false,
            include_novelty_mixes: false,
            equalizer_presets: String::new(),
            track_colors: "dynamic".to_string(),
            custom_accent: lj_backup::settings::CUSTOM_ACCENT_PALETTE[0],
            pure_black: false,
            cloud: "normal".to_string(),
            player_background: "cloud".to_string(),
            page_layout: String::new(),
            start_page: "tracks".to_string(),
        }
    }
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("ui-settings.json")
}

impl Settings {
    pub fn load(data_dir: &Path) -> Settings {
        // A save still on its way (a window just closed, a setting just changed) is read, not
        // the file before it.
        let file = path(data_dir);
        settled(&file);
        // Bytes that do not parse are kept aside; a file that cannot be read at all stays, and
        // is not written over while it cannot be (`lj_core::atomic_file`).
        let mut s: Settings = match lj_core::atomic_file::read_stored(&file) {
            Stored::Read(b) => match serde_json::from_slice(&b) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[settings] cannot read {}: {e}", file.display());
                    if lj_core::atomic_file::keep_aside(&file, "settings").is_err() {
                        SAVES
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .entry(file.clone())
                            .or_default()
                            .keep_off = true;
                    }
                    Settings::default()
                }
            },
            Stored::Missing => Settings::default(),
            Stored::Unreadable(e) => {
                eprintln!(
                    "[settings] cannot read {}: {e}; the defaults are used and the file is kept",
                    file.display()
                );
                Settings::default()
            }
        };
        // For checks and screenshots: LATENTJAM_THEME=light|dark|system wins over the file.
        if let Ok(t) = std::env::var("LATENTJAM_THEME") {
            s.theme = match t.as_str() {
                "light" => ThemePref::Light,
                "system" => ThemePref::System,
                _ => ThemePref::Dark,
            };
        }
        s
    }

    /// Written in a thread: the window does not wait for the disk. Saves of one file are
    /// written one at a time, and one that comes to its turn after a newer one was tried is
    /// dropped: the file ends with the newest settings, never with an older save's that finished
    /// later. A save that fails is not taken as written: it is logged, and the next save, which
    /// holds every setting, writes them again.
    pub fn save(&self, data_dir: &Path) {
        let p = path(data_dir);
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let number = {
                let mut w = SAVES.state.lock().unwrap_or_else(PoisonError::into_inner);
                let n = w.entry(p.clone()).or_default();
                n.asked += 1;
                n.asked
            };
            std::thread::spawn(move || {
                let _one_at_a_time = SAVES.io.lock().unwrap_or_else(PoisonError::into_inner);
                let (newer_tried, keep_off) = SAVES
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&p)
                    .map_or((false, false), |n| (n.tried >= number, n.keep_off));
                let written = if newer_tried {
                    None
                } else if keep_off {
                    eprintln!(
                        "[settings] {} could not be read or kept aside; not written over",
                        p.display()
                    );
                    Some(false)
                } else {
                    let result = lj_core::atomic_file::write(&p, &bytes);
                    if let Err(e) = &result {
                        eprintln!("[settings] {} could not be saved: {e}", p.display());
                    }
                    Some(result.is_ok())
                };
                let mut w = SAVES.state.lock().unwrap_or_else(PoisonError::into_inner);
                let n = w.entry(p).or_default();
                n.tried = n.tried.max(number);
                match written {
                    Some(true) => {
                        n.written = n.written.max(number);
                        n.refused = None;
                    }
                    Some(false) if !keep_off => n.refused = Some(bytes),
                    _ => {}
                }
                SAVES.done.notify_all();
            });
        }
    }
}

/// The saves of each settings file this process asked for, tried and wrote.
#[derive(Default)]
struct Saves {
    asked: u64,
    /// The newest save that ran, written or not.
    tried: u64,
    /// The newest save that reached the disk.
    written: u64,
    /// The file could not be read nor kept aside: it is not written over.
    keep_off: bool,
    /// The newest settings, where the disk refused them: tried once more before the program ends.
    refused: Option<Vec<u8>>,
}

struct Writes {
    state: Mutex<HashMap<PathBuf, Saves>>,
    /// Held while a save writes: one file write at a time, so they finish in the order taken.
    io: Mutex<()>,
    done: Condvar,
}

static SAVES: std::sync::LazyLock<Writes> = std::sync::LazyLock::new(|| Writes {
    state: Mutex::new(HashMap::new()),
    io: Mutex::new(()),
    done: Condvar::new(),
});

/// Returns once every save of `file` asked for so far has run (or was dropped for a newer one).
/// Every save's thread marks itself tried whatever the disk said, so this always returns.
fn settled(file: &Path) {
    let mut w = SAVES.state.lock().unwrap_or_else(PoisonError::into_inner);
    while w.get(file).is_some_and(|n| n.tried < n.asked) {
        w = SAVES.done.wait(w).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Whether the newest save of `file` asked for so far reached the disk (after [`settled`]).
#[cfg(test)]
fn newest_written(file: &Path) -> bool {
    settled(file);
    SAVES
        .state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(file)
        .is_some_and(|n| n.written == n.asked)
}

impl Settings {
    /// Returns once every save of the settings in `data_dir` asked for so far has run: whether
    /// the newest reached the disk (with none asked for, what is there is what there is). One
    /// the disk refused is tried once more: there may be room by now.
    pub fn wait_saved(data_dir: &Path) -> bool {
        let file = path(data_dir);
        settled(&file);
        let _one_at_a_time = SAVES.io.lock().unwrap_or_else(PoisonError::into_inner);
        let mut w = SAVES.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(n) = w.get_mut(&file) else {
            return true;
        };
        if let Some(bytes) = n.refused.take() {
            if lj_core::atomic_file::write(&file, &bytes).is_ok() {
                n.written = n.tried;
            } else {
                n.refused = Some(bytes);
            }
        }
        n.written == n.asked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lj-settings-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_torn_settings_file_is_kept_aside_and_not_written_over() {
        let dir = scratch("torn");
        let file = path(&dir);
        let torn = br#"{"theme":"light","time_remaining":tr"#;
        std::fs::write(&file, torn).unwrap();
        let s = Settings::load(&dir);
        assert_eq!(s, Settings::default());
        let bad = dir.join("ui-settings.json.bad");
        assert_eq!(std::fs::read(&bad).unwrap(), torn);
        // The next save writes a new file and leaves the kept one alone.
        let mut s = s;
        s.time_remaining = true;
        s.save(&dir);
        assert!(newest_written(&file));
        assert!(Settings::load(&dir).time_remaining);
        assert_eq!(std::fs::read(&bad).unwrap(), torn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A settings file that cannot be read (here: no permission to read it) is not taken for a
    /// broken one: it stays where it is, the window runs on the defaults, and no save writes
    /// them over it; the next start that can read it has every setting back.
    #[cfg(unix)]
    #[test]
    fn a_settings_file_that_cannot_be_read_stays_and_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("unread");
        let file = path(&dir);
        let mine = Settings {
            shape: "sharp".into(),
            time_remaining: true,
            ..Settings::default()
        };
        std::fs::write(&file, serde_json::to_vec(&mine).unwrap()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_ok() {
            // Root reads it anyway: nothing to see.
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let s = Settings::load(&dir);
        assert_eq!(s, Settings::default());
        assert!(file.exists() && !dir.join("ui-settings.json.bad").exists());
        let mut s = s;
        s.cloud = "calm".into();
        s.save(&dir);
        assert!(!newest_written(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(Settings::load(&dir), mine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_is_not_taken_as_written_and_the_next_one_writes() {
        let dir = scratch("failed");
        // The data folder is a file: nothing can be written into it.
        let data = dir.join("data");
        std::fs::write(&data, b"in the way").unwrap();
        let mut s = Settings {
            shape: "sharp".into(),
            ..Settings::default()
        };
        s.save(&data);
        assert!(!newest_written(&path(&data)));
        // The folder is back: the next save writes every setting, the earlier change too.
        std::fs::remove_file(&data).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        s.time_remaining = true;
        s.save(&data);
        assert!(newest_written(&path(&data)));
        let back = Settings::load(&data);
        assert_eq!((back.shape.as_str(), back.time_remaining), ("sharp", true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_the_disk_refused_is_tried_once_more_at_the_end() {
        let dir = scratch("refused");
        let data = dir.join("data");
        std::fs::write(&data, b"in the way").unwrap();
        let s = Settings {
            shape: "sharp".into(),
            ..Settings::default()
        };
        s.save(&data);
        assert!(!Settings::wait_saved(&data));
        std::fs::remove_file(&data).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        assert!(Settings::wait_saved(&data));
        assert_eq!(Settings::load(&data).shape, "sharp");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_settings_file_that_cannot_be_kept_aside_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("stuck");
        let file = path(&dir);
        std::fs::write(&file, b"torn").unwrap();
        // A folder that takes no rename: the file cannot be moved aside, nor replaced.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let s = Settings::load(&dir);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Writable again, still not written over this session.
        s.save(&dir);
        assert!(!newest_written(&file));
        assert_eq!(std::fs::read(&file).unwrap(), b"torn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_one_playlist_order_of_before_goes_to_every_page() {
        use lj_library::PlaylistSort;
        let old = r#"{"playlist_sort":"title","playlist_desc":true}"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.share_out_playlist_order(["a", "b"].into_iter()));
        let title = (PlaylistSort::Title, SongSortDirection::Descending);
        assert_eq!(s.playlist_orders.favorites(), title);
        assert_eq!(s.playlist_orders.playlist("b"), title);
        // A playlist made later starts in its own order.
        assert_eq!(s.playlist_orders.playlist("new").0, PlaylistSort::Custom);
        // Once: a later start changes nothing, and the orders come back from the file.
        assert!(!s.share_out_playlist_order(["new"].into_iter()));
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        // Never changed: Favorites newest first, as Custom showed them.
        let mut s = Settings::default();
        assert!(!s.share_out_playlist_order(["a"].into_iter()));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn defaults_are_dark_and_round() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.theme, ThemePref::Dark);
        assert_eq!(s.shape, "round");
        let s: Settings =
            serde_json::from_str(r#"{"theme":"light","time_remaining":true}"#).unwrap();
        assert_eq!(s.theme, ThemePref::Light);
        assert!(s.time_remaining);
        // A file from round 1 keeps history on (the phone's default).
        assert!(s.save_history && s.remember_searches);
        assert_eq!(s.playlist_orders, PlaylistSortOrders::default());
        // The look of a file from before Player colors: the phone's defaults (Appearance.kt:56-66,
        // AppSettings.kt:158).
        assert_eq!(s.track_colors, "dynamic");
        assert_eq!(s.custom_accent, 0xFFD8343F);
        assert!(!s.pure_black);
        assert_eq!(
            (s.cloud.as_str(), s.player_background.as_str()),
            ("normal", "cloud")
        );
        // The pages of a file from before Settings → Pages: the phone's order, opening on Tracks.
        assert_eq!(
            (s.page_layout.as_str(), s.start_page.as_str()),
            ("", "tracks")
        );
    }
}
