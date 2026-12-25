// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the window was: its size and position, kept in `window.txt` in the data folder and
//! used at the next start. `LATENTJAM_WINDOW=WxH` sets the size for checks (and the position is
//! then left to the system), as `LATENTJAM_THEME` does for the theme.
//!
//! On Windows each screen has its own scaling, and the same logical corner is another point on
//! each. There the file also says the scaling the corner was counted in, as the decimals of the
//! width (`1280.144x800+120.667+64.000`: 144 dots per inch, which is 150 %), and the window opens
//! at the same pixel. A version that does not know this reads a width a fraction larger.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use iced::{window, Task};

pub const FILE: &str = "window.txt";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub width: f32,
    pub height: f32,
    /// The top-left corner, in logical pixels; none until the window was moved once.
    pub at: Option<(f32, f32)>,
    /// Windows: the dots per inch `at` was counted in (96 is 100 %).
    pub dpi: Option<u32>,
}

/// What the window is right now, as its place goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Now {
    /// It has a size and a corner of its own: these, or the ones last reported.
    Own(Option<Place>),
    /// It fills the screen: its size and corner are not the ones to come back to.
    Maximised,
    /// In full screen, minimised or closed.
    Away,
}

/// Asks what the window is now.
pub fn ask(id: window::Id) -> Task<Now> {
    window::mode(id).then(move |mode| match mode {
        window::Mode::Windowed => ask_windowed(id),
        window::Mode::Fullscreen | window::Mode::Hidden => Task::done(Now::Away),
    })
}

#[cfg(target_os = "windows")]
fn ask_windowed(id: window::Id) -> Task<Now> {
    use lj_platform::WindowPlace;
    window::raw_id::<Now>(id).map(|raw| match lj_platform::window_place(raw) {
        WindowPlace::Own { corner, size, dpi } => {
            Now::Own(Some(Place::from_pixels(corner, size, dpi)))
        }
        WindowPlace::Maximised => Now::Maximised,
        WindowPlace::Away => Now::Away,
    })
}

#[cfg(not(target_os = "windows"))]
fn ask_windowed(id: window::Id) -> Task<Now> {
    // On macOS a zoomed window is an ordinary one of that size.
    if cfg!(target_os = "macos") {
        return Task::done(Now::Own(None));
    }
    window::is_maximized(id).map(|maximised| {
        if maximised {
            Now::Maximised
        } else {
            Now::Own(None)
        }
    })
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
        let dpi = w
            .trim()
            .split_once('.')
            .filter(|(_, dpi)| dpi.len() == 3)
            .and_then(|(_, dpi)| dpi.parse::<u32>().ok())
            .filter(|dpi| (96..=960).contains(dpi));
        let mut w: f32 = w.trim().parse().ok()?;
        if dpi.is_some() {
            w = w.trunc();
        }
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
            dpi,
        })
    }

    pub fn encode(&self) -> String {
        if let (Some((x, y)), Some(dpi)) = (self.at, self.dpi) {
            let (w, h) = (self.width.round(), self.height.round());
            return format!("{w}.{dpi:03}x{h}{x:+.3}{y:+.3}");
        }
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
            ..self
        }
    }

    /// The place of a window whose corner and own area are these in pixels.
    #[cfg(any(target_os = "windows", test))]
    fn from_pixels(corner: (i32, i32), size: (u32, u32), dpi: u32) -> Place {
        let scale = dpi as f32 / 96.0;
        Place {
            width: size.0 as f32 / scale,
            height: size.1 as f32 / scale,
            at: Some((corner.0 as f32 / scale, corner.1 as f32 / scale)),
            dpi: Some(dpi),
        }
    }

    /// The corner in pixels. A file that does not say the scaling is read with the main screen's,
    /// `main_dpi`.
    #[cfg(any(target_os = "windows", test))]
    fn corner_in_pixels(&self, main_dpi: u32) -> Option<(i32, i32)> {
        let scale = self.dpi.unwrap_or(main_dpi) as f32 / 96.0;
        self.at
            .map(|(x, y)| ((x * scale).round() as i32, (y * scale).round() as i32))
    }

    /// Where the window is to open; none leaves it to the system.
    #[cfg(not(target_os = "windows"))]
    pub fn position(self) -> Option<window::Position> {
        self.at
            .map(|(x, y)| window::Position::Specific(iced::Point::new(x, y)))
    }

    /// Where the window is to open; none leaves it to the system.
    #[cfg(target_os = "windows")]
    pub fn position(self) -> Option<window::Position> {
        self.at?;
        *OPENING.lock().unwrap_or_else(PoisonError::into_inner) = Some(self);
        // A plain position would be counted in the scaling of whichever screen Windows makes the
        // window on. This one is counted from the main screen's corner, in its scaling.
        Some(window::Position::SpecificWith(corner_at_start))
    }
}

