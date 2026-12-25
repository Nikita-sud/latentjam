// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::*;

const REGENERATE: &str =
    "run `python3 tools/i18n_strings.py` in desktop/ and commit what it writes";

fn desktop() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/lj-ui sits in desktop/")
        .to_path_buf()
}

fn fnv1a64(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The generator's `inputs()`: the catalog, the desktop's translations, the phone's folders.
fn stamp_now() -> u64 {
    let ui = desktop().join("crates").join("lj-ui").join("i18n");
    let res = desktop()
        .parent()
        .unwrap()
        .join("composeApp/src/commonMain/composeResources");
    let lf = |p: &Path| -> Vec<u8> {
        let b = std::fs::read(p).unwrap_or_default();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
                i += 1;
                continue;
            }
            out.push(b[i]);
            i += 1;
        }
        out
    };
    let mut files: Vec<(String, Vec<u8>)> =
        vec![("catalog.txt".into(), lf(&ui.join("catalog.txt")))];
    for code in &table::CODES[1..] {
        files.push((
            format!("desktop/{code}.txt"),
            lf(&ui.join("desktop").join(format!("{code}.txt"))),
        ));
    }
    let folders: [&[&str]; 19] = [
        &["values"],
        &["values-ar"],
        &["values-de"],
        &["values-es"],
        &["values-fr"],
        &["values-he", "values-iw"],
        &["values-hi"],
        &["values-in", "values-id"],
        &["values-it"],
        &["values-ja"],
        &["values-ko"],
        &["values-pl"],
        &["values-pt"],
        &["values-pt-rBR"],
        &["values-ro"],
        &["values-ru"],
        &["values-tr"],
        &["values-uk"],
        &["values-zh-rCN", "values-zh"],
    ];
    for group in folders {
        for f in group {
            let mut names: Vec<String> = std::fs::read_dir(res.join(f))
                .unwrap_or_else(|e| panic!("{f}: {e}"))
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(".xml"))
                .collect();
            names.sort();
            for n in names {
                files.push((format!("{f}/{n}"), lf(&res.join(f).join(&n))));
            }
        }
    }
    let mut h = 0xcbf2_9ce4_8422_2325;
    for (name, data) in files {
        h = fnv1a64(h, name.as_bytes());
        h = fnv1a64(h, b"\0");
        h = fnv1a64(h, &data);
        h = fnv1a64(h, b"\0");
    }
    h
}

#[test]
fn the_table_is_made_from_the_phones_strings_as_they_are_now() {
    assert_eq!(
        stamp_now(),
        table::STAMP,
        "the phone's strings, the catalog or a desktop translation changed: {REGENERATE}"
    );
}

#[test]
fn the_languages_are_in_the_tables_order() {
    for offsets in table::OFFSETS.iter() {
        assert_eq!(offsets.len(), table::COUNT + 1);
    }
    for (i, l) in Lang::ALL.into_iter().enumerate() {
        assert_eq!(l as usize, i);
        assert_eq!(Lang::from_code(l.code()), Some(l));
    }
}

fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = s.as_bytes();
    for (i, _) in s.match_indices('%') {
        let d = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if d > 0 && b.get(i + 1 + d) == Some(&b'$') {
            if let Some(&t) = b.get(i + 2 + d) {
                if t == b's' || t == b'd' {
                    out.insert(s[i..i + 3 + d].to_string());
                }
            }
        }
    }
    out
}

