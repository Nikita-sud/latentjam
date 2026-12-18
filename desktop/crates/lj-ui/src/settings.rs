// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's own settings, kept in `ui-settings.json` in the data folder. A file that does not
//! parse gives the defaults; the defaults are what the memo asks for (dark theme, round shapes).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    System,
    Light,
    #[default]
    Dark,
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
    /// The player shows the time left instead of the length.
    pub time_remaining: bool,
    /// The volume before Mute.
    pub unmuted_volume: f32,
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
    /// A playlist page's order: "custom", "recent", "title", "artist", "album", "duration", "plays".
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

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::Dark,
            shape: "round".to_string(),
            track_sort: "title".to_string(),
            track_desc: false,
            album_sort: "title".to_string(),
            album_desc: false,
            time_remaining: false,
            unmuted_volume: 1.0,
            save_history: true,
            remember_searches: true,
            folders_as_list: false,
            folder_sort: "name".to_string(),
            folder_desc: false,
            language: "system".to_string(),
            album_folders: Vec::new(),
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
        let mut s: Settings = std::fs::read(path(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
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

    /// Written in a thread: the window does not wait for the disk.
    pub fn save(&self, data_dir: &Path) {
        let p = path(data_dir);
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            std::thread::spawn(move || {
                let tmp = p.with_extension("tmp");
                if std::fs::write(&tmp, bytes).is_ok() {
                    let _ = std::fs::rename(tmp, p);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(s.playlist_sort, "custom");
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
