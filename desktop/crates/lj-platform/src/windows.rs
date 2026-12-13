// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows: roaming data under %APPDATA%, cache under %LOCALAPPDATA%. Not run yet; the Windows
// session owns this file (it may switch to the known-folder API).

use std::path::PathBuf;

use lj_core::AppDirs;

pub fn app_dirs() -> AppDirs {
    let profile = super::home_dir("USERPROFILE");
    let dir = |var: &str, fallback: &[&str]| {
        super::non_empty_env(var)
            .map(PathBuf::from)
            .unwrap_or_else(|| fallback.iter().fold(profile.clone(), |p, s| p.join(s)))
            .join("LatentJam")
    };
    AppDirs {
        data: dir("APPDATA", &["AppData", "Roaming"]),
        cache: dir("LOCALAPPDATA", &["AppData", "Local"]),
    }
}
