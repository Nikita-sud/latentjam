// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The icon set: Material Symbols Rounded (Apache-2.0, google/material-design-icons, weight 400,
//! grade 0, optical size 24), filled and outlined as the mockups use them, and the LatentJam mark.
//! Only the icons the window uses are in `assets/icons`.
//!
//! Each icon is one path of M/L/H/V/Q/T/Z commands. It is filled here with tiny-skia (the
//! library iced's software renderer is made of) at the exact device-pixel size and colour, and
//! shown as an image: crisp at any scale, and no SVG engine in the build.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use iced::widget::image;
use iced::{Color, Element, Length};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Album,
    ArrowBack,
    ArrowDownward,
    ArrowUpward,
    AutoAwesome,
    BarChart,
    Bedtime,
    Block,
    Category,
    Check,
    ChevronLeft,
    ChevronRight,
    Close,
    CreateNewFolder,
    Delete,
    Edit,
    Favorite,
    FileOpen,
    Folder,
    Info,
    KeyboardArrowDown,
    LibraryAdd,
    Lyrics,
    Map,
    MoreVert,
    MusicNote,
    /// A loudspeaker (the project's own drawing, in the set's style).
    OutputDevice,
    Pause,
    Person,
    PersonOff,
    PlayArrow,
    PlaylistAdd,
    PlaylistPlay,
    QueueMusic,
    Repeat,
    RepeatOne,
    Search,
    SelectAll,
    Settings,
    Shuffle,
    SkipNext,
    SkipPrevious,
    Sort,
    Straight,
    VisibilityOff,
    VolumeOff,
    VolumeUp,
    /// The LatentJam mark (LatentJamMark.kt), also the SMART glyph.
    Mark,
}

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/icons/",
            $name,
            ".svg"
        ))
    };
}

impl Icon {
    /// The SVG source. Icons whose filled and outlined forms are the same have one file.
    fn source(self, filled: bool) -> &'static str {
        use Icon::*;
        match (self, filled) {
            (Album, true) => file!("album_fill1"),
            (Album, false) => file!("album"),
            (ArrowBack, _) => file!("arrow_back"),
            (ArrowDownward, _) => file!("arrow_downward"),
            (ArrowUpward, _) => file!("arrow_upward"),
            (AutoAwesome, true) => file!("auto_awesome_fill1"),
            (AutoAwesome, false) => file!("auto_awesome"),
            (BarChart, true) => file!("bar_chart_fill1"),
            (BarChart, false) => file!("bar_chart"),
            (Bedtime, _) => file!("bedtime"),
            (Block, _) => file!("block"),
            (Category, true) => file!("category_fill1"),
            (Category, false) => file!("category"),
            (Check, _) => file!("check"),
            (ChevronLeft, _) => file!("chevron_left"),
            (ChevronRight, _) => file!("chevron_right"),
            (Close, _) => file!("close"),
            (CreateNewFolder, _) => file!("create_new_folder_fill1"),
            (Delete, _) => file!("delete"),
            (Edit, true) => file!("edit_fill1"),
            (Edit, false) => file!("edit"),
            (Favorite, true) => file!("favorite_fill1"),
            (Favorite, false) => file!("favorite"),
            (FileOpen, _) => file!("file_open"),
            (Folder, true) => file!("folder_fill1"),
            (Folder, false) => file!("folder"),
            (Info, _) => file!("info"),
            (KeyboardArrowDown, _) => file!("keyboard_arrow_down"),
            (LibraryAdd, _) => file!("library_add_fill1"),
            (Lyrics, _) => file!("lyrics_fill1"),
            (Map, true) => file!("map_fill1"),
            (Map, false) => file!("map"),
            (MoreVert, _) => file!("more_vert"),
            (MusicNote, true) => file!("music_note_fill1"),
            (MusicNote, false) => file!("music_note"),
            (OutputDevice, _) => file!("output_device"),
            (Pause, _) => file!("pause_fill1"),
            (Person, true) => file!("person_fill1"),
            (Person, false) => file!("person"),
            (PersonOff, _) => file!("person_off"),
            (PlayArrow, true) => file!("play_arrow_fill1"),
            (PlayArrow, false) => file!("play_arrow"),
            (PlaylistAdd, _) => file!("playlist_add"),
            (PlaylistPlay, _) => file!("playlist_play"),
            (QueueMusic, true) => file!("queue_music_fill1"),
            (QueueMusic, false) => file!("queue_music"),
            (Repeat, _) => file!("repeat"),
            (RepeatOne, _) => file!("repeat_one"),
            (Search, _) => file!("search"),
            (SelectAll, _) => file!("select_all"),
            (Settings, true) => file!("settings_fill1"),
            (Settings, false) => file!("settings"),
            (Shuffle, _) => file!("shuffle"),
            (SkipNext, _) => file!("skip_next_fill1"),
            (SkipPrevious, _) => file!("skip_previous_fill1"),
            (Sort, _) => file!("sort"),
            (Straight, _) => file!("straight"),
            (VisibilityOff, _) => file!("visibility_off"),
            (VolumeOff, _) => file!("volume_off_fill1"),
            (VolumeUp, _) => file!("volume_up_fill1"),
            (Mark, _) => "",
        }
    }
}

