// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// macOS: the standard Library folders. Not run yet; the macOS session owns this file.

use lj_core::AppDirs;

pub fn app_dirs() -> AppDirs {
    let lib = super::home_dir("HOME").join("Library");
    AppDirs {
        data: lib.join("Application Support").join("LatentJam"),
        cache: lib.join("Caches").join("LatentJam"),
    }
}