/// No silent English: every key has every language, with the English's placeholders (a plural
/// form may leave the count out, never add one).
#[test]
fn every_key_has_every_language_with_the_same_placeholders() {
    for &(name, i, plural) in table::KEYS.iter() {
        if plural {
            let union = |l: Lang| -> BTreeSet<String> {
                (0..6)
                    .flat_map(|c| placeholders(slice(l, table::PLURAL_BASE + i * 6 + c)))
                    .collect()
            };
            let en = union(Lang::En);
            for l in Lang::ALL {
                assert!(union(l).is_subset(&en), "{name} {l:?}");
                for n in [0, 1, 2, 3, 5, 11, 21, 22, 25, 101, 1_000_000] {
                    set(l);
                    assert!(!plural_text(i, n).is_empty(), "{name} {l:?} {n}");
                }
            }
            set(Lang::En);
        } else {
            let en = slice(Lang::En, i);
            assert!(!en.is_empty(), "{name}");
            for l in Lang::ALL {
                let t = slice(l, i);
                assert!(!t.is_empty(), "{name} {l:?}");
                assert_eq!(placeholders(t), placeholders(en), "{name} {l:?}: {t}");
                if l != Lang::En && en.chars().any(|c| c.is_alphabetic()) && en.len() > 12 {
                    // A translation that is the English word for word is a hole, not a translation.
                    let same_ok =
                        en.contains("SMART") || en.contains("LatentJam") || en.contains("%");
                    assert!(
                        t != en || same_ok || matches!(l, Lang::Id),
                        "{name} {l:?} is English: {t}"
                    );
                }
            }
        }
    }
}

fn plural_text(i: usize, n: u64) -> &'static str {
    plural(i, n)
}

#[test]
fn plural_categories_follow_cldr() {
    use Category::*;
    let cat = |l, n| category(l, n);
    for l in [Lang::En, Lang::De, Lang::Tr] {
        assert_eq!(cat(l, 1), One);
        assert_eq!(cat(l, 0), Other);
        assert_eq!(cat(l, 2), Other);
        assert_eq!(cat(l, 1_000_000), Other);
    }
    for l in [Lang::Es, Lang::It, Lang::PtPt] {
        assert_eq!(cat(l, 1), One);
        assert_eq!(cat(l, 0), Other);
        assert_eq!(cat(l, 7), Other);
        assert_eq!(cat(l, 2_000_000), Many);
    }
    for l in [Lang::Fr, Lang::PtBr] {
        assert_eq!(cat(l, 0), One);
        assert_eq!(cat(l, 1), One);
        assert_eq!(cat(l, 2), Other);
        assert_eq!(cat(l, 1_000_000), Many);
    }
    assert_eq!(cat(Lang::Hi, 0), One);
    assert_eq!(cat(Lang::Hi, 1), One);
    assert_eq!(cat(Lang::Hi, 2), Other);
    let ar = [
        (0, Zero),
        (1, One),
        (2, Two),
        (3, Few),
        (10, Few),
        (103, Few),
        (11, Many),
        (99, Many),
        (111, Many),
        (100, Other),
        (102, Other),
        (1000, Other),
    ];
    for (n, c) in ar {
        assert_eq!(cat(Lang::Ar, n), c, "ar {n}");
    }
    for (n, c) in [(1, One), (2, Two), (0, Other), (3, Other), (20, Other)] {
        assert_eq!(cat(Lang::He, n), c, "he {n}");
    }
    for l in [Lang::Ru, Lang::Uk] {
        for (n, c) in [
            (1, One),
            (21, One),
            (101, One),
            (11, Many),
            (2, Few),
            (4, Few),
            (22, Few),
            (12, Many),
            (14, Many),
            (5, Many),
            (0, Many),
            (111, Many),
            (112, Many),
        ] {
            assert_eq!(cat(l, n), c, "{l:?} {n}");
        }
    }
    for (n, c) in [
        (1, One),
        (21, Many),
        (2, Few),
        (24, Few),
        (12, Many),
        (5, Many),
        (0, Many),
        (102, Few),
    ] {
        assert_eq!(cat(Lang::Pl, n), c, "pl {n}");
    }
    for (n, c) in [
        (1, One),
        (0, Few),
        (2, Few),
        (19, Few),
        (101, Few),
        (119, Few),
        (20, Other),
        (100, Other),
        (120, Other),
    ] {
        assert_eq!(cat(Lang::Ro, n), c, "ro {n}");
    }
    for l in [Lang::Id, Lang::Ja, Lang::Ko, Lang::Zh] {
        assert_eq!(cat(l, 1), Other);
    }
}