/// Drawn the other way round in a right-to-left window: arrows along the reading direction,
/// lists with their mark at one side, and the loudspeaker, as the phone does (its
/// `Icons.AutoMirrored`). The transport's symbols, shuffle and repeat are not: they are about
/// time, and the brand mark is a mark.
fn turns(which: Icon) -> bool {
    use Icon::*;
    matches!(
        which,
        ArrowBack
            | ChevronLeft
            | ChevronRight
            | PlaylistAdd
            | PlaylistPlay
            | QueueMusic
            | Sort
            | VolumeOff
            | VolumeUp
    )
}

/// The drawing's box: (left, top, side). Material Symbols files use `0 -960 960 960`; a few
/// older ones only give `width="24" height="24"`.
fn view_box(svg: &str) -> (f32, f32, f32) {
    let found = svg.find("viewBox=\"").and_then(|i| {
        let rest = &svg[i + 9..];
        let v: Vec<f32> = rest[..rest.find('"')?]
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        (v.len() == 4).then(|| (v[0], v[1], v[2]))
    });
    found.unwrap_or((0.0, 0.0, 24.0))
}

/// The `d` attribute of the file's one path.
fn path_data(svg: &str) -> &str {
    let start = svg.find(" d=\"").map_or(svg.len(), |i| i + 4);
    let end = svg[start..].find('"').map_or(svg.len(), |e| start + e);
    &svg[start..end]
}

/// Parser state for [`build_path`].
struct Pen {
    pb: PathBuilder,
    x: f32,
    y: f32,
    sx: f32,
    sy: f32,
    /// The last quadratic control point, for T.
    last_q: Option<(f32, f32)>,
}

impl Pen {
    fn run(&mut self, cmd: char, nums: &[f32], map: &impl Fn(f32, f32) -> (f32, f32)) {
        let rel = cmd.is_ascii_lowercase();
        let up = cmd.to_ascii_uppercase();
        if up == 'Z' {
            self.pb.close();
            self.x = self.sx;
            self.y = self.sy;
            self.last_q = None;
            return;
        }
        let n = match up {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            _ => return,
        };
        for (i, a) in nums.chunks_exact(n).enumerate() {
            let (ox, oy) = if rel { (self.x, self.y) } else { (0.0, 0.0) };
            match up {
                'M' if i == 0 => {
                    self.x = ox + a[0];
                    self.y = oy + a[1];
                    self.sx = self.x;
                    self.sy = self.y;
                    let p = map(self.x, self.y);
                    self.pb.move_to(p.0, p.1);
                    self.last_q = None;
                }
                'M' | 'L' => {
                    self.x = ox + a[0];
                    self.y = oy + a[1];
                    self.line(map);
                }
                'H' => {
                    self.x = if rel { self.x + a[0] } else { a[0] };
                    self.line(map);
                }
                'V' => {
                    self.y = if rel { self.y + a[0] } else { a[0] };
                    self.line(map);
                }
                'Q' => {
                    let (cx, cy) = (ox + a[0], oy + a[1]);
                    self.x = ox + a[2];
                    self.y = oy + a[3];
                    self.quad(cx, cy, map);
                }
                _ => {
                    // T: the reflection of the last control point, or the current point.
                    let (cx, cy) = match self.last_q {
                        Some((qx, qy)) => (2.0 * self.x - qx, 2.0 * self.y - qy),
                        None => (self.x, self.y),
                    };
                    self.x = ox + a[0];
                    self.y = oy + a[1];
                    self.quad(cx, cy, map);
                }
            }
        }
    }

