// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The comparison of the text port's outputs with the Kotlin oracle's (see text_oracle.rs).

use lj_analysis::text::EntityIndex;
use lj_smart::text::artist_sets::{
    self, ArtistSet, KnownArtistTable, KnownArtists, NoKnownArtists,
};
use lj_smart::text::metadata;
use lj_smart::text::unicode::{normalize_unicode, UnicodeForm};
use lj_smart::text::{credit_segments, genres, html_entities, SmartKnowledge};

use super::{repo_file, smart_resource};

/// The oracle's field escape (`\N` is null).
pub fn esc(s: Option<&str>) -> String {
    match s {
        None => "\\N".to_string(),
        Some(s) => s
            .replace('\\', "\\\\")
            .replace('\t', "\\t")
            .replace('\n', "\\n")
            .replace('\r', "\\r"),
    }
}

pub fn unesc(s: &str) -> Option<String> {
    if s == "\\N" {
        return None;
    }
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(&n) = it.peek() {
                it.next();
                out.push(match n {
                    't' => '\t',
                    'n' => '\n',
                    'r' => '\r',
                    other => other,
                });
                continue;
            }
        }
        out.push(c);
    }
    Some(out)
}

pub fn set_field(s: &ArtistSet) -> String {
    let join = |v: &[i64]| v.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    format!(
        "{}/{}/{}/{}",
        join(&s.artists),
        join(&s.featured),
        s.composer.map(|c| c.to_string()).unwrap_or_default(),
        s.rules.join("|")
    )
}

/// The shipped knowledge, as the oracle loads it.
pub fn shipped_knowledge() -> SmartKnowledge {
    let ml = "androidApp/src/main/assets/ml";
    let entities = repo_file(&format!("{ml}/music_entities_250k.bin")).expect("entities");
    let pack = repo_file(&format!("{ml}/artist_knowledge.bin")).expect("pack");
    let adapter = repo_file(&format!("{ml}/artist_adapter.bin")).expect("adapter");
    SmartKnowledge::new(EntityIndex::parse(entities), Some(pack), Some(&adapter))
}

/// The fields the oracle writes for one string, in its order.
pub fn string_fields(s: &str, knowledge: &SmartKnowledge, table: &KnownArtistTable) -> Vec<String> {
    let known = knowledge.known_artists();
    let none: &dyn KnownArtists = &NoKnownArtists;
    let mut f: Vec<Option<String>> = vec![
        Some(artist_sets::normalize(Some(s))),
        Some(set_field(&artist_sets::parse(
            Some(s),
            None,
            none,
            None,
            None,
            false,
        ))),
        Some(set_field(&artist_sets::parse(
            Some(s),
            None,
            none,
            None,
            None,
            true,
        ))),
        Some(set_field(&artist_sets::parse(
            Some(s),
            None,
            &known,
            None,
            None,
            false,
        ))),
        Some(set_field(&artist_sets::parse(
            Some(s),
            None,
            table,
            None,
            None,
            true,
        ))),
        Some(set_field(&artist_sets::parse(
            Some("Daft Punk"),
            Some(s),
            none,
            None,
            None,
            false,
        ))),
        Some(set_field(&artist_sets::parse(
            Some("Orchestra"),
            Some(s),
            none,
            Some(s),
            Some("classical"),
            false,
        ))),
        Some(format!(
            "{},{}",
            artist_sets::is_placeholder(s, false),
            artist_sets::is_placeholder(s, true)
        )),
        Some(metadata::normalize_title(Some(s), false)),
        Some(metadata::normalize_title(Some(s), true)),
        Some(metadata::normalize_artist(Some(s))),
        Some(metadata::detect_language(Some(s), None).to_string()),
        genres::normalize(Some(s)),
        Some(genres::families(Some(s)).join("|")),
        Some(genres::name_families(Some(s)).join("|")),
        Some(genres::is_hub(Some(s)).to_string()),
        Some(genres::raw_set(Some(s)).join("|")),
        genres::alias_family(Some(s)).map(str::to_string),
        Some(html_entities::unescape(s)),
        Some(credit_segments::fold(s)),
        known.canonical_of(s).map(|k| k.to_string()),
    ];
    f.push(knowledge.facts(Some(s), None).map(|facts| {
        format!(
            "{}/{}",
            facts.language.unwrap_or("null"),
            facts.decade.map_or("null".to_string(), |d| d.to_string())
        )
    }));
    f.push(knowledge.entity(Some(s), None).map(|e| e.to_string()));
    f.push(Some(normalize_unicode(s, UnicodeForm::Nfkc)));
    f.into_iter().map(|x| esc(x.as_deref())).collect()
}

/// Field names of [`string_fields`], for messages.
pub const STRING_FIELDS: [&str; 24] = [
    "normalize",
    "parse none",
    "parse none as2",
    "parse pack",
    "parse table as2",
    "parse title",
    "parse composer",
    "placeholder",
    "title v1",
    "title v2",
    "artist",
    "language",
    "genre normalize",
    "families",
    "name families",
    "hub",
    "raw set",
    "alias family",
    "html unescape",
    "fold",
    "pack canonical",
    "facts",
    "entity",
    "nfkc",
];

/// Compares [`string_fields`] with the oracle's lines: the mismatches, as (input, message).
pub fn check_strings(inputs: &[String], outputs: &[String]) -> Vec<(String, String)> {
    assert_eq!(inputs.len(), outputs.len());
    let knowledge = shipped_knowledge();
    let table = KnownArtistTable::parse(smart_resource("artist_known.bin")).expect("table");
    let mut failures = Vec::new();
    for (input, output) in inputs.iter().zip(outputs) {
        let s = unesc(input).expect("string");
        let got = string_fields(&s, &knowledge, &table);
        let want: Vec<&str> = output.split('\t').collect();
        assert_eq!(want.len(), got.len(), "field count for {input}");
        for (i, (w, g)) in want.iter().zip(&got).enumerate() {
            if w != g {
                failures.push((
                    s.clone(),
                    format!("{} of {input:?}: kotlin {w:?} rust {g:?}", STRING_FIELDS[i]),
                ));
            }
        }
    }
    failures
}
