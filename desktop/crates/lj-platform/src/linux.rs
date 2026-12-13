// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Linux: the XDG base directory rules.

use std::path::PathBuf;

use lj_core::AppDirs;

pub fn app_dirs() -> AppDirs {
    let home = super::home_dir("HOME");
    // The spec says relative values are invalid and must be ignored.
    let base = |var: &str, default: &[&str]| {
        super::non_empty_env(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| default.iter().fold(home.clone(), |p, s| p.join(s)))
    };
    AppDirs {
        data: base("XDG_DATA_HOME", &[".local", "share"]).join("latentjam"),
        cache: base("XDG_CACHE_HOME", &[".cache"]).join("latentjam"),
    }
}
