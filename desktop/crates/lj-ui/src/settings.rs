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
    }
}
