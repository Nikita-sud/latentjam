// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `EqualizerPreampRoutesTest.kt`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use super::{EqualizerPreampRoutes as Routes, PreampRouteTable, RouteLevels};
use crate::equalizer::EqualizerOutputKind::{self, Bluetooth, Other, Speaker, Usb, Wired};
use crate::software_equalizer::SoftwareEqualizerSettings;

type Store = Rc<RefCell<Option<String>>>;

fn store(initial: Option<String>) -> Store {
    Rc::new(RefCell::new(initial))
}

/// `PreampRouteTable(load = { stored }, save = { stored = it })`.
fn table(store: &Store) -> PreampRouteTable<impl FnMut() -> Option<String>, impl FnMut(&str)> {
    let load = Rc::clone(store);
    let save = Rc::clone(store);
    PreampRouteTable::new(
        move || load.borrow().clone(),
        move |text: &str| *save.borrow_mut() = Some(text.to_string()),
    )
}

/// `PreampRouteTable(load = { stored }, save = {})`.
fn read_only(store: &Store) -> PreampRouteTable<impl FnMut() -> Option<String>, impl FnMut(&str)> {
    let load = Rc::clone(store);
    PreampRouteTable::new(move || load.borrow().clone(), |_: &str| {})
}

/// `PreampRouteTable(load = { text }, save = {})` for a fixed text.
fn fixed(text: Option<&str>) -> PreampRouteTable<impl FnMut() -> Option<String>, impl FnMut(&str)> {
    let text = text.map(str::to_string);
    PreampRouteTable::new(move || text.clone(), |_: &str| {})
}

fn none() -> HashSet<String> {
    HashSet::new()
}

fn set_of(keys: &[&str]) -> HashSet<String> {
    keys.iter().map(|k| k.to_string()).collect()
}

fn levels(pairs: &[(&str, i32)]) -> RouteLevels {
    RouteLevels::from_pairs(pairs.iter().map(|(k, v)| (k.to_string(), *v)))
}