    fn line(&mut self, map: &impl Fn(f32, f32) -> (f32, f32)) {
        let p = map(self.x, self.y);
        self.pb.line_to(p.0, p.1);
        self.last_q = None;
    }

    fn quad(&mut self, cx: f32, cy: f32, map: &impl Fn(f32, f32) -> (f32, f32)) {
        let (c, p) = (map(cx, cy), map(self.x, self.y));
        self.pb.quad_to(c.0, c.1, p.0, p.1);
        self.last_q = Some((cx, cy));
    }
}

/// Builds an SVG path of M, L, H, V, Q, T and Z (absolute and relative): the commands Material
/// Symbols use. `map` places a point.
pub fn build_path(d: &str, map: impl Fn(f32, f32) -> (f32, f32)) -> Option<tiny_skia::Path> {
    let mut pen = Pen {
        pb: PathBuilder::new(),
        x: 0.0,
        y: 0.0,
        sx: 0.0,
        sy: 0.0,
        last_q: None,
    };
    let mut cmd = ' ';
    let mut nums: Vec<f32> = Vec::new();
    let mut num = String::new();
    fn push(num: &mut String, nums: &mut Vec<f32>) {
        if !num.is_empty() {
            if let Ok(v) = num.parse::<f32>() {
                nums.push(v);
            }
            num.clear();
        }
    }
    for c in d.chars() {
        match c {
            'M' | 'm' | 'L' | 'l' | 'H' | 'h' | 'V' | 'v' | 'Q' | 'q' | 'T' | 't' | 'Z' | 'z' => {
                push(&mut num, &mut nums);
                if cmd != ' ' {
                    pen.run(cmd, &nums, &map);
                }
                nums.clear();
                cmd = c;
            }
            '-' => {
                // A minus starts a number unless it follows an exponent.
                if !num.ends_with('e') {
                    push(&mut num, &mut nums);
                }
                num.push(c);
            }
            '.' if num.contains('.') => {
                push(&mut num, &mut nums);
                num.push(c);
            }
            '0'..='9' | '.' | 'e' => num.push(c),
            _ => push(&mut num, &mut nums),
        }
    }
    push(&mut num, &mut nums);
    if cmd != ' ' {
        pen.run(cmd, &nums, &map);
    }
    pen.pb.finish()
}