/// The place `corner_at_start` puts the window at.
#[cfg(target_os = "windows")]
static OPENING: Mutex<Option<Place>> = Mutex::new(None);

/// The remembered corner in the main screen's logical pixels, asked for just before the window is
/// made; near the main screen's own corner when the window's title would be on no screen (a
/// monitor that is gone).
#[cfg(target_os = "windows")]
fn corner_at_start(_window: iced::Size, _screen: iced::Size) -> iced::Point {
    let main_dpi = lj_platform::main_screen_dpi();
    let place = *OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    place
        .and_then(|p| Some((p.corner_in_pixels(main_dpi)?, p.width)))
        .filter(|&(corner, width)| lj_platform::title_in_reach(corner, width))
        .map_or(iced::Point::new(40.0, 40.0), |((x, y), _)| {
            let scale = main_dpi as f32 / 96.0;
            iced::Point::new(x as f32 / scale, y as f32 / scale)
        })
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
    let write = || {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(place.encode().as_bytes())?;
        lj_core::atomic_file::sync(&f)
    };
    let written = write().and_then(|()| std::fs::rename(&tmp, &target));
    if written.is_err() {
        // On a full disk it would hold the last of the room.
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// The places not saved yet, by the data folder they go to.
static NOTED: Mutex<BTreeMap<PathBuf, Place>> = Mutex::new(BTreeMap::new());

/// Keeps `place` to be saved by the next [`save_noted`].
pub fn note(data: &Path, place: Place) {
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    noted.insert(data.to_path_buf(), place);
}

/// Drops the place noted for `data` and not saved yet: the file's stays.
pub fn forget(data: &Path) {
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    noted.remove(data);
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

    /// Windows: whatever the scaling of its screen, the window comes back to the same pixel in the
    /// same logical size, start after start.
    #[test]
    fn a_corner_in_pixels_survives_every_scaling() {
        for dpi in [96, 118, 120, 144, 168, 192, 240, 288, 480] {
            for corner in [(0, 0), (1, -1), (2567, 101), (-3839, 1433), (7679, -2159)] {
                // The window's area as Windows makes it: whole pixels.
                let pixels = |logical: f32| (logical * dpi as f32 / 96.0).round() as u32;
                let size = (pixels(1101.0), pixels(733.0));
                let text = Place::from_pixels(corner, size, dpi).encode();
                let p = Place::parse(&text, MIN).unwrap();
                assert_eq!((p.width, p.height, p.dpi), (1101.0, 733.0, Some(dpi)));
                assert_eq!(p.corner_in_pixels(96), Some(corner), "{text}");
                assert_eq!(p.encode(), text);
            }
        }
        // Before the scaling was written: the main screen's.
        let old = Place::parse("1000x700+100+50", MIN).unwrap();
        assert_eq!(old.dpi, None);
        assert_eq!(old.corner_in_pixels(144), Some((150, 75)));
    }

    /// The version before read the size and the corner as plain logical numbers.
    #[test]
    fn a_version_that_knows_no_scaling_reads_the_same_logical_place() {
        let text = Place::from_pixels((300, -150), (1650, 1080), 144).encode();
        assert_eq!(text, "1100.144x720+200.000-100.000");
        let (width, rest) = text.split_once('x').unwrap();
        assert_eq!(width.parse::<f32>().unwrap().round(), 1100.0);
        assert!(rest.starts_with("720+200.000-"));
    }

    #[test]
    fn saved_atomically_and_read_back() {
        let d = std::env::temp_dir().join(format!("lj-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Place {
            width: 1100.0,
            height: 720.0,
            at: Some((40.0, 60.0)),
            dpi: None,
        };
        if std::env::var_os("LATENTJAM_WINDOW").is_none() {
            save(&d, &p).unwrap();
            assert_eq!(load(&d, MIN), Some(p));
            assert!(!d.join("window.txt.tmp").exists());
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
