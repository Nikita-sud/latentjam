// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the window was: its size and position, kept in `window.txt` in the data folder and
//! used at the next start. `LATENTJAM_WINDOW=WxH` sets the size for checks (and the position is
//! then left to the system), as `LATENTJAM_THEME` does for the theme.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

pub const FILE: &str = "window.txt";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub width: f32,
    pub height: f32,
    /// The top-left corner, in logical pixels; none until the window was moved once.
    pub at: Option<(f32, f32)>,
}

/// Sizes beyond this are a damaged file, not a window.
const MAX_SIDE: f32 = 16_384.0;

/// Windows says a minimised window is at (-32000, -32000) in pixels, which is no place on a screen.
/// Its largest scaling is 500 %, which makes that -6400 here; no window is this far both left of
/// and above the main screen.
const FAR_OFF: f32 = -5_000.0;

/// Whether a window can have this size: Windows says a minimised one has none.
pub fn is_size(width: f32, height: f32) -> bool {
    width >= 1.0 && height >= 1.0
}

/// Whether a window's corner can be here, on a screen left of or above the main one too.
pub fn is_position(x: f32, y: f32) -> bool {
    x > FAR_OFF || y > FAR_OFF
}

impl Place {
    /// "1280x800" or "1280x800+120+64" (the position may be negative on a screen left of or
    /// above the main one).
    pub fn parse(s: &str, min: (f32, f32)) -> Option<Place> {
        let s = s.trim();
        let (size, at) = match s.find(['+', '-']) {
            Some(i) => (&s[..i], Some(&s[i..])),
            None => (s, None),
        };
        let (w, h) = size.split_once(['x', 'X'])?;
        let w: f32 = w.trim().parse().ok()?;
        let h: f32 = h.trim().parse().ok()?;
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return None;
        }
        let at = match at {
            None => None,
            Some(rest) => {
                // Two signed numbers: "+120+64", "-1500+30".
                let mut nums = Vec::new();
                let mut cur = String::new();
                for c in rest.chars() {
                    if (c == '+' || c == '-') && !cur.is_empty() {
                        nums.push(cur.clone());
                        cur.clear();
                    }
                    cur.push(c);
                }
                nums.push(cur);
                if nums.len() != 2 {
                    return None;
                }
                let x: f32 = nums[0].parse().ok()?;
                let y: f32 = nums[1].parse().ok()?;
                (x.is_finite() && y.is_finite() && x.abs() < 100_000.0 && y.abs() < 100_000.0)
                    .then_some((x, y))
                    .filter(|&(x, y)| is_position(x, y))
            }
        };
        Some(Place {
            width: w.clamp(min.0, MAX_SIDE),
            height: h.clamp(min.1, MAX_SIDE),
            at,
        })
    }

    pub fn encode(&self) -> String {
        let mut s = format!("{}x{}", self.width.round(), self.height.round());
        if let Some((x, y)) = self.at {
            let x = x.round() as i64;
            let y = y.round() as i64;
            s.push_str(&format!(
                "{}{x}{}{y}",
                if x >= 0 { "+" } else { "" },
                if y >= 0 { "+" } else { "" }
            ));
        }
        s
    }

    /// No larger than the screen the window is on (logical size). The position stays: screens
    /// left of or above the main one have negative corners, and the screen's own corner is not
    /// known here; a window on no screen at all is moved back by the caller.
    pub fn fit(self, screen: (f32, f32)) -> Place {
        Place {
            width: self.width.min(screen.0),
            height: self.height.min(screen.1),
            at: self.at,
        }
    }
}