/// The coverage of `which` at `px` × `px` device pixels (alpha only).
fn mask(which: Icon, filled: bool, px: u32) -> Vec<u8> {
    let Some(mut pixmap) = Pixmap::new(px.max(1), px.max(1)) else {
        return Vec::new();
    };
    let s = px as f32;
    if which == Icon::Mark {
        draw_mark(&mut pixmap, s);
    } else {
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);
        paint.anti_alias = true;
        let svg = which.source(filled);
        let (left, top, side) = view_box(svg);
        let k = s / side;
        if let Some(path) = build_path(path_data(svg), |x, y| ((x - left) * k, (y - top) * k)) {
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    pixmap.pixels().iter().map(|p| p.alpha()).collect()
}

/// LatentJamMark.kt: the 100 × 100 brand geometry, scaled 1.5× about (50, 52.5) as the phone
/// does to give it the weight of Material's icons.
fn draw_mark(pixmap: &mut Pixmap, side: f32) {
    let k = side / 100.0;
    let map = |x: f32, y: f32| ((50.0 + (x - 50.0) * 1.5) * k, (52.5 + (y - 52.5) * 1.5) * k);
    let stroke = |w: f32| Stroke {
        width: w * 1.5 * k,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    // The ghost "L" at 40 %.
    paint.set_color_rgba8(255, 255, 255, 102);
    let mut pb = PathBuilder::new();
    let (a, b, c) = (map(30.0, 30.0), map(30.0, 75.0), map(45.0, 75.0));
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    pb.line_to(c.0, c.1);
    if let Some(p) = pb.finish() {
        pixmap.stroke_path(&p, &paint, &stroke(6.0), Transform::identity(), None);
    }
    paint.set_color_rgba8(255, 255, 255, 255);
    let mut pb = PathBuilder::new();
    let (m0, c1, c2, e) = (
        map(30.0, 30.0),
        map(50.0, 30.0),
        map(50.0, 50.0),
        map(70.0, 50.0),
    );
    pb.move_to(m0.0, m0.1);
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
    let (c3, c4, e2) = (map(70.0, 70.0), map(60.0, 75.0), map(45.0, 75.0));
    pb.move_to(e.0, e.1);
    pb.cubic_to(c3.0, c3.1, c4.0, c4.1, e2.0, e2.1);
    if let Some(path) = pb.finish() {
        pixmap.stroke_path(&path, &paint, &stroke(7.0), Transform::identity(), None);
    }
    for (x, y) in [(30.0, 30.0), (70.0, 50.0), (45.0, 75.0)] {
        let c = map(x, y);
        if let Some(circle) = PathBuilder::from_circle(c.0, c.1, 9.0 * 1.5 * k) {
            pixmap.fill_path(
                &circle,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

type MaskKey = (Icon, bool, u32);
/// The last: turned over, for a right-to-left window.
type TintKey = (Icon, bool, u32, [u8; 4], bool);

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static MASKS: RefCell<HashMap<MaskKey, std::rc::Rc<Vec<u8>>>> = RefCell::new(HashMap::new());
    static TINTED: RefCell<HashMap<TintKey, image::Handle>> = RefCell::new(HashMap::new());
}

/// The window's scale factor; icons are drawn for it.
pub fn set_scale(s: f32) {
    SCALE.with(|c| c.set(s.max(0.5)));
}

pub fn scale() -> f32 {
    SCALE.with(Cell::get)
}

/// Tinted icons kept; past this the whole set is dropped (a theme change makes a new set, and
/// the set in use is small).
const TINT_LIMIT: usize = 1500;

fn handle(which: Icon, filled: bool, px: u32, color: Color) -> image::Handle {
    let rgba = color.into_rgba8();
    let turned = crate::i18n::rtl() && turns(which);
    let key = (which, filled, px, rgba, turned);
    if let Some(h) = TINTED.with(|t| t.borrow().get(&key).cloned()) {
        return h;
    }
    let m = MASKS.with(|m| {
        m.borrow_mut()
            .entry((which, filled, px))
            .or_insert_with(|| std::rc::Rc::new(mask(which, filled, px)))
            .clone()
    });
    let mut out = Vec::with_capacity(m.len() * 4);
    for &a in m.iter() {
        let alpha = (a as u32 * rgba[3] as u32 + 127) / 255;
        out.extend_from_slice(&[rgba[0], rgba[1], rgba[2], alpha as u8]);
    }
    if turned {
        turn_over(&mut out, px);
    }
    let h = image::Handle::from_rgba(px, px, out);
    TINTED.with(|t| {
        let mut t = t.borrow_mut();
        if t.len() >= TINT_LIMIT {
            t.clear();
        }
        t.insert(key, h.clone());
    });
    h
}

/// Swaps left and right in a picture of `px` RGBA pixels a row.
fn turn_over(rgba: &mut [u8], px: u32) {
    for row in rgba.as_chunks_mut::<4>().0.chunks_mut(px as usize) {
        row.reverse();
    }
}

/// An icon of `size` logical pixels, tinted `color`.
pub fn icon<'a, Message: 'a>(
    which: Icon,
    size: f32,
    color: Color,
    filled: bool,
) -> Element<'a, Message> {
    let px = (size * scale()).round().max(1.0) as u32;
    image(handle(which, filled, px, color))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .filter_method(image::FilterMethod::Linear)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_that_point_along_the_line_turn_over_and_the_others_do_not() {
        for which in [Icon::ArrowBack, Icon::ChevronRight, Icon::QueueMusic] {
            assert!(turns(which), "{which:?}");
        }
        for which in [Icon::PlayArrow, Icon::SkipNext, Icon::Repeat, Icon::Search] {
            assert!(!turns(which), "{which:?}");
        }
        let mut rgba: Vec<u8> = (0..16).collect();
        turn_over(&mut rgba, 2);
        assert_eq!(rgba, [4, 5, 6, 7, 0, 1, 2, 3, 12, 13, 14, 15, 8, 9, 10, 11]);
    }

    #[test]
    fn every_icon_parses_and_draws() {
        use Icon::*;
        let all = [
            Album,
            ArrowBack,
            ArrowDownward,
            ArrowUpward,
            AutoAwesome,
            BarChart,
            Bedtime,
            Block,
            Category,
            Check,
            ChevronLeft,
            ChevronRight,
            Close,
            CreateNewFolder,
            Delete,
            Edit,
            Favorite,
            FileOpen,
            Folder,
            Info,
            KeyboardArrowDown,
            LibraryAdd,
            Lyrics,
            Map,
            MoreVert,
            MusicNote,
            OutputDevice,
            Pause,
            Person,
            PersonOff,
            PlayArrow,
            PlaylistAdd,
            PlaylistPlay,
            QueueMusic,
            Repeat,
            RepeatOne,
            Search,
            SelectAll,
            Settings,
            Shuffle,
            SkipNext,
            SkipPrevious,
            Sort,
            Straight,
            VisibilityOff,
            VolumeOff,
            VolumeUp,
            Mark,
        ];
        for i in all {
            for filled in [false, true] {
                let m = mask(i, filled, 24);
                assert_eq!(m.len(), 24 * 24);
                let ink: u32 = m.iter().map(|&a| a as u32).sum();
                // Something drawn, and not a full square.
                assert!(ink > 255 * 20, "{i:?} {filled}: {ink}");
                assert!(ink < 255 * 24 * 24 * 9 / 10, "{i:?} {filled}: {ink}");
            }
        }
    }

    #[test]
    fn filled_play_is_the_triangle() {
        let m = mask(Icon::PlayArrow, true, 24);
        let a = |x: usize, y: usize| m[y * 24 + x];
        // Inside the triangle, and outside it on the right edge.
        assert!(a(10, 12) > 200);
        assert_eq!(a(22, 3), 0);
    }

    #[test]
    fn path_parser_handles_relative_and_smooth_quadratics() {
        let p = build_path("M0 0h10v10H0z", |x, y| (x, y)).unwrap();
        let b = p.bounds();
        assert_eq!(
            (b.left(), b.top(), b.right(), b.bottom()),
            (0.0, 0.0, 10.0, 10.0)
        );
        let p = build_path("M0 0q5-5 10 0t10 0", |x, y| (x, y)).unwrap();
        assert_eq!(p.bounds().right(), 20.0);
        // Numbers run together: "-.5.5" is -0.5 and 0.5.
        let p = build_path("M1-.5.5 2L3 3", |x, y| (x, y)).unwrap();
        assert_eq!(p.points()[0], tiny_skia::Point::from_xy(1.0, -0.5));
        assert_eq!(p.points()[1], tiny_skia::Point::from_xy(0.5, 2.0));
    }
}
