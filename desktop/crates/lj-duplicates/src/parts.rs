// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which files their own tags and names tell to be different parts of one work
//! (`ReleaseParts.kt`). The sound cannot: two parts of an audiobook, read by one voice and cut to
//! one length, are as near to each other as two encodes of one song.
//!
//! Asked only about pairs the audio already matches, so nothing is worked out for a track that
//! sounds like no other.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use lj_library::catalog::{album_keys, album_title_key};
use lj_library::name_key::name_key;
use lj_library::{kt, Track, TrackDescriptor, TrackId};

pub struct ReleaseParts<'a> {
    tracks: &'a [Track],
    by_id: OnceCell<HashMap<String, usize>>,
    album_keys: OnceCell<HashMap<TrackId, String>>,
    by_folder: OnceCell<HashMap<Folder, Vec<usize>>>,
    by_album_title: OnceCell<HashMap<String, Vec<usize>>>,
    facts: RefCell<HashMap<usize, Rc<Facts>>>,
    file_names: RefCell<HashMap<Folder, Rc<HashSet<String>>>>,
    numbered_names: RefCell<HashMap<Folder, Rc<Vec<NumberedName>>>>,
    counted_parts: RefCell<HashMap<Folder, Rc<HashSet<Unmarked>>>>,
    volumes: RefCell<HashMap<String, Rc<Volume>>>,
}

/// The text and the numbers of a name without its marks of a copy.
type Unmarked = (String, Vec<String>);

/// The value kept for `key`, made the first time it is asked for.
fn kept<K: Hash + Eq + Clone, V>(
    cache: &RefCell<HashMap<K, Rc<V>>>,
    key: &K,
    make: impl FnOnce() -> V,
) -> Rc<V> {
    if let Some(value) = cache.borrow().get(key) {
        return Rc::clone(value);
    }
    let value = Rc::new(make());
    cache.borrow_mut().insert(key.clone(), Rc::clone(&value));
    value
}