fn portable(pairs: &[(&str, i32)]) -> String {
    Routes::encode_portable(&levels(pairs), &none())
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn damaged_payload() -> String {
    Routes::encode(&levels(&[("usb:cx31993", -1800)]), &none()) + "\nv2|62746c65|-2100|x|y"
}

fn key(kind: EqualizerOutputKind, name: &str) -> String {
    Routes::key_for(Some(kind), Some(name))
}

#[test]
fn route_keys_separate_unnamed_usb_wired_bluetooth_and_named_devices() {
    assert_eq!("default", Routes::key_for(None, None));
    assert_eq!("speaker", key(Speaker, "Poco X3 Pro"));
    assert_eq!("wired", Routes::key_for(Some(Wired), None));
    assert_eq!("usb", key(Usb, "   "));
    assert_eq!("bluetooth", Routes::key_for(Some(Bluetooth), None));
    assert_eq!(
        "usb:headphone zone x ddhifi cx31993",
        key(Usb, "  Headphone Zone x   ddHiFi CX31993 ")
    );
    assert_eq!("bluetooth:wh-1000xm5", key(Bluetooth, "WH-1000XM5"));
}

#[test]
fn encode_and_decode_round_trip_unicode_keys_clamp_bounds_and_keep_zero_entries() {
    let mut routes = RouteLevels::new();
    routes = Routes::updated(&routes, "usb:ddhifi | cx31993\nhi-res", -1850, &none());
    routes = Routes::updated(&routes, "bluetooth:наушники", -99999, &none());
    routes = Routes::updated(&routes, "wired", 99999, &none());
    routes = Routes::updated(&routes, "speaker", 0, &none());

    let decoded = Routes::decode(Some(&Routes::encode(&routes, &none())));
    assert_eq!(Some(-1850), decoded.get("usb:ddhifi | cx31993\nhi-res"));
    assert_eq!(
        Some(SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS),
        decoded.get("bluetooth:наушники")
    );
    assert_eq!(
        Some(0),
        decoded.get("wired"),
        "a boost is never stored: the level tops out at 0 dB"
    );
    assert_eq!(
        Some(0),
        decoded.get("speaker"),
        "a route set to 0 dB stays known"
    );
    assert_eq!(
        vec![
            "usb:ddhifi | cx31993\nhi-res",
            "bluetooth:наушники",
            "wired",
            "speaker"
        ],
        decoded.keys().collect::<Vec<_>>()
    );
}

#[test]
fn long_names_are_cut_on_code_points_and_survive_a_restart() {
    let name = "🎧".repeat(40) + &"耳机".repeat(60);
    let key = key(Bluetooth, &name);
    assert_eq!(
        Routes::MAX_NAME_CODE_POINTS,
        key.strip_prefix("bluetooth:").unwrap().chars().count()
    );
    // "Never half an emoji": a Rust string cannot end in half a surrogate pair; the cut is on
    // whole code points.
    assert!(key.ends_with('机'));
    let stored = Routes::updated(&RouteLevels::new(), &key, -1200, &none());
    assert_eq!(
        Some(-1200),
        Routes::decode(Some(&Routes::encode(&stored, &none()))).get(&key)
    );
}

#[test]
fn no_output_or_the_same_output_keeps_the_level_in_use() {
    assert_eq!(
        None,
        Routes::switch_to("usb:cx31993", None, None),
        "no output is no device"
    );
    assert_eq!(
        None,
        Routes::switch_to("usb:cx31993", Some(Usb), Some(" CX31993 "))
    );
    assert_eq!(
        Some("speaker".to_string()),
        Routes::switch_to("usb:cx31993", Some(Speaker), None)
    );
    assert_eq!(
        Some("other".to_string()),
        Routes::switch_to("speaker", Some(Other), None),
        "an unnamed dock is not 'unknown'"
    );
}

#[test]
fn a_new_dongle_starts_at_the_lowest_dongle_level_but_never_louder() {
    let mut routes = Routes::updated(&RouteLevels::new(), "usb:cx31993", -1800, &none());
    routes = Routes::updated(&routes, "bluetooth:buds", -600, &none());
    assert_eq!(
        (-1800, true),
        Routes::resolve(&routes, Some(Usb), "usb:other dac", &none())
    );
    assert_eq!(
        (-1800, false),
        Routes::resolve(&routes, Some(Usb), "usb:cx31993", &none())
    );
    assert_eq!(
        (-1800, true),
        Routes::resolve(&routes, Some(Wired), "wired", &none()),
        "the same IEMs on the phone's jack"
    );
    assert_eq!(
        (0, false),
        Routes::resolve(&routes, Some(Bluetooth), "bluetooth:car", &none())
    );
    routes = Routes::updated(&routes, "usb:big amp", 0, &none());
    assert_eq!(
        (-1800, true),
        Routes::resolve(&routes, Some(Usb), "usb:third", &none()),
        "an amp used in between does not make it loud"
    );
    let only_loud = Routes::updated(&RouteLevels::new(), "usb:big amp", 0, &none());
    assert_eq!(
        (0, false),
        Routes::resolve(&only_loud, Some(Usb), "usb:third", &none())
    );
}

#[test]
fn the_table_records_use_and_inheritance_and_writes_only_changes() {
    let stored = store(None);
    let writes = Rc::new(Cell::new(0));
    let (load, save, counter) = (Rc::clone(&stored), Rc::clone(&stored), Rc::clone(&writes));
    let mut table = PreampRouteTable::new(
        move || load.borrow().clone(),
        move |text: &str| {
            *save.borrow_mut() = Some(text.to_string());
            counter.set(counter.get() + 1);
        },
    );
    assert_eq!(0, table.enter(Some(Usb), "usb:a"));
    assert_eq!(0, writes.get(), "a device met at 0 dB is not written");
    assert_eq!(-1800, table.set("usb:a", -1800));
    assert_eq!(-1800, table.set("usb:a", -1800));
    assert_eq!(1, writes.get(), "an unchanged level is not written again");
    assert_eq!(0, table.enter(Some(Speaker), "speaker"));
    assert_eq!(
        -1800,
        table.enter(Some(Usb), "usb:b"),
        "a second dongle starts as quiet"
    );
    assert_eq!(
        Some(-1800),
        read_only(&stored).snapshot().get("usb:b"),
        "and keeps it after a restart"
    );
    table.set("speaker", 0);
    assert_eq!(-1800, table.enter(Some(Usb), "usb:a"));
    assert_eq!(
        Some("usb:a"),
        table.snapshot().last_key(),
        "use moves a route to the end"
    );
}

#[test]
fn a_pre_play_default_attenuation_moves_once_to_the_first_non_speaker_output() {
    let stored = store(None);
    let mut table = table(&stored);
    // The listener sets -24 dB before the audio session has named any route ("default").
    assert_eq!(-2400, table.set(Routes::DEFAULT_KEY, -2400));
    // The speaker never inherits the headphone attenuation; "default" stays armed.
    assert_eq!(0, table.enter(Some(Speaker), "speaker"));
    assert_eq!(Some(-2400), table.snapshot().get(Routes::DEFAULT_KEY));
    // Pressing Play on Bluetooth or USB migrates the -24 dB once instead of snapping to 0 dB.
    assert_eq!(-2400, table.enter(Some(Bluetooth), "bluetooth:airpods"));
    assert!(
        !table.snapshot().contains_key(Routes::DEFAULT_KEY),
        "migrated once, then cleared"
    );
    assert_eq!(
        0,
        table.enter(Some(Bluetooth), "bluetooth:kitchen speaker"),
        "later Bluetooth devices start at 0 dB"
    );
}

#[test]
fn the_level_an_output_would_play_at_is_the_one_it_then_enters_at() {
    let stored = store(None);
    let mut table = table(&stored);
    table.set(Routes::DEFAULT_KEY, -2400);
    table.set("bluetooth:car", -600);
    let before = stored.borrow().clone();
    // Asked about before it is entered: the level set before any output could be named is the
    // one this output will take, not 0 dB.
    assert_eq!(-2400, table.level_for(Some(Bluetooth), "bluetooth:airpods"));
    assert_eq!(-2400, table.level_for(Some(Other), "other:dock"));
    assert_eq!(
        0,
        table.level_for(Some(Speaker), "speaker"),
        "never the speaker"
    );
    assert_eq!(
        -600,
        table.level_for(Some(Bluetooth), "bluetooth:car"),
        "nor an output with a level of its own"
    );
    assert_eq!(-2400, table.level_for(None, Routes::DEFAULT_KEY));
    assert_eq!(before, *stored.borrow(), "asking records nothing");
    assert!(
        table.snapshot().contains_key(Routes::DEFAULT_KEY),
        "and the level still waits for its output"
    );
    for (kind, key) in [
        (Speaker, "speaker"),
        (Bluetooth, "bluetooth:car"),
        (Bluetooth, "bluetooth:airpods"),
        (Bluetooth, "bluetooth:kitchen speaker"),
    ] {
        let asked = table.level_for(Some(kind), key);
        assert_eq!(asked, table.enter(Some(kind), key), "{key}");
    }
    // A new DAC takes the lower of what it inherits and what waited for the first output.
    let mixed = store(None);
    let mut both = self::table(&mixed);
    both.set("wired", -1800);
    both.set(Routes::DEFAULT_KEY, -900);
    assert_eq!(-1800, both.level_for(Some(Usb), "usb:new"));
    assert_eq!(-1800, both.enter(Some(Usb), "usb:new"));
}

#[test]
fn eviction_drops_the_least_recently_used_route_and_rejects_corrupt_lines() {
    let mut routes = RouteLevels::new();
    let cap = Routes::MAX_STORED_ROUTES as i32;
    for i in 0..cap + 8 {
        routes = Routes::updated(&routes, &format!("usb:dongle-{i}"), -500 - i, &none());
    }
    routes = Routes::touched(&routes, "usb:dongle-8", &none());
    routes = Routes::updated(&routes, "usb:newest", -1200, &none());
    assert_eq!(Routes::MAX_STORED_ROUTES, routes.len());
    assert!(!routes.contains_key("usb:dongle-9"));
    assert_eq!(Some(-508), routes.get("usb:dongle-8"), "used, so kept");
    assert_eq!(Some(-1200), routes.get("usb:newest"));

    let malformed = "garbage\nv1|zz|-500\nv1|757362|-1200\nv1|7769726564|0\n";
    let parsed = Routes::decode(Some(malformed));
    assert!(
        parsed.len() == 2 && parsed.get("usb") == Some(-1200) && parsed.get("wired") == Some(0)
    );
}

#[test]
fn stored_key_prefixes_are_pinned_for_every_output_kind() {
    // By the constants' names on purpose: renaming or adding a kind must be a decision made here.
    assert_eq!(
        vec![
            ("SPEAKER", "speaker"),
            ("WIRED", "wired"),
            ("USB", "usb"),
            ("BLUETOOTH", "bluetooth"),
            ("OTHER", "other"),
        ],
        EqualizerOutputKind::ENTRIES
            .iter()
            .map(|kind| (kind.name(), Routes::prefix_of(*kind)))
            .collect::<Vec<_>>()
    );
    assert_eq!("usb:cx31993", key(Usb, "CX31993"));
    assert_eq!("wired:momentum", key(Wired, "Momentum"));
    assert_eq!("bluetooth:buds", key(Bluetooth, "Buds"));
    assert_eq!("other:line out", key(Other, "Line Out"));
    assert_eq!("speaker", Routes::key_for(Some(Speaker), None));
}

#[test]
fn a_line_out_never_takes_another_outputs_level() {
    let mut routes = Routes::updated(&RouteLevels::new(), "usb:cx31993", -1800, &none());
    routes = Routes::updated(&routes, "wired", -2400, &none());
    routes = Routes::updated(&routes, "other:hdmi tv", -300, &none());
    // A line output is of the kind "other": its own level or 0 dB.
    assert_eq!(
        (0, false),
        Routes::resolve(&routes, Some(Other), "other:line out", &none())
    );
    assert_eq!(
        (0, false),
        Routes::resolve(&routes, Some(Other), "other", &none())
    );
    assert_eq!(
        (-300, false),
        Routes::resolve(&routes, Some(Other), "other:hdmi tv", &none())
    );
    // Nor does it hand its level on to headphones.
    let only_line = Routes::updated(&RouteLevels::new(), "other:line out", -900, &none());
    assert_eq!(
        (0, false),
        Routes::resolve(&only_line, Some(Usb), "usb:new", &none())
    );
}

#[test]
fn an_inherited_level_is_kept_for_its_output_but_never_handed_on() {
    let stored = store(None);
    let mut table = table(&stored);
    table.set("usb:a", -1800);
    assert_eq!(
        -1800,
        table.enter(Some(Usb), "usb:b"),
        "the second dongle starts as quiet"
    );
    assert!(table.is_inherited("usb:b"));
    assert!(!table.is_inherited("usb:a"));
    // The first one is turned up again. The second keeps what it played at; a third starts from
    // the only level ever set by hand.
    table.set("usb:a", -600);
    assert_eq!(
        -1800,
        table.enter(Some(Usb), "usb:b"),
        "its own level never rises by itself"
    );
    assert_eq!(
        -600,
        table.enter(Some(Usb), "usb:c"),
        "an inherited level is not handed on"
    );
    assert_eq!(-600, table.level_for(Some(Wired), "wired"));

    let mut reopened = self::table(&stored);
    assert!(
        reopened.is_inherited("usb:b"),
        "what was inherited is still known after a restart"
    );
    assert_eq!(-600, reopened.level_for(Some(Usb), "usb:d"));

    // Set by hand, even to the value it has, it becomes a level of its own.
    assert_eq!(-1800, reopened.set("usb:b", -1800));
    assert!(!reopened.is_inherited("usb:b"));
    assert_eq!(-1800, reopened.level_for(Some(Usb), "usb:d"));
}

#[test]
fn eviction_never_loses_the_lowest_hand_set_level_of_a_kind() {
    let stored = store(None);
    let mut table = table(&stored);
    table.set("usb:iems", -2400);
    table.set("bluetooth:sleep buds", -1500);
    // Far more outputs than the table keeps, every one used after the two above.
    for i in 0..Routes::MAX_STORED_ROUTES + 20 {
        table.set(&format!("usb:amp-{i}"), 0);
        table.set(&format!("bluetooth:speaker-{i}"), -100);
    }
    assert_eq!(Routes::MAX_STORED_ROUTES, table.snapshot().len());
    assert_eq!(
        Some(-2400),
        table.snapshot().get("usb:iems"),
        "the quietest DAC outlives every louder one used since"
    );
    assert_eq!(Some(-1500), table.snapshot().get("bluetooth:sleep buds"));
    assert_eq!(
        -2400,
        table.enter(Some(Usb), "usb:new"),
        "so a new DAC still starts as quiet"
    );
    assert_eq!(-2400, read_only(&stored).level_for(Some(Wired), "wired"));

    // An inherited copy is not what a kind starts from: it goes like any other entry.
    let copy = set_of(&["usb:copy"]);
    let mut routes = Routes::updated(&RouteLevels::new(), "usb:copy", -2400, &copy);
    for i in 0..Routes::MAX_STORED_ROUTES as i32 {
        routes = Routes::updated(&routes, &format!("usb:amp-{i}"), -100 - i, &copy);
    }
    assert!(!routes.contains_key("usb:copy"));
}

#[test]
fn a_table_that_cannot_be_read_in_full_fails_quiet() {
    let good = Routes::encode(
        &levels(&[("usb:cx31993", -1800), ("bluetooth:buds", -600)]),
        &none(),
    );
    // One line written by a later version: its key cannot be read here, its level still can.
    let damaged = format!("{good}\nv2|62746c65|-2100|x|y");
    let decoded = Routes::decode_checked(Some(&damaged));
    assert!(decoded.damaged);
    assert_eq!(Some(-2100), decoded.lowest_seen);
    assert!(!Routes::decode_checked(Some(&good)).damaged);
    assert!(
        !Routes::decode_checked(None).damaged,
        "nothing stored is a fresh install, not damage"
    );

    let stored = store(Some(damaged));
    let table = table(&stored);
    assert_eq!(
        -1800,
        table.level_for(Some(Usb), "usb:cx31993"),
        "what reads keeps its level"
    );
    assert_eq!(-600, table.level_for(Some(Bluetooth), "bluetooth:buds"));
    assert_eq!(
        -2100,
        table.level_for(Some(Bluetooth), "bluetooth:the lost one"),
        "never 0 dB for what was lost"
    );
    assert_eq!(-2100, table.level_for(Some(Other), "other:dock"));
    assert_eq!(
        -2100,
        table.level_for(None, Routes::DEFAULT_KEY),
        "an output that cannot be named either"
    );
    assert_eq!(
        -2100,
        table.level_for(Some(Usb), "usb:new"),
        "below what a new DAC would inherit"
    );
    assert_eq!(
        0,
        table.level_for(Some(Speaker), "speaker"),
        "the phone's own speaker is no risk"
    );

    // The floor outlives the first write and a restart, and the output that started at it
    // remembers it.
    let mut table = table;
    assert_eq!(
        -2100,
        table.enter(Some(Bluetooth), "bluetooth:the lost one")
    );
    assert!(
        !Routes::decode_checked(stored.borrow().as_deref()).damaged,
        "what is written again reads in full"
    );
    let mut reopened = self::table(&stored);
    assert_eq!(
        -2100,
        reopened.level_for(Some(Bluetooth), "bluetooth:another")
    );
    assert_eq!(
        -2100,
        reopened.level_for(Some(Bluetooth), "bluetooth:the lost one")
    );
    assert_eq!(
        -300,
        reopened.set("bluetooth:another", -300),
        "by hand the listener sets whatever they want"
    );
    assert_eq!(
        -300,
        reopened.level_for(Some(Bluetooth), "bluetooth:another")
    );

    // Nothing readable at all: the quietest setting, for every output but the speaker.
    let garbage = fixed(Some("\u{0000}\u{0001} not a table"));
    assert_eq!(
        SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS,
        garbage.level_for(Some(Usb), "usb:cx31993")
    );
    assert_eq!(0, garbage.level_for(Some(Speaker), "speaker"));
}

#[test]
fn a_reload_that_cannot_be_read_keeps_the_last_good_table() {
    let stored = store(Some(Routes::encode(
        &levels(&[("usb:cx31993", -1800)]),
        &none(),
    )));
    let mut table = table(&stored);
    *stored.borrow_mut() = Some("v1|zz|".to_string());
    table.reload();
    assert_eq!(&levels(&[("usb:cx31993", -1800)]), table.snapshot());
    assert_eq!(
        0,
        table.level_for(Some(Bluetooth), "bluetooth:buds"),
        "the good table is whole: no floor"
    );
}

#[test]
fn a_backup_carries_only_hand_set_levels_and_a_restore_never_raises_one() {
    let stored = store(None);
    let mut old = table(&stored);
    old.set("usb:cx31993", -1800);
    old.set("bluetooth:наушники; a=b|c,d", -600);
    old.set("speaker", 0);
    old.enter(Some(Wired), "wired");
    let backup = old.export_hand_set().unwrap();
    assert!(
        backup.chars().all(|c| "0123456789abcdef:,-".contains(c)),
        "nothing that could end a field or a key list: {backup}"
    );
    assert_eq!(
        levels(&[
            ("usb:cx31993", -1800),
            ("bluetooth:наушники; a=b|c,d", -600),
            ("speaker", 0),
        ]),
        Routes::decode_portable(Some(&backup)),
        "the inherited copy stays behind"
    );
    assert_eq!(
        None,
        fixed(None).export_hand_set(),
        "nothing set: nothing to carry"
    );

    let fresh = store(None);
    let mut table = self::table(&fresh);
    table.set("usb:cx31993", -2400);
    table.set("speaker", -300);
    table.set("bluetooth:car", -100);
    table.merge_lowest(Some(&backup));
    assert_eq!(
        Some(-2400),
        table.snapshot().get("usb:cx31993"),
        "the stored level is lower: it stays"
    );
    assert_eq!(
        Some(-300),
        table.snapshot().get("speaker"),
        "a restore never raises a level"
    );
    assert_eq!(
        Some(-600),
        table.snapshot().get("bluetooth:наушники; a=b|c,d"),
        "an output only the backup knows comes in"
    );
    assert_eq!(Some(-100), table.snapshot().get("bluetooth:car"));
    assert_eq!(
        Some("bluetooth:car"),
        table.snapshot().last_key(),
        "what was used here stays the most recent"
    );

    // A level the backup holds lower replaces a stored one, an inherited one included, and is
    // then hand-set.
    let third = store(None);
    let mut inheriting = self::table(&third);
    inheriting.set("wired", -900);
    assert_eq!(-900, inheriting.enter(Some(Usb), "usb:cx31993"));
    assert!(inheriting.is_inherited("usb:cx31993"));
    inheriting.merge_lowest(Some(&backup));
    assert_eq!(Some(-1800), inheriting.snapshot().get("usb:cx31993"));
    assert!(!inheriting.is_inherited("usb:cx31993"));
    assert_eq!(Some(-900), inheriting.snapshot().get("wired"));

    // The floor of a damaged table belongs to the install that lost its levels, not to a backup.
    let broken = store(Some(damaged_payload()));
    let mut floored = self::table(&broken);
    floored.set("wired", -400);
    assert_eq!(Some(-2100), floored.snapshot().get(Routes::QUIET_FLOOR_KEY));
    assert_eq!(
        levels(&[("usb:cx31993", -1800), ("wired", -400)]),
        Routes::decode_portable(floored.export_hand_set().as_deref())
    );

    // What does not read is skipped; what reads still counts.
    assert_eq!(
        levels(&[("usb", -500)]),
        Routes::decode_portable(Some("zz:1,757362:-500,757362,:-3,7573:x"))
    );
    table.merge_lowest(Some("not a backup"));
    assert_eq!(Some(-2400), table.snapshot().get("usb:cx31993"));
}

#[test]
fn an_output_only_the_backup_knows_comes_in_no_louder_than_it_would_have_started_here() {
    // This device never met the dongle: it would have started at the level set for the jack.
    let stored = store(None);
    let mut table = table(&stored);
    table.set("wired", -2400);
    assert_eq!(-2400, table.level_for(Some(Usb), "usb:cx31993"));
    table.merge_lowest(Some(&portable(&[
        ("usb:cx31993", 0),
        ("usb:quiet", -2700),
        ("bluetooth:buds", -600),
    ])));
    assert_eq!(
        -2400,
        table.level_for(Some(Usb), "usb:cx31993"),
        "a restore never makes an output louder"
    );
    assert!(
        table.is_inherited("usb:cx31993"),
        "the level is this phone's, not one set for the dongle"
    );
    assert_eq!(
        -2700,
        table.level_for(Some(Usb), "usb:quiet"),
        "a lower level of the backup is taken"
    );
    assert!(!table.is_inherited("usb:quiet"));
    assert_eq!(
        -600,
        table.level_for(Some(Bluetooth), "bluetooth:buds"),
        "nothing here said otherwise"
    );
    assert_eq!(
        levels(&[
            ("wired", -2400),
            ("usb:quiet", -2700),
            ("bluetooth:buds", -600)
        ]),
        Routes::decode_portable(table.export_hand_set().as_deref()),
        "the capped level is not passed on as hand-set"
    );

    // After a damaged table nothing but the speaker comes in above its floor.
    let broken = store(Some(damaged_payload()));
    let mut floored = self::table(&broken);
    floored.merge_lowest(Some(&portable(&[
        ("bluetooth:buds", 0),
        ("speaker", 0),
        ("default", -300),
        ("other:dock", -2500),
    ])));
    assert_eq!(-2100, floored.level_for(Some(Bluetooth), "bluetooth:buds"));
    assert_eq!(0, floored.level_for(Some(Speaker), "speaker"));
    assert_eq!(Some(-2100), floored.snapshot().get(Routes::DEFAULT_KEY));
    assert_eq!(-2500, floored.level_for(Some(Other), "other:dock"));
    assert_eq!(Some(-2100), floored.snapshot().get(Routes::QUIET_FLOOR_KEY));
}

#[test]
fn a_backup_names_only_outputs_of_a_known_kind_and_never_pushes_out_a_level_of_this_phone() {
    // A file anyone can write: no floor, no kind made up to be "the lowest of its kind".
    let mut hostile: Vec<(String, i32)> = (0..64).map(|i| (format!("k{i}:x"), -100)).collect();
    hostile.push(("floor".to_string(), -3000));
    hostile.push(("usb:real".to_string(), -900));
    hostile.push(("default".to_string(), -200));
    let hostile = Routes::encode_portable(&RouteLevels::from_pairs(hostile), &none());
    assert_eq!(
        levels(&[("usb:real", -900), ("default", -200)]),
        Routes::decode_portable(Some(&hostile))
    );

    let stored = store(None);
    let mut table = table(&stored);
    table.set("bluetooth:buds", -2000);
    table.set("bluetooth:car", -3000);
    table.set("usb:dac", -1800);
    table.merge_lowest(Some(&hostile));
    assert_eq!(-2000, table.level_for(Some(Bluetooth), "bluetooth:buds"));
    assert_eq!(None, table.snapshot().get(Routes::QUIET_FLOOR_KEY));
    assert_eq!(5, table.snapshot().len());

    // A full table takes only what there is room for, the backup's most recent first; its own
    // levels all stay.
    let full = store(None);
    let mut crowded = self::table(&full);
    for i in 0..62 {
        crowded.set(&format!("bluetooth:own-{i}"), -100 - i);
    }
    let before = crowded.snapshot().clone();
    crowded.merge_lowest(Some(&portable(&[
        ("bluetooth:a", -3000),
        ("bluetooth:b", -2900),
        ("bluetooth:c", -2800),
        ("bluetooth:own-0", -500),
    ])));
    assert_eq!(64, crowded.snapshot().len());
    for (key, level) in before.iter() {
        if key != "bluetooth:own-0" {
            assert_eq!(Some(level), crowded.snapshot().get(key), "{key}");
        }
    }
    assert_eq!(
        Some(-500),
        crowded.snapshot().get("bluetooth:own-0"),
        "a level both know still takes the lower"
    );
    assert_eq!(None, crowded.snapshot().get("bluetooth:a"));
    assert_eq!(Some(-2900), crowded.snapshot().get("bluetooth:b"));
    assert_eq!(Some(-2800), crowded.snapshot().get("bluetooth:c"));
}

#[test]
fn a_damaged_line_without_its_level_holds_every_lost_output_at_the_quietest_setting() {
    // The line of the DAC was cut after its key: the Bluetooth line says nothing about it.
    let cut = Routes::encode(&levels(&[("bluetooth:buds", 0)]), &none()) + "\nv1|7573623a646163";
    let decoded = Routes::decode_checked(Some(&cut));
    assert!(decoded.damaged);
    assert_eq!(
        Some(SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS),
        decoded.lowest_seen
    );
    let table = fixed(Some(&cut));
    assert_eq!(
        SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS,
        table.level_for(Some(Usb), "usb:dac")
    );
    assert_eq!(
        0,
        table.level_for(Some(Bluetooth), "bluetooth:buds"),
        "what reads keeps its level"
    );
}

#[test]
fn half_a_surrogate_pair_in_a_name_still_makes_a_key_that_reads_back() {
    // A Rust string cannot hold "Buds \uD83C"; the name as a platform layer decoding UTF-16
    // lossily would hand it over (U+FFFD in place of the half pair) must still read back.
    let units: Vec<u16> = "Buds ".encode_utf16().chain([0xD83C]).collect();
    let name = String::from_utf16_lossy(&units);
    let key = key(Bluetooth, &name);
    let stored = Routes::encode(&levels(&[(key.as_str(), -700)]), &none());
    assert_eq!(
        levels(&[(key.as_str(), -700)]),
        Routes::decode(Some(&stored))
    );
}

#[test]
fn a_restore_never_lifts_an_output_above_the_level_waiting_for_the_first_output_to_come() {
    // A level was set while no output could be named: whatever non-speaker output comes first
    // takes it.
    let stored = store(None);
    let mut table = table(&stored);
    table.set(Routes::DEFAULT_KEY, -2400);
    assert_eq!(-2400, table.level_for(Some(Bluetooth), "bluetooth:airpods"));
    table.merge_lowest(Some(&portable(&[("bluetooth:airpods", 0), ("speaker", 0)])));
    assert_eq!(-2400, table.level_for(Some(Bluetooth), "bluetooth:airpods"));
    assert_eq!(-2400, table.enter(Some(Bluetooth), "bluetooth:airpods"));
    assert_eq!(
        0,
        table.level_for(Some(Speaker), "speaker"),
        "the speaker never took that level"
    );

    let second = store(None);
    let mut with_jack = self::table(&second);
    with_jack.set("wired", -300);
    with_jack.set(Routes::DEFAULT_KEY, -2400);
    with_jack.merge_lowest(Some(&portable(&[("usb:x", -600)])));
    assert_eq!(-2400, with_jack.level_for(Some(Usb), "usb:x"));
    assert!(
        !with_jack.is_inherited("usb:x"),
        "the level set by hand for the first output to come is its own"
    );

    // Set by hand, that level is handed on as it would have been without the restore.
    fn second_dongle(restore: Option<&str>) -> i32 {
        let text = store(None);
        let mut third = self::table(&text);
        third.set(Routes::DEFAULT_KEY, -3000);
        if let Some(restore) = restore {
            third.merge_lowest(Some(restore));
        }
        assert_eq!(-3000, third.enter(Some(Wired), "wired"));
        third.enter(Some(Bluetooth), "bluetooth:buds");
        third.enter(Some(Usb), "usb:cx31993")
    }
    assert_eq!(-3000, second_dongle(None));
    assert_eq!(
        -3000,
        second_dongle(Some(&portable(&[("wired", -100)]))),
        "no louder with the backup than without"
    );
}

#[test]
fn a_backup_key_no_output_could_own_is_not_taken_and_the_table_never_writes_a_line_it_would_call_damage(
) {
    let mut not_text = b"bluetooth:".to_vec();
    not_text.extend(std::iter::repeat_n(0xffu8, 180));
    let not_text = hex_of(&not_text);
    let too_long =
        hex_of(format!("usb:{}", "a".repeat(Routes::MAX_NAME_CODE_POINTS + 1)).as_bytes());
    let longest = format!("usb:{}", "🎧".repeat(Routes::MAX_NAME_CODE_POINTS));
    let mut not_utf8 = b"bluetooth:".to_vec();
    not_utf8.extend([0xff, 0xfe]);
    let crafted = [
        format!("{not_text}:0"),
        format!("{too_long}:-100"),
        hex_of(b"usb:") + ":-3000",
        hex_of(b"speaker:x") + ":-3000",
        hex_of(b"default:x") + ":-3000",
        // Short enough to pass as a name, but no text: it would not read back the same.
        hex_of(&not_utf8) + ":0",
        // Not as key_for writes a name: capitals, a blank in front, two in a row, a tab, one at
        // the end of a short name.
        hex_of(b"usb:ABC") + ":-3000",
        hex_of(b"usb: x") + ":-3000",
        hex_of(b"usb:a  b") + ":-3000",
        hex_of(b"usb:a\tb") + ":-3000",
        hex_of(b"usb:x ") + ":-3000",
        // The same, one rule at a time: a capital anywhere, each other blank, a blank that is not
        // a space at either end, and a name of 65 characters that are two units each.
        hex_of(b"usb:xZ") + ":-3000",
        hex_of(b"usb:a\nb") + ":-3000",
        hex_of("usb:a\u{000B}b".as_bytes()) + ":-3000",
        hex_of("usb:a\u{000C}b".as_bytes()) + ":-3000",
        hex_of(b"usb:a\rb") + ":-3000",
        hex_of("usb:\u{00A0}x".as_bytes()) + ":-3000",
        hex_of("usb:x\u{00A0}".as_bytes()) + ":-3000",
        hex_of(format!("{longest}🎧").as_bytes()) + ":-3000",
        hex_of(longest.as_bytes()) + ":-700",
        hex_of(b"usb:j").to_uppercase() + ":-200",
    ]
    .join(",");
    assert_eq!(
        levels(&[(longest.as_str(), -700), ("usb:j", -200)]),
        Routes::decode_portable(Some(&crafted))
    );
    // What key_for itself makes is taken, a name cut at full length after a blank included.
    let cut_after_blank = key(Usb, &format!("{} tail", "a".repeat(63)));
    assert!(cut_after_blank.ends_with(' '));
    let mut odd: Vec<String> = [
        "Anna's AirPods  Pro",
        "\u{041d}\u{0430}\u{0443}\u{0448}\u{043d}\u{0438}\u{043a}\u{0438} 🎧",
        "dac:384k|hifi",
        "  JBL\tGO  ",
    ]
    .iter()
    .map(|name| key(Bluetooth, name))
    .collect();
    odd.push(cut_after_blank);
    let own = Routes::encode_portable(
        &RouteLevels::from_pairs(odd.iter().map(|k| (k.clone(), -500))),
        &none(),
    );
    assert_eq!(
        odd.iter().cloned().collect::<HashSet<_>>(),
        Routes::decode_portable(Some(&own))
            .keys()
            .map(str::to_string)
            .collect::<HashSet<_>>()
    );

    let stored = store(None);
    let mut table = table(&stored);
    table.set("usb:iems", -2400);
    table.set("bluetooth:car", 0);
    table.merge_lowest(Some(&crafted));
    assert!(
        !Routes::decode_checked(stored.borrow().as_deref()).damaged,
        "what was written reads in full at the next start"
    );
    let reopened = self::table(&stored);
    assert_eq!(
        0,
        reopened.level_for(Some(Bluetooth), "bluetooth:new"),
        "no floor came of it"
    );
    assert_eq!(
        -2400,
        reopened.level_for(Some(Usb), "usb:new"),
        "and no level nobody can raise"
    );

    // Whatever a key is, a line the next start would not read is never written.
    let written = Routes::encode(
        &levels(&[
            (format!("usb:{}", "a".repeat(600)).as_str(), -100),
            ("wired", -200),
        ]),
        &none(),
    );
    let read = Routes::decode_checked(Some(&written));
    assert!(!read.damaged);
    assert_eq!(levels(&[("wired", -200)]), read.levels);

    // Of more pairs than the table holds, the last ones; a key named twice counts where it was
    // named last.
    let mut many: Vec<(String, i32)> = (0..100)
        .map(|i| (format!("bluetooth:d{i}"), -100 - i))
        .collect();
    many.push(("bluetooth:d3".to_string(), -50));
    let joined = many
        .iter()
        .map(|(key, level)| format!("{}:{level}", hex_of(key.as_bytes())))
        .collect::<Vec<_>>()
        .join(",");
    let kept = Routes::decode_portable(Some(&joined));
    assert_eq!(64, kept.len());
    assert_eq!(Some("bluetooth:d3"), kept.last_key());
    assert_eq!(
        Some(-103),
        kept.get("bluetooth:d3"),
        "the lower of its two levels"
    );
    assert_eq!(None, kept.get("bluetooth:d0"));
    assert_eq!(Some(-199), kept.get("bluetooth:d99"));
}

#[test]
fn a_level_nobody_set_stays_not_its_own_when_it_moves_to_the_first_output() {
    let broken = store(Some(damaged_payload()));
    let mut table = table(&broken);
    assert_eq!(
        -2100,
        table.enter(None, Routes::DEFAULT_KEY),
        "no output could be named: the floor"
    );
    assert_eq!(-2100, table.enter(Some(Bluetooth), "bluetooth:buds"));
    assert!(table.is_inherited("bluetooth:buds"));
    assert_eq!(
        levels(&[("usb:cx31993", -1800)]),
        Routes::decode_portable(table.export_hand_set().as_deref())
    );

    // Nor does a restore make it an output's own, while it still waits for the first output or
    // after it moved: an output only the backup knows starts at that floor here.
    let again = store(Some(damaged_payload()));
    let mut waiting = self::table(&again);
    assert_eq!(-2100, waiting.enter(None, Routes::DEFAULT_KEY));
    let restore = portable(&[("usb:new", -300)]);
    waiting.merge_lowest(Some(&restore));
    assert_eq!(-2100, waiting.level_for(Some(Usb), "usb:new"));
    assert!(waiting.is_inherited("usb:new"));
    table.merge_lowest(Some(&restore));
    assert_eq!(-2100, table.level_for(Some(Usb), "usb:new"));
    assert!(table.is_inherited("usb:new"));
}

#[test]
fn the_floor_of_a_damaged_table_is_nobodys_level_also_under_a_level_set_for_the_first_output() {
    // A level set by hand for the first output, above the floor: the output starts at the floor,
    // which nobody set, and a backup must not carry it as this output's level.
    let above_store = store(Some(damaged_payload()));
    let mut above = table(&above_store);
    assert_eq!(-2100, above.enter(None, Routes::DEFAULT_KEY));
    above.set(Routes::DEFAULT_KEY, -600);
    assert_eq!(-2100, above.enter(Some(Bluetooth), "bluetooth:buds"));
    assert!(above.is_inherited("bluetooth:buds"));
    assert_eq!(
        levels(&[("usb:cx31993", -1800)]),
        Routes::decode_portable(above.export_hand_set().as_deref())
    );

    // Set below the floor, it is the listener's word and the output's own.
    let below_store = store(Some(damaged_payload()));
    let mut below = table(&below_store);
    below.enter(None, Routes::DEFAULT_KEY);
    below.set(Routes::DEFAULT_KEY, -2700);
    assert_eq!(-2700, below.enter(Some(Bluetooth), "bluetooth:buds"));
    assert!(!below.is_inherited("bluetooth:buds"));
    assert_eq!(
        Some(-2700),
        Routes::decode_portable(below.export_hand_set().as_deref()).get("bluetooth:buds")
    );
}

#[test]
fn a_level_set_by_hand_for_the_first_output_is_not_lost_where_that_output_starts_lower_still() {
    // The level waiting for the first output is the listener's word. Taken by an output that
    // would have started lower anyway (here through a restored backup), it must still hold for
    // the outputs after it.
    fn wired_afterwards(restore: Option<&str>) -> i32 {
        let text = store(None);
        let mut table = table(&text);
        table.set(Routes::DEFAULT_KEY, -1200);
        if let Some(restore) = restore {
            table.merge_lowest(Some(restore));
        }
        table.enter(Some(Usb), "usb:b");
        assert!(!table.is_inherited("usb:b"));
        table.set("usb:a", 0);
        table.enter(Some(Wired), "wired")
    }
    assert_eq!(-1200, wired_afterwards(None));
    assert!(wired_afterwards(Some(&portable(&[("usb:a", -2400)]))) <= -1200);

    // Equal to what the output would have started at, it is the output's own just the same.
    let second = store(None);
    let mut tie = table(&second);
    tie.set("usb:a", -900);
    tie.set(Routes::DEFAULT_KEY, -900);
    assert_eq!(-900, tie.enter(Some(Usb), "usb:b"));
    assert!(!tie.is_inherited("usb:b"));
}

#[test]
fn a_name_is_cleaned_of_the_same_blanks_on_every_platform() {
    // Each of the six blanks, alone or in a run, becomes one space; nothing else does (a no-break
    // space stays).
    assert_eq!("usb:a b", key(Usb, "A \t\n\u{000B}\u{000C}\rB"));
    for blank in " \t\n\u{000B}\u{000C}\r".chars() {
        assert_eq!("usb:a b", key(Usb, &format!("a{blank}b")));
    }
    let no_break = key(Usb, "a\u{00A0}\u{00A0}b");
    assert_eq!("usb:a\u{00A0}\u{00A0}b", no_break);
    assert_eq!(
        levels(&[(no_break.as_str(), -500)]),
        Routes::decode_portable(Some(&portable(&[(no_break.as_str(), -500)])))
    );
}