pub fn path(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// The size for this start: the switch, else the file, else none.
pub fn load(data: &Path, min: (f32, f32)) -> Option<Place> {
    if let Ok(v) = std::env::var("LATENTJAM_WINDOW") {
        return Place::parse(&v, min).map(|p| Place { at: None, ..p });
    }
    let text = std::fs::read_to_string(path(data)).ok()?;
    Place::parse(&text, min)
}

/// Writes the place: a temporary file beside it, then a rename, so a crash leaves the old one.
pub fn save(data: &Path, place: &Place) -> std::io::Result<()> {
    if std::env::var_os("LATENTJAM_WINDOW").is_some() {
        // A check's size is not the listener's.
        return Ok(());
    }
    std::fs::create_dir_all(data)?;
    let target = path(data);
    let tmp = data.join(format!("{FILE}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(place.encode().as_bytes())?;
        lj_core::atomic_file::sync(&f)?;
    }
    std::fs::rename(&tmp, &target)
}

/// The places not saved yet, by the data folder they go to.
static NOTED: Mutex<BTreeMap<PathBuf, Place>> = Mutex::new(BTreeMap::new());

/// Keeps `place` to be saved by the next [`save_noted`].
pub fn note(data: &Path, place: Place) {
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    noted.insert(data.to_path_buf(), place);
}

/// Saves the place last noted for `data`, unless it is saved already.
pub fn save_noted(data: &Path) {
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(place) = noted.remove(data) {
        if let Err(e) = save(data, &place) {
            eprintln!("[ui] window place not saved: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: (f32, f32) = (640.0, 480.0);

    #[test]
    fn places_round_trip() {
        for s in [
            "1280x800",
            "1280x800+120+64",
            "1000x700-1500+30",
            "900x600+10-5",
        ] {
            let p = Place::parse(s, MIN).unwrap();
            assert_eq!(p.encode(), s);
        }
    }

    #[test]
    fn bad_files_and_tiny_sizes() {
        assert_eq!(Place::parse("", MIN), None);
        assert_eq!(Place::parse("big", MIN), None);
        assert_eq!(Place::parse("0x500", MIN), None);
        assert_eq!(Place::parse("NaNx500", MIN), None);
        assert_eq!(Place::parse("800x600+1", MIN), None);
        let p = Place::parse("100x100", MIN).unwrap();
        assert_eq!((p.width, p.height), MIN);
        let p = Place::parse("99999x99999", MIN).unwrap();
        assert_eq!(p.width, MAX_SIDE);
    }

    #[test]
    fn a_minimised_window_has_no_size_and_no_place() {
        assert!(!is_size(0.0, 0.0) && !is_size(800.0, 0.0) && is_size(800.0, 600.0));
        // As Windows reports it, at 100 % and at its largest scaling, 500 %.
        assert!(!is_position(-32_000.0, -32_000.0) && !is_position(-6_400.0, -6_400.0));
        assert!(is_position(-3_840.0, -2_160.0));
        assert!(is_position(-12_000.0, 40.0) && is_position(40.0, -12_000.0));
        let p = Place::parse("1000x700-32000-32000", MIN).unwrap();
        assert_eq!((p.width, p.height, p.at), (1000.0, 700.0, None));
    }

    #[test]
    fn a_window_larger_than_its_screen_shrinks() {
        let screen = (1440.0, 900.0);
        let on = Place::parse("1000x700-1600+50", MIN).unwrap().fit(screen);
        assert_eq!(on.at, Some((-1600.0, 50.0)));
        assert_eq!((on.width, on.height), (1000.0, 700.0));
        let big = Place::parse("3000x2000+0+0", MIN).unwrap().fit(screen);
        assert_eq!((big.width, big.height), screen);
    }

    #[test]
    fn saved_atomically_and_read_back() {
        let d = std::env::temp_dir().join(format!("lj-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Place {
            width: 1100.0,
            height: 720.0,
            at: Some((40.0, 60.0)),
        };
        if std::env::var_os("LATENTJAM_WINDOW").is_none() {
            save(&d, &p).unwrap();
            assert_eq!(load(&d, MIN), Some(p));
            assert!(!d.join("window.txt.tmp").exists());
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