#[test]
fn counts_take_the_languages_form() {
    set(Lang::Ru);
    assert_eq!(fmt(tmpl::count_tracks(1), &[&1]), "1 трек");
    assert_eq!(fmt(tmpl::count_tracks(3), &[&3]), "3 трека");
    assert_eq!(fmt(tmpl::count_tracks(25), &[&25]), "25 треков");
    set(Lang::En);
    assert_eq!(fmt(tmpl::count_tracks(1), &[&1]), "1 track");
    assert_eq!(fmt(tmpl::count_tracks(0), &[&0]), "0 tracks");
}

#[test]
fn placeholders_are_filled_by_position() {
    assert_eq!(fmt("%2$s of %1$d", &[&3, &"ten"]), "ten of 3");
    // The phone's percent after a placeholder, and a placeholder past the arguments.
    assert_eq!(fmt("%1$d% untouched", &[&40]), "40% untouched");
    assert_eq!(fmt("100% %3$s", &[&1]), "100% %3$s");
    assert_eq!(fmt("", &[]), "");
}

#[test]
fn capitals_follow_the_language() {
    set(Lang::Tr);
    assert_eq!(upper("dinlendi"), "DİNLENDİ");
    set(Lang::De);
    assert_eq!(upper("straße"), "STRASSE");
    set(Lang::En);
}

#[test]
fn numbers_are_written_as_the_language_writes_them() {
    assert_eq!(count_in(Lang::En, 1_234_567), "1,234,567");
    assert_eq!(count_in(Lang::En, 999), "999");
    assert_eq!(count_in(Lang::De, 5_000), "5.000");
    assert_eq!(count_in(Lang::Es, 5_000), "5000");
    assert_eq!(count_in(Lang::Es, 50_000), "50.000");
    assert_eq!(count_in(Lang::Fr, 12_345), "12\u{202f}345");
    assert_eq!(count_in(Lang::Ru, 12_345), "12\u{a0}345");
    assert_eq!(count_in(Lang::Pl, 1_234), "1234");
    assert_eq!(count_in(Lang::Hi, 1_234_567), "12,34,567");
    assert_eq!(count_in(Lang::Hi, 12_345), "12,345");
    assert_eq!(count_in(Lang::Ar, 1_234), "١٬٢٣٤");
    assert_eq!(percent_in(Lang::En, 85), "85%");
    assert_eq!(percent_in(Lang::De, 85), "85\u{a0}%");
    assert_eq!(percent_in(Lang::Fr, 85), "85\u{202f}%");
    assert_eq!(percent_in(Lang::Tr, 85), "%85");
}

#[test]
fn the_system_list_picks_the_first_language_the_window_speaks() {
    let r = |tags: &[&str]| resolve(tags);
    assert_eq!(r(&["de-DE", "en-US"]), Lang::De);
    assert_eq!(r(&["pt-BR"]), Lang::PtBr);
    assert_eq!(r(&["pt-PT"]), Lang::PtPt);
    assert_eq!(r(&["pt"]), Lang::PtPt);
    assert_eq!(r(&["pt_AO.UTF-8"]), Lang::PtPt);
    assert_eq!(r(&["zh-Hans-CN"]), Lang::Zh);
    assert_eq!(r(&["zh_CN.UTF-8"]), Lang::Zh);
    assert_eq!(r(&["zh-SG"]), Lang::Zh);
    // Traditional Chinese has no translation: the next language on the list.
    assert_eq!(r(&["zh-Hant-TW", "ja-JP"]), Lang::Ja);
    assert_eq!(r(&["zh-TW"]), Lang::En);
    assert_eq!(r(&["in-ID"]), Lang::Id);
    assert_eq!(r(&["id"]), Lang::Id);
    assert_eq!(r(&["iw-IL", "ru-RU"]), Lang::He);
    assert_eq!(r(&["he_IL.UTF-8"]), Lang::He);
    assert_eq!(r(&["ar-SA", "fr-FR"]), Lang::Ar);
    assert_eq!(r(&["C"]), Lang::En);
    assert_eq!(r(&["nl-NL", "uk-UA"]), Lang::Uk);
    assert_eq!(r(&[]), Lang::En);
    assert_eq!(choose("ko", &["de".into()]), Lang::Ko);
    assert_eq!(choose("system", &["de".into()]), Lang::De);
    assert_eq!(choose("he", &["de".into()]), Lang::He);
    assert_eq!(choose("system", &["ar-EG".into(), "en".into()]), Lang::Ar);
}

