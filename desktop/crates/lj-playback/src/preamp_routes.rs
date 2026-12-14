// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `EqualizerPreampRoutes.kt`: the stable key of each audio output and the output levels
//! ("pre-amp") kept per output, with their stored (v1) and backup (portable) text forms, and
//! [`PreampRouteTable`], the table one platform persists through injected `load` / `save`.
//!
//! Keys tell unnamed wired headphones from unnamed USB DACs while grouping named dongles and
//! Bluetooth headsets by their normalized product name, so unplugging an amplified USB dongle
//! restores the speaker's level and plugging it back restores its attenuation. Entries are kept in
//! order of last use; a route set back to 0 dB stays recorded, so it is not taken for a device
//! never met. A level is either set by hand or inherited (a device met for the first time that
//! started at another device's level); only levels set by hand are handed on to a new device.
//!
//! Kotlin strings are UTF-16 and may hold half a surrogate pair; Rust strings cannot, so the
//! Kotlin code that guards against one (the round trip through bytes in `keyFor`) has nothing to
//! do here. "Code points" are Rust `char`s.

use std::collections::{HashMap, HashSet};

use crate::equalizer::EqualizerOutputKind;
use crate::software_equalizer::SoftwareEqualizerSettings;

/// Output levels in millibels by route key, least recently used first (Kotlin's
/// `LinkedHashMap<String, Int>`). Equality ignores the order, as Kotlin's `Map.equals` does;
/// compare [`keys`](Self::keys) where the order matters.
#[derive(Clone, Debug, Default)]
pub struct RouteLevels {
    entries: Vec<(String, i32)>,
}

impl RouteLevels {
    pub fn new() -> Self {
        RouteLevels::default()
    }

    /// Kotlin's `linkedMapOf(...)` / `mapOf(...)`: a key given twice keeps its first place and
    /// its last value.
    pub fn from_pairs<K: Into<String>>(pairs: impl IntoIterator<Item = (K, i32)>) -> Self {
        let mut levels = RouteLevels::new();
        for (key, value) in pairs {
            levels.insert(key.into(), value);
        }
        levels
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<i32> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    /// Keys, least recently used first.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    /// The most recently used key.
    pub fn last_key(&self) -> Option<&str> {
        self.entries.last().map(|(k, _)| k.as_str())
    }

    /// Entries, least recently used first.
    pub fn iter(&self) -> impl Iterator<Item = (&str, i32)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), *v))
    }

    /// Kotlin's `put`: a new key goes last, a known one keeps its place.
    pub fn insert(&mut self, key: String, value: i32) {
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<i32> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(index).1)
    }

    fn same_order(&self, other: &RouteLevels) -> bool {
        self.keys().eq(other.keys())
    }
}

impl PartialEq for RouteLevels {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl Eq for RouteLevels {}

/// A stored table as it could be read. `damaged`: at least one line was not understood (cut off,
/// or written by a later version), so levels may be missing; `lowest_seen` is then the lowest
/// level any line held, understood or not, or `None` when no line gave one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub levels: RouteLevels,
    pub inherited: HashSet<String>,
    pub damaged: bool,
    pub lowest_seen: Option<i32>,
}

/// The key and level rules (Kotlin `object EqualizerPreampRoutes`).
pub struct EqualizerPreampRoutes;

const VERSION: &str = "v1";
const INHERITED_MARK: &str = "i";
/// The blanks a name is cleaned of, written out: what "\s" matches is up to each platform's
/// pattern engine, and a key must come out the same on each of them.
const ASCII_BLANKS: &str = " \t\n\u{000B}\u{000C}\r";
const HEADPHONE_PREFIXES: [&str; 2] = ["usb", "wired"];
const HEX: &[u8; 16] = b"0123456789abcdef";
/// The longest key, in hex digits, that is read back. Twice what the longest name needs.
const MAX_KEY_HEX: usize = 1024;
/// Beyond any real table's line (64 keys of 1024 digits and their levels).
const MAX_PORTABLE_CHARS: usize = EqualizerPreampRoutes::MAX_STORED_ROUTES * (MAX_KEY_HEX + 8);