impl<'a> ReleaseParts<'a> {
    /// `tracks`: the whole library, for what lies beside a file.
    pub fn new(tracks: &'a [Track]) -> ReleaseParts<'a> {
        ReleaseParts {
            tracks,
            by_id: OnceCell::new(),
            album_keys: OnceCell::new(),
            by_folder: OnceCell::new(),
            by_album_title: OnceCell::new(),
            facts: RefCell::default(),
            file_names: RefCell::default(),
            numbered_names: RefCell::default(),
            counted_parts: RefCell::default(),
            volumes: RefCell::default(),
        }
    }

    /// True when `a` and `b` are different parts:
    /// - their albums have one title and their disc and track numbers, both known, differ, and
    ///   either they lie together as one release or neither title holds the other. A song that has
    ///   another number on an edition kept elsewhere has its title there too, so it stays a copy;
    /// - their albums have one title and their own titles differ only in a number ("Part 1",
    ///   "Part 2"), wherever the files lie: a book kept as FLAC and as MP3 has every part twice,
    ///   and part 1 of one is no copy of part 2 of the other;
    /// - their albums are volumes of one series ([`Self::are_in_two_volumes`]) and their titles
    ///   are those of parts, not of songs;
    /// - without numbers to go by, they lie in one folder and their file names differ only in a
    ///   number that is not a copy mark ([`NumberedName`]), or in a "(1)" that counts parts there
    ///   ([`counted_parts`]).
    pub fn are_different(&self, a: &str, b: &str) -> bool {
        let (Some(left), Some(right)) = (self.facts_of(a), self.facts_of(b)) else {
            return false;
        };
        if left.album_title != right.album_title {
            return self.are_in_two_volumes(&left, &right);
        }
        let same_place = left.same_place_as(&right);
        if left.album_title.is_some() {
            if same_place == Some(false)
                && (left.lies_with(&right) || left.is_titled_apart_from(&right))
            {
                return true;
            }
            if self.differ_only_in_part(&left, &right, |f| f.title.as_ref()) {
                return true;
            }
        }
        same_place != Some(true)
            && left.folder == right.folder
            && ((self.differ_only_in_part(&left, &right, |f| f.file.as_ref())
                && !self.differ_only_in_bitrate(&left, &right))
                || self.differ_only_in_counted_part(&left, &right))
    }

    /// Whether the file names, in one folder, differ only in the "(1)" at their end, and it counts
    /// the parts of one work there.
    fn differ_only_in_counted_part(&self, left: &Facts, right: &Facts) -> bool {
        let (Some(left_name), Some(right_name)) = (&left.file, &right.file) else {
            return false;
        };
        let (Some(left_count), Some(right_count)) = (&left_name.counted, &right_name.counted)
        else {
            return false;
        };
        if left_count.trim_start_matches('0') == right_count.trim_start_matches('0')
            || left_name.text != right_name.text
            || left_name.numbers != right_name.numbers
        {
            return false;
        }
        kept(&self.counted_parts, &left.folder, || {
            counted_parts(&self.numbered_names_in(&left.folder))
        })
        .contains(&(left_name.text.clone(), left_name.numbers.clone()))
    }

    /// Whether the file names, in one folder, differ only in the bitrate they end in ("Song 128",
    /// "Song 320"). A book has a part 128 and a part 160 too, but then the folder holds parts
    /// whose numbers are no bitrates.
    fn differ_only_in_bitrate(&self, left: &Facts, right: &Facts) -> bool {
        let (Some(left_name), Some(right_name)) = (&left.file, &right.file) else {
            return false;
        };
        if !left_name.ends_in_bitrate
            || !right_name.ends_in_bitrate
            || left_name.differs_only_in_number_from(right_name, true)
        {
            return false;
        }
        !self
            .numbered_names_in(&left.folder)
            .iter()
            .any(|n| !n.ends_in_bitrate && n.differs_only_in_number_from(left_name, false))
    }

    /// Whether the album titles differ only in a number ("Book 1" and "Book 2") and the titles
    /// tell two parts: they have nothing in common or differ in a number, or both only count or
    /// repeat what their volume is called ([`Volume::counts_parts`]). One song on two numbered
    /// compilations has its own title on both and stays a copy.
    fn are_in_two_volumes(&self, left: &Facts, right: &Facts) -> bool {
        let (Some(left_volume), Some(right_volume)) = (self.volume_of(left), self.volume_of(right))
        else {
            return false;
        };
        left_volume
            .name
            .differs_only_in_number_from(&right_volume.name, false)
            && (left.is_titled_apart_from(right)
                || self.differ_only_in_part(left, right, |f| f.title.as_ref())
                || (left_volume.counts_parts(left) && right_volume.counts_parts(right)))
    }

    fn volume_of(&self, facts: &Facts) -> Option<Rc<Volume>> {
        let title = facts.album_title.as_ref()?;
        Some(kept(&self.volumes, title, || {
            let by_title = self.by_album_title.get_or_init(|| {
                let mut out: HashMap<String, Vec<usize>> = HashMap::new();
                for (i, track) in self.tracks.iter().enumerate() {
                    if let Some(title) = album_title_key(track) {
                        out.entry(title).or_default().push(i);
                    }
                }
                out
            });
            let of = by_title.get(title).map_or(&[][..], Vec::as_slice);
            Volume::new(title, of.iter().map(|&i| &*self.tracks[i]))
        }))
    }

    fn facts_of(&self, id: &str) -> Option<Rc<Facts>> {
        let by_id = self.by_id.get_or_init(|| {
            (self.tracks.iter().enumerate())
                .map(|(i, t)| (t.id.0.clone(), i))
                .collect()
        });
        let index = *by_id.get(id)?;
        Some(kept(&self.facts, &index, || {
            let keys = self.album_keys.get_or_init(|| album_keys(self.tracks));
            let track = &*self.tracks[index];
            Facts::new(track, keys.get(&track.id).cloned())
        }))
    }

    fn differ_only_in_part(
        &self,
        left: &Facts,
        right: &Facts,
        name: impl Fn(&Facts) -> Option<&NumberedName>,
    ) -> bool {
        let (Some(left_name), Some(right_name)) = (name(left), name(right)) else {
            return false;
        };
        if !left_name.differs_only_in_number_from(right_name, false) {
            return false;
        }
        // "song 2" and "song 3" beside "song" are what a file manager calls its copies.
        let copies = self.is_copy_of_neighbour(left, left_name)
            || self.is_copy_of_neighbour(right, right_name);
        !copies || left_name.differs_only_in_number_from(right_name, true)
    }

    fn is_copy_of_neighbour(&self, facts: &Facts, name: &NumberedName) -> bool {
        let Some(original) = &name.without_last_number else {
            return false;
        };
        kept(&self.file_names, &facts.folder, || {
            self.names_in(&facts.folder).map(kt::lowercase).collect()
        })
        .contains(original)
    }

    fn numbered_names_in(&self, folder: &Folder) -> Rc<Vec<NumberedName>> {
        kept(&self.numbered_names, folder, || {
            self.names_in(folder).map(NumberedName::new).collect()
        })
    }

    /// The file names in `folder`, their extensions left out.
    fn names_in<'s>(&'s self, folder: &Folder) -> impl Iterator<Item = &'s str> + 's {
        let by_folder = self.by_folder.get_or_init(|| {
            let mut out: HashMap<Folder, Vec<usize>> = HashMap::new();
            for (i, track) in self.tracks.iter().enumerate() {
                out.entry(Folder::of(track)).or_default().push(i);
            }
            out
        });
        (by_folder.get(folder).into_iter().flatten())
            .filter_map(|&i| self.tracks[i].file_name.as_deref().map(stem_of))
    }
}

