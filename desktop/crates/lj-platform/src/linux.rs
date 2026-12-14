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

/// The models and data packs installed with the program: `<program's folder>/ml` (a portable
/// folder or an AppImage's tree), then `<program's folder>/../share/latentjam/ml` (installed under
/// a prefix: `/usr/bin/latentjam` with `/usr/share/latentjam/ml`).
pub fn bundled_ml_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    ml_dirs_for(&exe).into_iter().find(|d| d.is_dir())
}

/// The places [`bundled_ml_dir`] looks, in order, for a program at `exe`.
fn ml_dirs_for(exe: &std::path::Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else {
        return Vec::new();
    };
    let mut out = vec![dir.join("ml")];
    if let Some(prefix) = dir.parent() {
        out.push(prefix.join("share").join("latentjam").join("ml"));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn the_ml_folder_is_beside_the_program_or_under_its_prefix() {
        assert_eq!(
            super::ml_dirs_for(Path::new("/usr/bin/latentjam")),
            [
                PathBuf::from("/usr/bin/ml"),
                PathBuf::from("/usr/share/latentjam/ml")
            ]
        );
        assert_eq!(
            super::ml_dirs_for(Path::new("/opt/LatentJam/latentjam"))[0],
            PathBuf::from("/opt/LatentJam/ml")
        );
    }
}