impl EqualizerPreampRoutes {
    pub const DEFAULT_KEY: &'static str = "default";
    /// Not an output: the level every output without one of its own starts at, kept after a
    /// stored table could not be read in full. What the lost entries held is unknown, so nothing
    /// met again may start louder than this.
    pub const QUIET_FLOOR_KEY: &'static str = "floor";
    pub const MAX_STORED_ROUTES: usize = 64;
    /// Long enough for any real product name; bounded so a stored key always decodes again.
    pub const MAX_NAME_CODE_POINTS: usize = 64;

    /// The first part of every stored key. Written out, never derived from the kind's name:
    /// renaming a kind in code must not orphan every level saved under it.
    pub fn prefix_of(kind: EqualizerOutputKind) -> &'static str {
        match kind {
            EqualizerOutputKind::Speaker => "speaker",
            EqualizerOutputKind::Wired => "wired",
            EqualizerOutputKind::Usb => "usb",
            EqualizerOutputKind::Bluetooth => "bluetooth",
            // Not DEFAULT_KEY: that is "nothing could be read", and an unnamed dock is a device.
            EqualizerOutputKind::Other => "other",
        }
    }

    pub fn key_for(kind: Option<EqualizerOutputKind>, name: Option<&str>) -> String {
        let Some(kind) = kind else {
            return Self::DEFAULT_KEY.to_string();
        };
        let prefix = Self::prefix_of(kind);
        if kind == EqualizerOutputKind::Speaker {
            return prefix.to_string();
        }
        let normalized = name
            .map(|n| collapse_blanks(n.trim_matches(kotlin_is_whitespace)).to_lowercase())
            .filter(|n| !n.is_empty());
        match normalized {
            Some(normalized) => format!(
                "{prefix}:{}",
                take_code_points(&normalized, Self::MAX_NAME_CODE_POINTS)
            ),
            None => prefix.to_string(),
        }
    }

    /// The key to switch to when the output is now `kind`/`name`, or `None` to stay: unchanged,
    /// or no output at all (a moment between two devices, or nothing could be read), which keeps
    /// the level in use rather than guessing.
    pub fn switch_to(
        current_key: &str,
        kind: Option<EqualizerOutputKind>,
        name: Option<&str>,
    ) -> Option<String> {
        kind?;
        Some(Self::key_for(kind, name)).filter(|key| key != current_key)
    }

    pub fn sanitize(millibels: i32) -> i32 {
        millibels.clamp(
            SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS,
            SoftwareEqualizerSettings::MAX_PREAMP_MILLIBELS,
        )
    }

    /// The level for `key`, and whether it is not the output's own.
    ///
    /// A USB DAC or wired headphones met for the first time start at the lowest level set by
    /// hand for any USB DAC or wired headphones, when that is an attenuation: the same sensitive
    /// IEMs on a second dongle, or on the phone's jack, must not start 18 dB louder. Never louder
    /// than 0 dB. Bluetooth and other outputs start at their own level or 0 dB. `inherited` names
    /// stored levels that were themselves inherited: kept for their output, never handed on. After
    /// a damaged table ([`QUIET_FLOOR_KEY`](Self::QUIET_FLOOR_KEY)) no output but the speaker
    /// starts above the floor.
    pub fn resolve(
        routes: &RouteLevels,
        kind: Option<EqualizerOutputKind>,
        key: &str,
        inherited: &HashSet<String>,
    ) -> (i32, bool) {
        if key != Self::QUIET_FLOOR_KEY {
            if let Some(level) = routes.get(key) {
                return (Self::sanitize(level), false);
            }
        }
        let floor = if kind == Some(EqualizerOutputKind::Speaker) {
            0
        } else {
            routes
                .get(Self::QUIET_FLOOR_KEY)
                .map(Self::sanitize)
                .unwrap_or(0)
        };
        let handed_on =
            if kind == Some(EqualizerOutputKind::Usb) || kind == Some(EqualizerOutputKind::Wired) {
                routes
                    .iter()
                    .filter(|(k, _)| {
                        !inherited.contains(*k) && HEADPHONE_PREFIXES.contains(&kind_prefix(k))
                    })
                    .map(|(_, v)| Self::sanitize(v))
                    .min()
                    .unwrap_or(0)
            } else {
                0
            };
        let level = floor.min(handed_on).min(0);
        (level, level < 0)
    }

    /// An attenuation set before any route could be named ([`DEFAULT_KEY`](Self::DEFAULT_KEY)),
    /// when `key` is the output it moves to: the first real non-speaker output without a level
    /// of its own. `None` otherwise.
    pub fn pending_default(
        routes: &RouteLevels,
        kind: Option<EqualizerOutputKind>,
        key: &str,
    ) -> Option<i32> {
        if key != Self::DEFAULT_KEY
            && routes.get(key).is_none()
            && kind != Some(EqualizerOutputKind::Speaker)
        {
            routes
                .get(Self::DEFAULT_KEY)
                .map(Self::sanitize)
                .filter(|level| *level < 0)
        } else {
            None
        }
    }

    /// The level `key` plays at when it is used next: [`resolve`](Self::resolve), and the
    /// pending [`DEFAULT_KEY`](Self::DEFAULT_KEY) level when lower.
    pub fn start_level(
        routes: &RouteLevels,
        kind: Option<EqualizerOutputKind>,
        key: &str,
        inherited: &HashSet<String>,
    ) -> i32 {
        let resolved = Self::resolve(routes, kind, key, inherited).0;
        match Self::pending_default(routes, kind, key) {
            Some(pending) => resolved.min(pending),
            None => resolved,
        }
    }

    /// `key` set to `millibels` (0 included) and made the most recently used; the oldest beyond
    /// the cap go, except the entries eviction keeps. `inherited` names the inherited levels of
    /// the result, `key` among them or not.
    pub fn updated(
        routes: &RouteLevels,
        key: &str,
        millibels: i32,
        inherited: &HashSet<String>,
    ) -> RouteLevels {
        let mut result = RouteLevels {
            entries: Vec::with_capacity(routes.len() + 1),
        };
        for (existing_key, existing_value) in routes.iter() {
            if existing_key != key && !existing_key.is_empty() {
                result.insert(existing_key.to_string(), Self::sanitize(existing_value));
            }
        }
        if !key.is_empty() {
            result.insert(key.to_string(), Self::sanitize(millibels));
        }
        evict(&mut result, inherited);
        result
    }

    /// `key` made the most recently used, when it is stored; otherwise `routes` unchanged.
    pub fn touched(routes: &RouteLevels, key: &str, inherited: &HashSet<String>) -> RouteLevels {
        match touch_needed(routes, key) {
            Some(value) => Self::updated(routes, key, value, inherited),
            None => routes.clone(),
        }
    }

    /// The stored (v1) form: one line per level, `v1|<hex of the key>|<level>[|i]`.
    pub fn encode(routes: &RouteLevels, inherited: &HashSet<String>) -> String {
        let mut entries = RouteLevels::new();
        for (key, value) in routes.iter() {
            if !key.is_empty() {
                entries.insert(key.to_string(), value);
            }
        }
        evict(&mut entries, inherited);
        let mut out = String::new();
        let mut first = true;
        for (key, raw_value) in entries.iter() {
            let hex = encode_hex(key);
            // Never a line this build would then read as damage. No key made here is that long.
            if hex.len() > MAX_KEY_HEX {
                continue;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(VERSION);
            out.push('|');
            out.push_str(&hex);
            out.push('|');
            out.push_str(&Self::sanitize(raw_value).to_string());
            if inherited.contains(key) {
                out.push('|');
                out.push_str(INHERITED_MARK);
            }
        }
        out
    }

    pub fn decode(payload: Option<&str>) -> RouteLevels {
        Self::decode_checked(payload).levels
    }

    pub fn decode_checked(payload: Option<&str>) -> Decoded {
        let mut result = RouteLevels::new();
        let mut inherited = HashSet::new();
        let payload = match payload {
            Some(p) if !p.is_empty() => p,
            _ => {
                return Decoded {
                    levels: result,
                    inherited,
                    damaged: false,
                    lowest_seen: None,
                }
            }
        };
        let mut damaged = false;
        let mut lowest: Option<i32> = None;
        for line in kotlin_lines(payload) {
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('|').collect();
            // Whatever else the line is, a level in its place still says how quiet something was.
            let value = parts
                .get(2)
                .and_then(|p| kotlin_to_int_or_null(p))
                .map(Self::sanitize);
            if let Some(value) = value {
                lowest = Some(lowest.unwrap_or(value).min(value));
            }
            let key = parts
                .get(1)
                .and_then(|p| decode_hex(p))
                .filter(|k| !k.is_empty());
            let mark = parts.get(3).copied();
            let (Some(key), Some(value)) = (key, value) else {
                damaged = true;
                // A line that lost its level could have held any: the lines that kept theirs say
                // nothing about it.
                if value.is_none() {
                    lowest = Some(SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS);
                }
                continue;
            };
            if parts[0] != VERSION
                || !(3..=4).contains(&parts.len())
                || mark.is_some_and(|m| m != INHERITED_MARK)
            {
                damaged = true;
                continue;
            }
            result.remove(&key);
            result.insert(key.clone(), value);
            if mark.is_some() {
                inherited.insert(key);
            } else {
                inherited.remove(&key);
            }
        }
        evict(&mut result, &inherited);
        inherited.retain(|k| result.contains_key(k));
        Decoded {
            levels: result,
            inherited,
            damaged,
            lowest_seen: lowest,
        }
    }

    /// The levels set by hand as one line of hex digits, colons, commas and minus signs, for a
    /// backup: no character of it can end a field or a key list. Inherited levels stay behind,
    /// and so does the floor of a damaged table: it says what this install lost, nothing about
    /// the outputs of the device a backup is restored on.
    pub fn encode_portable(routes: &RouteLevels, inherited: &HashSet<String>) -> String {
        routes
            .iter()
            .filter(|(k, _)| {
                !k.is_empty() && !inherited.contains(*k) && *k != Self::QUIET_FLOOR_KEY
            })
            .map(|(k, v)| format!("{}:{}", encode_hex(k), Self::sanitize(v)))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// What [`encode_portable`](Self::encode_portable) wrote. A pair that does not read is
    /// skipped (a backup from a later build may hold one), and so is a key that names no output
    /// of a known kind or visibly is not one [`key_for`](Self::key_for) makes: a backup is a file
    /// anyone can write. [`DEFAULT_KEY`](Self::DEFAULT_KEY) comes in. Of more pairs than the
    /// table holds, the last ones count; a key named twice takes the lower level and the later
    /// place.
    pub fn decode_portable(encoded: Option<&str>) -> RouteLevels {
        let mut result = RouteLevels::new();
        let encoded = match encoded {
            Some(e) if !e.is_empty() => e,
            _ => return result,
        };
        if encoded.encode_utf16().count() > MAX_PORTABLE_CHARS {
            return result;
        }
        for pair in encoded.split(',') {
            let parts: Vec<&str> = pair.split(':').collect();
            if parts.len() != 2 {
                continue;
            }
            let Some(key) = decode_hex(parts[0]).filter(|k| !k.is_empty()) else {
                continue;
            };
            if key != Self::DEFAULT_KEY && !is_output_key(&key, parts[0]) {
                continue;
            }
            let Some(value) = kotlin_to_int_or_null(parts[1])
                .filter(|v| *v <= 0)
                .map(Self::sanitize)
            else {
                continue;
            };
            let level = result.get(&key).unwrap_or(value).min(value);
            // Named again: as recently used as its last mention.
            result.remove(&key);
            result.insert(key, level);
        }
        let too_many = result.len().saturating_sub(Self::MAX_STORED_ROUTES);
        if too_many > 0 {
            result.entries.drain(..too_many);
        }
        result
    }

    /// `restored` folded into `routes`: per output the lower of the two levels, so a restore can
    /// lower a level but never raise one. Outputs only the backup knows come in as the least
    /// recently used, no louder than they would have started here without the backup, and only
    /// into the room that is left: a restore never pushes out a level of this device. Returns the
    /// levels and which of them are still inherited.
    pub fn merged_lowest(
        routes: &RouteLevels,
        inherited: &HashSet<String>,
        restored: &RouteLevels,
    ) -> (RouteLevels, HashSet<String>) {
        let mut result = RouteLevels {
            entries: Vec::with_capacity(routes.len() + restored.len()),
        };
        let mut still_inherited = inherited.clone();
        let room = Self::MAX_STORED_ROUTES.saturating_sub(routes.len());
        // Of more than fit, the ones the backup used last.
        let incoming: Vec<(&str, i32)> = restored
            .iter()
            .filter(|(k, _)| {
                !k.is_empty() && *k != Self::QUIET_FLOOR_KEY && !routes.contains_key(k)
            })
            .collect();
        let skip = incoming.len().saturating_sub(room);
        for &(key, value) in &incoming[skip..] {
            let from_backup = Self::sanitize(value);
            let kind = kind_of_key(key);
            let starts_here_at = Self::start_level(routes, kind, key, inherited);
            result.insert(key.to_string(), from_backup.min(starts_here_at));
            // A lower level nobody set by hand (inherited, or a floor) is kept for the output and
            // never handed on. The level set by hand for the first output to come is set by hand
            // here too; where the output starts lower still, from another output's level, it
            // keeps that as not its own and the hand-set level goes on waiting.
            let pending = Self::pending_default(routes, kind, key)
                .filter(|_| !inherited.contains(Self::DEFAULT_KEY))
                .unwrap_or(0);
            let set_by_hand = from_backup.min(pending);
            if starts_here_at < set_by_hand {
                still_inherited.insert(key.to_string());
            }
        }
        for (key, value) in routes.iter() {
            let own = Self::sanitize(value);
            match restored.get(key).map(Self::sanitize) {
                Some(other) if other <= own => {
                    // The backup's level was set by hand and is the one in force now.
                    result.insert(key.to_string(), other);
                    still_inherited.remove(key);
                }
                _ => result.insert(key.to_string(), own),
            }
        }
        evict(&mut result, &still_inherited);
        still_inherited.retain(|k| result.contains_key(k));
        (result, still_inherited)
    }
}

/// The value of `key` when touching it changes the table (stored, and not already the most
/// recent).
fn touch_needed(routes: &RouteLevels, key: &str) -> Option<i32> {
    let value = routes.get(key)?;
    if routes.last_key() == Some(key) {
        return None;
    }
    Some(value)
}

/// Drops the least recently used entries beyond `MAX_STORED_ROUTES`. Never the floor, and never
/// the lowest level set by hand of each kind: that one is what a new device of the kind starts
/// from, and losing it to sixty-four louder outputs used since would start the next sensitive
/// pair at 0 dB.
fn evict(routes: &mut RouteLevels, inherited: &HashSet<String>) {
    if routes.len() <= EqualizerPreampRoutes::MAX_STORED_ROUTES {
        return;
    }
    let mut kept: HashSet<String> = HashSet::new();
    kept.insert(EqualizerPreampRoutes::QUIET_FLOOR_KEY.to_string());
    let mut lowest: HashMap<&str, (&str, i32)> = HashMap::new();
    for (key, value) in routes.iter() {
        if inherited.contains(key) || key == EqualizerPreampRoutes::QUIET_FLOOR_KEY {
            continue;
        }
        let kind = kind_prefix(key);
        // On a tie the later, more recently used entry.
        match lowest.get(kind) {
            Some((_, held)) if value > *held => {}
            _ => {
                lowest.insert(kind, (key, value));
            }
        }
    }
    kept.extend(lowest.values().map(|(k, _)| k.to_string()));
    let mut excess = routes.len() - EqualizerPreampRoutes::MAX_STORED_ROUTES;
    routes.entries.retain(|(key, _)| {
        if excess > 0 && !kept.contains(key) {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

/// The part of a stored key that names its kind: "usb" of "usb:cx31993".
fn kind_prefix(key: &str) -> &str {
    key.split_once(':').map_or(key, |(prefix, _)| prefix)
}

/// The kind a stored key was written for, or `None` when its first part names none.
fn kind_of_key(key: &str) -> Option<EqualizerOutputKind> {
    let prefix = kind_prefix(key);
    EqualizerOutputKind::ENTRIES
        .into_iter()
        .find(|kind| EqualizerPreampRoutes::prefix_of(*kind) == prefix)
}

/// Whether `key`, read from `hex`, has the shape of a key `key_for` makes: a known kind, alone or
/// with a name (the speaker has none) of at most 64 code points, written as `key_for` writes one
/// (no capital A to Z, no blank at the start, blanks only as single spaces, one at the end only
/// where the name was cut at full length), and text that goes to bytes and back unchanged.
fn is_output_key(key: &str, hex: &str) -> bool {
    let Some(kind) = kind_of_key(key) else {
        return false;
    };
    if !encode_hex(key).eq_ignore_ascii_case(hex) {
        return false;
    }
    let prefix = EqualizerPreampRoutes::prefix_of(kind);
    if key == prefix {
        return true;
    }
    if kind == EqualizerOutputKind::Speaker {
        return false;
    }
    let name = &key[prefix.len() + 1..];
    let code_points = name.chars().count();
    if name.is_empty() || code_points > EqualizerPreampRoutes::MAX_NAME_CODE_POINTS {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_ascii_uppercase() || (c != ' ' && ASCII_BLANKS.contains(c)))
        || name.contains("  ")
    {
        return false;
    }
    if name.chars().next().is_some_and(kotlin_is_whitespace) {
        return false;
    }
    !name.chars().next_back().is_some_and(kotlin_is_whitespace)
        || code_points == EqualizerPreampRoutes::MAX_NAME_CODE_POINTS
}

/// Kotlin's `Char.isWhitespace()` on the JVM: `Character.isWhitespace || Character.isSpaceChar`
/// (Unicode space separators, including the no-break ones, line and paragraph separators, the
/// ASCII blanks and U+001C..U+001F). Not Rust's `char::is_whitespace`, which differs on U+0085
/// and U+001C..U+001F.
fn kotlin_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000B}'
            | '\u{000C}'
            | '\r'
            | '\u{001C}'..='\u{001F}'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Every run of the ASCII blanks becomes one space (the Kotlin `Regex("[ \t\n\u000B\f\r]+")`).
fn collapse_blanks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if ASCII_BLANKS.contains(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// At most `count` code points.
fn take_code_points(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

/// Kotlin's `lineSequence()`: lines split at "\r\n", "\n" or "\r".
fn kotlin_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let current = rest?;
        match current.find(['\r', '\n']) {
            Some(index) => {
                let line = &current[..index];
                let skip = if current[index..].starts_with("\r\n") {
                    2
                } else {
                    1
                };
                rest = Some(&current[index + skip..]);
                Some(line)
            }
            None => {
                rest = None;
                Some(current)
            }
        }
    })
}

/// Kotlin's `String.toIntOrNull()` for ASCII digits with an optional sign. (On the JVM Kotlin
/// also takes other Unicode decimal digits; no table writes them.)
fn kotlin_to_int_or_null(text: &str) -> Option<i32> {
    if !text
        .bytes()
        .enumerate()
        .all(|(i, b)| b.is_ascii_digit() || (i == 0 && (b == b'-' || b == b'+')))
    {
        return None;
    }
    text.parse().ok()
}

fn encode_hex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for &byte in text.as_bytes() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// The text of a hex key; invalid UTF-8 is replaced (U+FFFD), as Kotlin's `decodeToString`.
fn decode_hex(hex: &str) -> Option<String> {
    let digits = hex.as_bytes();
    if digits.is_empty() || !digits.len().is_multiple_of(2) || digits.len() > MAX_KEY_HEX {
        return None;
    }
    let mut bytes = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_chunks::<2>().0 {
        let hi = hex_digit(pair[0])?;
        let lo = hex_digit(pair[1])?;
        bytes.push((hi << 4) | lo);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// The per-route levels of one platform, persisted through `load` / `save`.
///
/// Not thread-safe: the owner calls it under its own confinement. (The Kotlin keeps the
/// published table in a `@Volatile` field so another thread may read a snapshot; here a reader
/// on another thread goes through the owner's lock.)
pub struct PreampRouteTable<L, S>
where
    L: FnMut() -> Option<String>,
    S: FnMut(&str),
{
    load: L,
    save: S,
    /// The levels, most recently used last.
    levels: RouteLevels,
    /// Which of them were inherited.
    inherited: HashSet<String>,
    /// Whether a table has been read or written: only then is there a last good one to keep.
    known: bool,
}

impl<L, S> PreampRouteTable<L, S>
where
    L: FnMut() -> Option<String>,
    S: FnMut(&str),
{
    /// Reads the stored table at once ([`reload`](Self::reload)).
    pub fn new(load: L, save: S) -> Self {
        let mut table = PreampRouteTable {
            load,
            save,
            levels: RouteLevels::new(),
            inherited: HashSet::new(),
            known: false,
        };
        table.reload();
        table
    }

    /// Reads the stored table again. One that cannot be read in full never becomes "no level
    /// saved" (0 dB for every output): the table in memory stays when there is one; at a cold
    /// start the lines that read are taken and every other output is held to the lowest level
    /// the payload shows (the quiet floor), or to the quietest setting when it shows none.
    pub fn reload(&mut self) {
        let payload = (self.load)();
        let decoded = EqualizerPreampRoutes::decode_checked(payload.as_deref());
        if !decoded.damaged {
            self.levels = decoded.levels;
            self.inherited = decoded.inherited;
            self.known = true;
            return;
        }
        if self.known {
            return;
        }
        let floor = decoded
            .lowest_seen
            .unwrap_or(SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS)
            .min(
                decoded
                    .levels
                    .get(EqualizerPreampRoutes::QUIET_FLOOR_KEY)
                    .unwrap_or(0),
            );
        let mut levels = RouteLevels {
            entries: Vec::with_capacity(decoded.levels.len() + 1),
        };
        // First, so it is never the most recently used entry; eviction passes over it by name.
        levels.insert(EqualizerPreampRoutes::QUIET_FLOOR_KEY.to_string(), floor);
        for (key, value) in decoded.levels.iter() {
            if key != EqualizerPreampRoutes::QUIET_FLOOR_KEY {
                levels.insert(key.to_string(), value);
            }
        }
        self.levels = levels;
        self.inherited = decoded.inherited;
        self.known = true;
    }

    /// All stored levels, most recently used last.
    pub fn snapshot(&self) -> &RouteLevels {
        &self.levels
    }

    /// The level `key` would play at: what [`enter`](Self::enter) would give it, without
    /// recording anything.
    pub fn level_for(&self, kind: Option<EqualizerOutputKind>, key: &str) -> i32 {
        EqualizerPreampRoutes::start_level(&self.levels, kind, key, &self.inherited)
    }

    /// Whether `key`'s stored level was inherited rather than set by hand.
    pub fn is_inherited(&self, key: &str) -> bool {
        self.inherited.contains(key)
    }

    /// The level of the route now in use. Records the use, and an inherited level as inherited,
    /// so both are kept.
    pub fn enter(&mut self, kind: Option<EqualizerOutputKind>, key: &str) -> i32 {
        let routes = &self.levels;
        // An attenuation set before any route could be named moves to the first real non-speaker
        // output once, instead of snapping back to 0 dB when the audio session starts on Play.
        let pending_default = EqualizerPreampRoutes::pending_default(routes, kind, key);
        let (resolved, inherited) =
            EqualizerPreampRoutes::resolve(routes, kind, key, &self.inherited);
        if let Some(pending_default) = pending_default {
            // The listener set this level by hand, for whatever output would come first: it is
            // this output's own, also where the output would have started lower still from
            // another hand-set level, so the outputs after it start no louder than asked. A level
            // nobody set moves on as not its own: the floor recorded while no output could be
            // named, and the floor of a damaged table where the output starts at it, below the
            // level the listener set.
            let level = resolved.min(pending_default);
            let mut without_default = routes.clone();
            without_default.remove(EqualizerPreampRoutes::DEFAULT_KEY);
            let floor = routes
                .get(EqualizerPreampRoutes::QUIET_FLOOR_KEY)
                .map(EqualizerPreampRoutes::sanitize)
                .unwrap_or(0);
            let own = !self.inherited.contains(EqualizerPreampRoutes::DEFAULT_KEY)
                && (pending_default <= floor || level < floor);
            let mut marks = self.inherited.clone();
            if own {
                marks.remove(key);
            } else {
                marks.insert(key.to_string());
            }
            let next = EqualizerPreampRoutes::updated(&without_default, key, level, &marks);
            self.write(next, marks);
            return level;
        }
        if inherited {
            let mut marked = self.inherited.clone();
            marked.insert(key.to_string());
            let next = EqualizerPreampRoutes::updated(routes, key, resolved, &marked);
            self.write(next, marked);
        } else if let Some(value) = touch_needed(routes, key) {
            let next = EqualizerPreampRoutes::updated(routes, key, value, &self.inherited);
            let marks = self.inherited.clone();
            self.write(next, marks);
        }
        resolved
    }

    /// Sets `key`'s level by hand; returns it clamped. Writes only when something changed.
    pub fn set(&mut self, key: &str, millibels: i32) -> i32 {
        let level = EqualizerPreampRoutes::sanitize(millibels);
        if self.levels.get(key) == Some(level)
            && self.levels.last_key() == Some(key)
            && !self.inherited.contains(key)
        {
            return level;
        }
        let mut hand_set = self.inherited.clone();
        hand_set.remove(key);
        let next = EqualizerPreampRoutes::updated(&self.levels, key, level, &hand_set);
        self.write(next, hand_set);
        level
    }

    /// The levels set by hand, for a backup; `None` when there is none.
    pub fn export_hand_set(&self) -> Option<String> {
        Some(EqualizerPreampRoutes::encode_portable(
            &self.levels,
            &self.inherited,
        ))
        .filter(|text| !text.is_empty())
    }

    /// Folds a backup's levels in, never raising one.
    pub fn merge_lowest(&mut self, encoded: Option<&str>) {
        let restored = EqualizerPreampRoutes::decode_portable(encoded);
        if restored.is_empty() {
            return;
        }
        let (levels, inherited) =
            EqualizerPreampRoutes::merged_lowest(&self.levels, &self.inherited, &restored);
        if levels != self.levels || !levels.same_order(&self.levels) || inherited != self.inherited
        {
            self.write(levels, inherited);
        }
    }

    fn write(&mut self, next: RouteLevels, inherited: HashSet<String>) {
        let kept: HashSet<String> = inherited
            .into_iter()
            .filter(|k| next.contains_key(k))
            .collect();
        let encoded = EqualizerPreampRoutes::encode(&next, &kept);
        self.levels = next;
        self.inherited = kept;
        self.known = true;
        (self.save)(&encoded);
    }
}

#[cfg(test)]
mod tests;