/// One album title of a series, and what the titles of its tracks are like.
struct Volume {
    name: NumberedName,
    titles: HashSet<String>,
    places: usize,
    series: HashMap<String, Vec<NumberedName>>,
}

impl Volume {
    fn new<'t>(title: &str, tracks: impl Iterator<Item = &'t TrackDescriptor>) -> Volume {
        let mut titles = HashSet::new();
        let mut places = HashSet::new();
        for track in tracks {
            titles.extend(name_key(track.title.as_deref()));
            places.extend((track.track_number).map(|n| (track.disc_number.unwrap_or(1), n)));
        }
        let mut series: HashMap<String, Vec<NumberedName>> = HashMap::new();
        for title in &titles {
            let name = NumberedName::new(title);
            series.entry(name.text.clone()).or_default().push(name);
        }
        Volume {
            name: NumberedName::of_an_album(&with_numerals_as_digits(title)),
            titles,
            places: places.len(),
            series,
        }
    }

    /// Whether the title of `part`, a track of this volume, names no song: it has the track's own
    /// number in it, or others of the volume differ from it only in their number ("Chapter 3"), or
    /// the whole volume has one title, for more than one track or taken from the name of the
    /// series.
    fn counts_parts(&self, part: &Facts) -> bool {
        let Some(title) = &part.title else {
            return false;
        };
        if part.track_number.is_some_and(|n| title.holds(n)) {
            return true;
        }
        let mut alike = self.series.get(&title.text).into_iter().flatten();
        if alike.any(|t| t.differs_only_in_number_from(title, false)) {
            return true;
        }
        let series = self.name.without_last_number.as_ref();
        self.titles.len() == 1
            && (self.places > 1 || series.is_some_and(|s| self.titles.contains(s)))
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Folder {
    volume: String,
    path: String,
}

impl Folder {
    fn of(track: &TrackDescriptor) -> Folder {
        Folder {
            volume: track.storage_volume.clone().unwrap_or_default(),
            // Windows writes its folders with `\`.
            path: (track.folder_path.as_deref().unwrap_or_default())
                .replace('\\', "/")
                .trim_matches('/')
                .to_owned(),
        }
    }

    fn parent(&self) -> &str {
        kt::substring_before_last(&self.path, '/', "")
    }
}

fn stem_of(file_name: &str) -> &str {
    kt::substring_before_last(file_name, '.', file_name)
}

struct Facts {
    folder: Folder,
    folder_name: NumberedName,
    album: Option<String>,
    album_title: Option<String>,
    title: Option<NumberedName>,
    title_key: Option<String>,
    file: Option<NumberedName>,
    track_number: Option<i32>,
    disc_number: Option<i32>,
}

impl Facts {
    fn new(track: &TrackDescriptor, album: Option<String>) -> Facts {
        let folder = Folder::of(track);
        Facts {
            folder_name: NumberedName::new(kt::substring_after_last(&folder.path, '/')),
            folder,
            album,
            album_title: album_title_key(track),
            title: track.title.as_deref().map(NumberedName::new),
            title_key: name_key(track.title.as_deref()),
            file: (track.file_name.as_deref()).map(|n| NumberedName::new(stem_of(n))),
            track_number: track.track_number,
            disc_number: track.disc_number,
        }
    }

    /// Whether both have one track number on one disc; `None` when a number is not known. An
    /// unknown disc may be any.
    fn same_place_as(&self, other: &Facts) -> Option<bool> {
        Some(self.track_number? == other.track_number? && !self.states_another_disc_than(other))
    }

    fn states_another_disc_than(&self, other: &Facts) -> bool {
        matches!((self.disc_number, other.disc_number), (Some(a), Some(b)) if a != b)
    }

    /// Whether the two are one release for the album list and are kept as one: in one folder, or
    /// in two of its disc folders.
    fn lies_with(&self, other: &Facts) -> bool {
        self.album == other.album
            && (self.folder == other.folder
                || (self.folder.volume == other.folder.volume
                    && self.folder.parent() == other.folder.parent()
                    && (self.states_another_disc_than(other)
                        || (self.folder_name)
                            .differs_only_in_number_from(&other.folder_name, false))))
    }

    /// Whether both titles are known and neither holds the other, as "Song (Remastered)" holds
    /// "Song".
    fn is_titled_apart_from(&self, other: &Facts) -> bool {
        match (&self.title_key, &other.title_key) {
            (Some(a), Some(b)) => !a.contains(b.as_str()) && !b.contains(a.as_str()),
            _ => false,
        }
    }
}

/// A longer number is no part's: a date, an id.
const MAX_PART_DIGITS: usize = 4;
/// Stands for a number in the text; no name holds it.
const NUMBER: char = '\0';
const RATE_UNITS: [&str; 7] = ["k", "kb", "kbps", "kbit", "kbits", "khz", "bit"];
const BITRATES: [&str; 8] = ["64", "96", "128", "160", "192", "224", "256", "320"];
/// Before the count of the day's messages in a file WhatsApp saved ("AUD-20240101-WA0007").
const MESSAGE_COUNT: &str = "-wa";

/// So many files that differ only in their "(1)", with no original beside them, are parts: Windows
/// names files so when it renames several at once. Two are as likely copies of one that has gone.
const MIN_COUNTED_PARTS: usize = 3;

/// The names among `names`, those of one folder, whose "(1)", "(2)" count parts and not copies.
fn counted_parts(names: &[NumberedName]) -> HashSet<Unmarked> {
    let mut counts: HashMap<(&str, &[String]), Vec<Option<&str>>> = HashMap::new();
    for name in names {
        counts
            .entry((name.text.as_str(), name.numbers.as_slice()))
            .or_default()
            .push(name.counted.as_deref());
    }
    (counts.into_iter())
        .filter(|(_, counts)| count_parts(counts))
        .map(|((text, numbers), _)| (text.to_owned(), numbers.to_vec()))
        .collect()
}

/// Whether `counts`, the "(1)" of all files of one name (`None`: a file without), count parts. No
/// copy is called "(01)". Without such a one it takes [`MIN_COUNTED_PARTS`], not all of them
/// bitrates, and no original.
fn count_parts(counts: &[Option<&str>]) -> bool {
    let numbers: HashSet<&str> = counts.iter().flatten().copied().collect();
    numbers.iter().any(|n| n.starts_with('0'))
        || (!counts.contains(&None)
            && numbers.len() >= MIN_COUNTED_PARTS
            && numbers.iter().any(|n| !BITRATES.contains(n)))
}

/// A name as its text and the numbers in it, to tell "Part 001" from "Part 002". Marks of a copy
/// at its end are left out first: "song (1)", "song copy" and "song - Copy (2)" are all "song". A
/// number that is no part's stays text: a long one ([`MAX_PART_DIGITS`]), a bitrate ("320 kbps")
/// and a message count ([`MESSAGE_COUNT`]).
struct NumberedName {
    /// The name with every number in it replaced by [`NUMBER`].
    text: String,
    numbers: Vec<String>,
    /// The name without the number it ends in, `None` when it ends in none: the original's, where
    /// the number marks a copy.
    without_last_number: Option<String>,
    /// Whether the name ends in a number that is a usual bitrate, with no unit to say it is one.
    ends_in_bitrate: bool,
    /// The number of the "(1)" left out, as it is written: of a copy, or of a part
    /// ([`counted_parts`]). `None` for that of a "copy (2)" and for one too long for a part.
    counted: Option<String>,
}

impl NumberedName {
    /// Of a file or a track.
    fn new(name: &str) -> NumberedName {
        let name = kt::lowercase(name);
        let (plain, counted) = without_copy_marks(kt::trim(&name));
        NumberedName {
            counted: counted
                .filter(|n| n.len() <= MAX_PART_DIGITS)
                .map(str::to_owned),
            ..NumberedName::read(plain)
        }
    }

    /// Of an album, where "(1)" is a number like any other.
    fn of_an_album(name: &str) -> NumberedName {
        NumberedName::read(kt::trim(&kt::lowercase(name)))
    }

    fn read(plain: &str) -> NumberedName {
        let mut text = String::with_capacity(plain.len());
        let mut numbers = Vec::new();
        let mut rest = plain;
        while let Some(c) = rest.chars().next() {
            let digits = rest.len() - rest.trim_start_matches(is_digit).len();
            if digits == 0 {
                text.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let number = rest[..digits].trim_start_matches('0');
            rest = &rest[digits..];
            if number.len() > MAX_PART_DIGITS || is_rate(rest) || text.ends_with(MESSAGE_COUNT) {
                text.push_str(number);
            } else {
                text.push(NUMBER);
                numbers.push(number.to_owned());
            }
        }
        let without_last_number = (text.ends_with(NUMBER))
            .then(|| {
                plain
                    .trim_end_matches(is_digit)
                    .trim_end_matches(|c| !kt::is_letter_or_digit(c))
            })
            .filter(|original| !original.is_empty())
            .map(str::to_owned);
        let ends_in_bitrate = (numbers.last()).is_some_and(|n| BITRATES.contains(&n.as_str()))
            && !kt::substring_after_last(&text, NUMBER)
                .chars()
                .any(kt::is_letter_or_digit);
        NumberedName {
            text,
            numbers,
            without_last_number,
            ends_in_bitrate,
            counted: None,
        }
    }

    /// Whether the two are one text with other numbers in it; `except_last` leaves the last number
    /// of both out.
    fn differs_only_in_number_from(&self, other: &NumberedName, except_last: bool) -> bool {
        // One text has as many numbers.
        let compared = self.numbers.len().saturating_sub(usize::from(except_last));
        self.text == other.text && self.numbers[..compared] != other.numbers[..compared]
    }

    /// Whether `number` is one of the numbers in the name.
    fn holds(&self, number: i32) -> bool {
        let number = number.to_string();
        self.numbers.contains(&number)
    }
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// Whether what follows a number makes it a rate.
fn is_rate(after: &str) -> bool {
    let word = after.trim_start_matches(' ');
    let end = word.find(|c: char| !kt::is_letter(c)).unwrap_or(word.len());
    RATE_UNITS.contains(&&word[..end])
}

/// `name` without the "(1)", "copy" or "copy 2" at its end, and the number of the "(1)" nearest to
/// what is left; a name that is nothing but such a mark keeps it ("(1).mp3" and "(2).mp3" are two
/// parts). "Book (3) (1)" and "Book (3) - Copy" are copies of "Book (3)", so theirs is 3.
fn without_copy_marks(name: &str) -> (&str, Option<&str>) {
    let mut plain = name;
    let mut counted = None;
    while let Some((shorter, number)) =
        without_a_copy_mark(plain).filter(|(shorter, _)| !shorter.is_empty())
    {
        plain = shorter;
        counted = number;
    }
    (plain, counted)
}

/// `name` without the last such mark, and the number of a "(1)".
fn without_a_copy_mark(name: &str) -> Option<(&str, Option<&str>)> {
    let space = |c: char| c.is_ascii_whitespace();
    if let Some(open) = name.strip_suffix(')') {
        let before = open.trim_end_matches(is_digit);
        let number = &open[before.len()..];
        return (!number.is_empty())
            .then(|| before.strip_suffix('('))
            .flatten()
            .map(|n| (n.trim_end_matches(space), Some(number)));
    }
    let counted = name.trim_end_matches(is_digit);
    let word = match counted.len() < name.len() {
        true => counted.trim_end_matches(|c| space(c) || c == '_'),
        false => name,
    };
    let before = word.strip_suffix("copy")?;
    let original = before.trim_end_matches(|c| space(c) || c == '_' || c == '-');
    (original.len() < before.len()).then_some((original, None))
}

/// The words that number a volume, each list from one on.
const NUMERALS: [&[&str]; 3] = [
    &[
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
        "twelve",
    ],
    &[
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
        "tenth",
    ],
    &[
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv",
    ],
];

/// `title` in small letters with the words that number a volume in digits: "Book One" and "Book
/// II" as "book 1" and "book 2". Taking an ordinary word for a number ("I") costs nothing by
/// itself, as the titles decide.
fn with_numerals_as_digits(title: &str) -> String {
    let title = kt::lowercase(title);
    let mut out = String::with_capacity(title.len());
    let mut rest = title.as_str();
    while let Some(c) = rest.chars().next() {
        let end = (rest.find(|c: char| !kt::is_letter(c))).unwrap_or(rest.len());
        if end == 0 {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let (word, after) = rest.split_at(end);
        match NUMERALS
            .iter()
            .find_map(|l| l.iter().position(|n| *n == word))
        {
            Some(at) => out.push_str(&(at + 1).to_string()),
            None => out.push_str(word),
        }
        rest = after;
    }
    out
}

#[cfg(test)]
#[path = "parts_tests.rs"]
mod tests;
