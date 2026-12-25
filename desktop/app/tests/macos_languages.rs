// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The languages of the macOS package, tools/desktop/macos/Info.plist.in and the <language>.lproj
// folders beside it, held to the window's own (crates/lj-ui/i18n/desktop, and English): macOS shows
// its own parts of the app only in a language the package names. Text only, the same on every
// system.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("desktop/app sits in the repository")
        .to_path_buf()
}

fn macos_dir() -> PathBuf {
    repository().join("tools").join("desktop").join("macos")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// What stands before `ending` in the names of `dir` that have it.
fn names(dir: &Path, ending: &str) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(ending).map(str::to_string)
        })
        .collect()
}

/// The languages the window speaks. The files are named with the codes macOS uses.
fn window_languages() -> BTreeSet<String> {
    let texts = repository()
        .join("desktop")
        .join("crates")
        .join("lj-ui")
        .join("i18n")
        .join("desktop");
    let mut all = names(&texts, ".txt");
    assert!(!all.is_empty(), "no languages in {}", texts.display());
    all.insert("en".to_string());
    all
}

/// The `<string>`s of `text`, in order.
fn strings(text: &str) -> Vec<String> {
    text.split("<string>")
        .skip(1)
        .map(|s| {
            let (value, _) = s.split_once("</string>").expect("the string ends");
            value.to_string()
        })
        .collect()
}

/// The sentences of Info.plist.in the system shows when it asks for a permission.
fn usage_descriptions(plist: &str) -> BTreeMap<String, String> {
    plist
        .split("<key>")
        .skip(1)
        .filter_map(|s| {
            let (key, rest) = s.split_once("</key>").expect("the key ends");
            key.ends_with("UsageDescription")
                .then(|| (key.to_string(), strings(rest).swap_remove(0)))
        })
        .collect()
}

/// The entries of an InfoPlist.strings; every line is a comment or `"key" = "words";`.
fn entries(path: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for line in read(path).lines() {
        if line.is_empty() || (line.starts_with("/*") && line.ends_with("*/")) {
            continue;
        }
        let (key, words) = line
            .strip_prefix('"')
            .and_then(|l| l.strip_suffix("\";"))
            .and_then(|l| l.split_once("\" = \""))
            .unwrap_or_else(|| panic!("{}: {line}", path.display()));
        assert!(!words.contains(['"', '\\']), "{}: {line}", path.display());
        let again = found.insert(key.to_string(), words.to_string());
        assert!(again.is_none(), "{}: {key} twice", path.display());
    }
    found
}

#[test]
fn the_package_names_the_languages_of_the_window() {
    let plist = read(&macos_dir().join("Info.plist.in"));
    let (_, after) = plist
        .split_once("<key>CFBundleLocalizations</key>")
        .expect("Info.plist.in names the languages");
    let (list, _) = after.split_once("</array>").expect("the list ends");
    let named = strings(list);
    let set: BTreeSet<String> = named.iter().cloned().collect();
    assert_eq!(set.len(), named.len(), "a language twice: {named:?}");
    assert_eq!(set, window_languages());
    assert_eq!(names(&macos_dir(), ".lproj"), window_languages());
}

/// Finder hands over only what the package names: a playlist is no audio to macOS.
#[test]
fn the_package_takes_playlists_as_well_as_audio() {
    let plist = read(&macos_dir().join("Info.plist.in"));
    let types = strings(&plist);
    for wanted in ["public.mp3", "public.m3u-playlist"] {
        assert!(types.iter().any(|t| t == wanted), "{wanted}");
    }
}

#[test]
fn every_language_has_the_words_for_each_permission() {
    let wanted = usage_descriptions(&read(&macos_dir().join("Info.plist.in")));
    assert!(!wanted.is_empty());
    for language in window_languages() {
        let path = macos_dir()
            .join(format!("{language}.lproj"))
            .join("InfoPlist.strings");
        let words = entries(&path);
        assert!(
            words.keys().eq(wanted.keys()),
            "{language}: {:?}",
            words.keys()
        );
        for (key, said) in &words {
            assert!(said.contains("LatentJam"), "{language}: {key}: {said}");
            // English is the original; the others are not left in it.
            assert_eq!(*said == wanted[key], language == "en", "{language}: {key}");
        }
    }
}

/// The folders are in the app before it is signed: the signature covers them.
#[test]
fn the_script_copies_the_words_before_it_signs() {
    let script = read(&macos_dir().join("package-app.sh"));
    let copied = script
        .find("cp -R \"$here\"/*.lproj \"$app/Contents/Resources/\"")
        .expect("the folders are copied");
    let signed = script.find("codesign --force").expect("the app is signed");
    assert!(copied < signed);
}