#[test]
fn a_lookup_is_an_index_into_the_language() {
    set(Lang::De);
    assert_eq!(text::tab_map(), "Karte");
    set(Lang::Ja);
    assert!(!text::play().is_empty());
    set(Lang::En);
    assert_eq!(text::play(), "Play");
    assert_eq!(text::repeat_off(), "Repeat off. Click to repeat the queue.");
}

/// Every text of every language, lengthened by the pseudo-locale, still has its placeholders, and
/// the pseudo-locale makes each one at least 40 % longer.
#[test]
fn the_pseudo_locale_lengthens_every_text() {
    for (name, t) in all_texts(Lang::En) {
        let p = pseudo(t);
        assert_eq!(placeholders(&p), placeholders(t), "{name}");
        assert!(
            t.is_empty() || p.chars().count() * 10 >= t.chars().count() * 14,
            "{name}"
        );
    }
}

/// Each reason the analysis gives has words of its own in every language, and none is English
/// outside English.
#[test]
fn the_analysis_reasons_are_said_in_every_language() {
    use crate::strings as s;
    use lj_app_analysis::{FailureReason as F, StopReason as R};
    let said = |l: Lang| -> Vec<&'static str> {
        set(l);
        let stopped = [
            R::Updated,
            R::Models,
            R::NotStarted,
            R::Crashes,
            R::NoAnswer,
            R::NotSaved,
        ];
        let failed = [
            F::Skipped,
            F::TooLong,
            F::Earlier,
            F::Unreadable,
            F::Unusable,
            F::Other,
        ];
        (stopped.map(s::analysis_stop_reason).into_iter())
            .chain(failed.map(s::analysis_failure_reason))
            .chain([s::file_cannot_play(), s::files_cannot_play()])
            .collect()
    };
    let english = said(Lang::En);
    for l in Lang::ALL {
        let words = said(l);
        assert_eq!(words.iter().collect::<BTreeSet<_>>().len(), words.len());
        for (w, en) in words.iter().zip(&english) {
            assert!(l == Lang::En || w != en, "{l:?}: {w}");
        }
    }
    set(Lang::En);
}

#[test]
fn right_to_left_lines_keep_each_piece_in_its_own_direction() {
    set(Lang::En);
    assert_eq!(fmt("%1$s by %2$s", &[&"A", &"B"]), "A by B");
    assert_eq!(dots(&["Kino", "1986"]), "Kino \u{b7} 1986");
    set(Lang::He);
    // A name is held apart, a number needs nothing, and the line itself reads from the right.
    assert_eq!(
        fmt("%1$s: %2$d", &[&"AC/DC (Live)", &12]),
        "\u{2068}AC/DC (Live)\u{2069}: 12"
    );
    assert_eq!(
        dots(&["Kino", "1986"]),
        "\u{200f}\u{2068}Kino\u{2069} \u{b7} 1986"
    );
    assert_eq!(isolate("\u{2212}3"), "\u{2068}\u{2212}3\u{2069}");
    set(Lang::En);
}

#[test]
fn a_line_reads_the_way_its_first_letter_does() {
    assert!(reads_rtl("בנת"));
    assert!(reads_rtl("12 (فيروز) Live"));
    assert!(!reads_rtl("Live فيروز"));
    assert!(!reads_rtl("1986"));
}

/// A line of Arabic or Hebrew that starts with a name or a Latin word would be read from the
/// left without a mark before it.
#[test]
fn every_right_to_left_text_reads_from_the_right() {
    for l in [Lang::Ar, Lang::He] {
        set(l);
        for i in 0..table::COUNT {
            // A number has no direction, and a name put in is held apart from the line.
            let mut t = slice(l, i).to_string();
            for n in 1..=9 {
                t = t
                    .replace(&format!("%{n}$d"), "")
                    .replace(&format!("%{n}$s"), "");
            }
            if t.chars().any(|c| reads_rtl(&c.to_string())) {
                assert!(
                    t.starts_with('\u{200f}') || reads_rtl(&t),
                    "{}: {t}",
                    l.code()
                );
            }
        }
    }
    set(Lang::En);
}
