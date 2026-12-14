// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop's light or dark choice on Linux when the window system does not say (X11 has no
//! such setting): GNOME's `color-scheme`, asked of `gsettings` with a time limit, no new crate.

/// `gsettings get org.gnome.desktop.interface color-scheme` prints `'prefer-dark'`,
/// `'prefer-light'` or `'default'` (light).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_color_scheme(out: &str) -> Option<bool> {
    match out.trim().trim_matches('\'') {
        "prefer-dark" => Some(true),
        "prefer-light" | "default" => Some(false),
        _ => None,
    }
}

/// Asks `gsettings`; none when it is missing, fails, or takes over a second.
#[cfg(target_os = "linux")]
pub fn ask() -> Option<bool> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if start.elapsed() > Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    parse_color_scheme(&out)
}

#[cfg(not(target_os = "linux"))]
pub fn ask() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::parse_color_scheme;

    #[test]
    fn gnome_color_schemes() {
        assert_eq!(parse_color_scheme("'prefer-dark'\n"), Some(true));
        assert_eq!(parse_color_scheme("'prefer-light'"), Some(false));
        assert_eq!(parse_color_scheme("'default'"), Some(false));
        assert_eq!(parse_color_scheme("No such key"), None);
        assert_eq!(parse_color_scheme(""), None);
    }
}
