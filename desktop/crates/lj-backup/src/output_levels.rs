// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The hand-set output levels as a backup carries them: `<hex of the output>:<millibels>` pairs
//! with commas between, the least recently used first (`encodePortable`). Read here as text, so a
//! pair this build does not understand (a later phone's) stays as it was written.

/// The longest line a backup takes (`MAX_OUTPUT_LEVELS_CHARS`, LocalBackup.kt).
const MAX_CHARS: usize = 64 * 1024;

/// The pairs, each with the output it names.
fn pairs(line: Option<&str>) -> Vec<(String, &str)> {
    line.unwrap_or("")
        .split(',')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let output = pair.split(':').next().unwrap_or("");
            (output.to_ascii_lowercase(), pair)
        })
        .collect()
}

/// The level of a pair the player takes: a number not above 0.
fn level(pair: &str) -> Option<i32> {
    let (_, level) = pair.split_once(':')?;
    level.parse().ok().filter(|l| *l <= 0)
}

/// The pairs as one line; of more than fit, the last ones.
fn line(pairs: &[&str]) -> Option<String> {
    let mut length = 0;
    let fits = pairs.iter().rev().take_while(|pair| {
        length += pair.len() + 1;
        length <= MAX_CHARS
    });
    let from = pairs.len() - fits.count();
    Some(pairs[from..].join(",")).filter(|line| !line.is_empty())
}

/// The computer's own levels over the ones `kept` from a phone's backup: an output the computer
/// has no level for keeps the phone's.
pub fn over(own: Option<&str>, kept: Option<&str>) -> Option<String> {
    let own = pairs(own);
    let others = pairs(kept)
        .into_iter()
        .filter(|(output, _)| !own.iter().any(|(o, _)| o == output));
    let all: Vec<&str> = others.chain(own.iter().cloned()).map(|(_, p)| p).collect();
    line(&all)
}

/// Both, and per output the lower level (`mergedLowest`).
pub fn lowest(own: Option<&str>, file: Option<&str>) -> Option<String> {
    let file = pairs(file);
    let own: Vec<(String, &str)> = pairs(own)
        .into_iter()
        .map(|(output, pair)| {
            let lower = file
                .iter()
                .filter(|(o, _)| *o == output)
                .filter_map(|(_, p)| level(p).map(|l| (l, *p)))
                .min_by_key(|(l, _)| *l)
                .filter(|(l, _)| level(pair).is_none_or(|mine| *l < mine));
            (output, lower.map_or(pair, |(_, p)| p))
        })
        .collect();
    let others = file
        .into_iter()
        .filter(|(output, _)| !own.iter().any(|(o, _)| o == output));
    let all: Vec<&str> = others.chain(own.iter().cloned()).map(|(_, p)| p).collect();
    line(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_computers_levels_lie_over_the_phones_and_other_outputs_keep_theirs() {
        assert_eq!(over(None, None), None);
        assert_eq!(over(None, Some("aa:-300")), Some("aa:-300".into()));
        assert_eq!(
            over(Some("bb:-100,cc:0"), Some("aa:-300,BB:-900,ff:odd:pair")),
            Some("aa:-300,ff:odd:pair,bb:-100,cc:0".into())
        );
    }

    #[test]
    fn a_restore_takes_the_lower_level_of_each_output() {
        assert_eq!(lowest(None, None), None);
        assert_eq!(
            lowest(Some("aa:-300,bb:-100,cc:0"), Some("bb:-900,aa:-200,dd:-50")),
            Some("dd:-50,aa:-300,bb:-900,cc:0".into())
        );
        // A level above 0 dB is none the player takes: it never stands in for one.
        assert_eq!(
            lowest(Some("aa:-300"), Some("aa:600")),
            Some("aa:-300".into())
        );
    }

    #[test]
    fn a_line_too_long_for_a_backup_loses_its_oldest_pairs() {
        let long: Vec<String> = (0..9_000).map(|i| format!("{i:04x}:-1")).collect();
        let kept = over(Some("ffff:-5"), Some(&long.join(","))).unwrap();
        assert!(kept.len() <= MAX_CHARS);
        assert!(kept.ends_with(&format!("{:04x}:-1,ffff:-5", 8_999)));
    }
}
