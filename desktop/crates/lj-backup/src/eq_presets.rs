// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/CustomEqualizerPresets.kt (cleanName, indexOfName, merged, encode, decode,
// isEncoded) and app/TextInput.kt (hasVisibleText).

//! The equalizer curves the listener saved under names of their own, as a backup carries them.
//! A list keeps the order they were saved in, names are unique ignoring case, and it never holds
//! more than [`MAX_PRESETS`].

use lj_history::kotlin;

use crate::kt;

/// One saved curve: ten band levels in millibels and the bass strength.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomEqualizerPreset {
    pub name: String,
    pub levels: Vec<i32>,
    pub bass: i32,
}

impl CustomEqualizerPreset {
    pub fn new(name: impl Into<String>, levels: Vec<i32>, bass: i32) -> Self {
        CustomEqualizerPreset {
            name: name.into(),
            levels,
            bass,
        }
    }
}

pub const MAX_PRESETS: usize = 24;
pub const MAX_NAME_CHARS: usize = 32;
const BANDS: usize = 10;
const MIN_LEVEL: i32 = -1500;
const MAX_LEVEL: i32 = 1500;
const MAX_BASS: i32 = 1000;
const ENCODED_CHARS: &str = "0123456789abcdef:,.-";
const MAX_ENCODED_CHARS: usize = MAX_PRESETS * (MAX_NAME_CHARS * 8 + 2 + BANDS * 6 + 5);

/// `TextInput.kt`'s marks that draw nothing.
const INVISIBLE: &str = "\u{200B}\u{200C}\u{200D}\u{200E}\u{200F}\u{2060}\u{FEFF}\u{00AD}\u{115F}\u{1160}\u{3164}\u{2800}\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}";

fn has_visible_text(text: &str) -> bool {
    text.chars()
        .any(|c| !kt::is_whitespace(c) && !INVISIBLE.contains(c))
}

/// `cleanName`: no control characters, blanks folded to one space, trimmed, at most
/// [`MAX_NAME_CHARS`] UTF-16 units without cutting a character in two; empty when nothing
/// visible is left.
pub fn clean_name(name: &str) -> String {
    let mut folded = String::new();
    let mut blank = false;
    for c in name.chars() {
        if kt::is_whitespace(c) || kt::is_iso_control(c) {
            blank = true;
            continue;
        }
        if blank && !folded.is_empty() {
            folded.push(' ');
        }
        blank = false;
        folded.push(c);
    }
    let kept = if kt::len16(&folded) <= MAX_NAME_CHARS {
        folded
    } else {
        let mut cut = String::new();
        let mut units = 0;
        for c in folded.chars() {
            units += c.len_utf16();
            if units > MAX_NAME_CHARS {
                break;
            }
            cut.push(c);
        }
        kt::trim_end(&cut).to_owned()
    };
    if has_visible_text(&kept) {
        kept
    } else {
        String::new()
    }
}

/// `indexOfName`: the preset named `name`, ignoring case.
pub fn index_of_name(presets: &[CustomEqualizerPreset], name: &str) -> Option<usize> {
    let wanted = clean_name(name);
    presets
        .iter()
        .position(|p| kotlin::equals_ignore_case(&p.name, &wanted))
}

/// `merged`: the device keeps its own, and each name of the file it does not have is added at the
/// end while there is room.
pub fn merged(
    device: &[CustomEqualizerPreset],
    restored: &[CustomEqualizerPreset],
) -> Vec<CustomEqualizerPreset> {
    let mut out = device.to_vec();
    for preset in restored {
        if out.len() >= MAX_PRESETS {
            break;
        }
        if index_of_name(&out, &preset.name).is_none() {
            out.push(preset.clone());
        }
    }
    out
}

fn normal_levels(levels: &[i32]) -> Vec<i32> {
    (0..BANDS)
        .map(|i| {
            levels
                .get(i)
                .copied()
                .unwrap_or(0)
                .clamp(MIN_LEVEL, MAX_LEVEL)
        })
        .collect()
}

/// Unique names, clean values, at most [`MAX_PRESETS`].
fn normal(presets: &[CustomEqualizerPreset]) -> Vec<CustomEqualizerPreset> {
    let mut out: Vec<CustomEqualizerPreset> = Vec::new();
    for preset in presets {
        if out.len() >= MAX_PRESETS {
            break;
        }
        let name = clean_name(&preset.name);
        if name.is_empty() || index_of_name(&out, &name).is_some() {
            continue;
        }
        out.push(CustomEqualizerPreset {
            name,
            levels: normal_levels(&preset.levels),
            bass: preset.bass.clamp(0, MAX_BASS),
        });
    }
    out
}

/// `encode`: `name:levels:bass` entries, the name in hex, the levels joined by dots.
pub fn encode(presets: &[CustomEqualizerPreset]) -> String {
    normal(presets)
        .iter()
        .map(|p| {
            let levels: Vec<String> = p.levels.iter().map(i32::to_string).collect();
            format!("{}:{}:{}", kt::hex(&p.name), levels.join("."), p.bass)
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `decode`: a damaged entry is left out alone.
pub fn decode(value: &str) -> Vec<CustomEqualizerPreset> {
    if value.is_empty() {
        return Vec::new();
    }
    let read: Vec<CustomEqualizerPreset> = value
        .split(',')
        .filter_map(|entry| {
            let fields: Vec<&str> = entry.split(':').collect();
            if fields.len() != 3 {
                return None;
            }
            let name = kt::payload_hex_decode(fields[0]).map(|n| clean_name(&n))?;
            if name.is_empty() {
                return None;
            }
            let levels = fields[1]
                .split('.')
                .map(kt::to_int)
                .collect::<Option<Vec<i32>>>()?;
            if levels.len() != BANDS || levels.iter().any(|l| !(MIN_LEVEL..=MAX_LEVEL).contains(l))
            {
                return None;
            }
            let bass = kt::to_int(fields[2]).filter(|b| (0..=MAX_BASS).contains(b))?;
            Some(CustomEqualizerPreset { name, levels, bass })
        })
        .collect();
    normal(&read)
}

/// `isEncoded`: only the characters `encode` writes, and short enough for any list it writes.
pub fn is_encoded(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_ENCODED_CHARS
        && text.chars().all(|c| ENCODED_CHARS.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_as_the_sound_page_cleans_them() {
        assert_eq!(clean_name("  IEM\t\u{0007} one  "), "IEM one");
        assert_eq!(clean_name("\u{200B}\u{200E}"), "");
        let long = "a".repeat(31) + "\u{1F3A7}";
        assert_eq!(clean_name(&long), "a".repeat(31));
        assert_eq!(clean_name(&("a".repeat(31) + " b")), "a".repeat(31));
    }

    #[test]
    fn presets_round_trip_and_merge_by_name() {
        let iem = CustomEqualizerPreset::new(
            "IEM; \"Moondrop\" = 1",
            vec![-300, -200, 0, 0, 100, 200, 300, 0, -100, -1500],
            250,
        );
        let buds = CustomEqualizerPreset::new("Наушники", (0..10).map(|i| 100 * i).collect(), 0);
        let text = encode(&[iem.clone(), buds.clone()]);
        assert!(is_encoded(&text));
        assert_eq!(decode(&text), vec![iem.clone(), buds.clone()]);
        let old = CustomEqualizerPreset::new("Old", vec![0; 10], 0);
        let own = CustomEqualizerPreset::new("НАУШНИКИ", vec![-100; 10], 0);
        assert_eq!(
            merged(&[old.clone(), own.clone()], &[iem.clone(), buds]),
            vec![old, own, iem]
        );
    }
}
