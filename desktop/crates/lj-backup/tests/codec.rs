// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/LocalBackupTest.kt — the codec's tests, one Rust test
// for each Kotlin test of the same name.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use common::*;
use lj_backup::codec::{self, BackupListen, BackupPlaylist, Snapshot, TrackReference};
use lj_backup::eq_presets::{self, CustomEqualizerPreset};
use lj_backup::kt;
use lj_backup::settings::*;
use lj_history::{ListenOrigin, ListenStart, PickSurface};
use lj_library::{AlbumSort, SongSort, SongSortDirection};

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

fn fails(text: &str) -> String {
    match codec::decode(text) {
        Ok(_) => panic!("decoded: {}", &text[..text.len().min(200)]),
        Err(e) => e.0,
    }
}

/// The look's key list of the "K" record.
pub fn look_of(encoded: &str) -> String {
    let record = encoded.lines().find(|l| l.starts_with("K\t")).unwrap();
    let fields: Vec<&str> = record.split('\t').collect();
    assert_eq!(fields.len(), 3);
    kt::payload_hex_decode(&fields[1][1..]).unwrap()
}

/// `encoded` with its "K" record made by `rewrite(look, style)`.
pub fn with_look(encoded: &str, rewrite: impl Fn(&str, &str) -> String) -> String {
    encoded
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("K\t") {
                let (look, style) = rest.split_once('\t').unwrap();
                rewrite(&kt::payload_hex_decode(&look[1..]).unwrap(), style)
            } else {
                line.to_owned()
            }
        })
        .map(|line| line + "\n")
        .collect()
}

fn k_record(look: &str, style: &str) -> String {
    format!("K\ts{}\t{style}", kt::hex(look))
}

#[test]
fn backup_rejects_mismatched_chronology_and_reads_legacy_playlist_order() {
    let a = titled("a", "A");
    let b = titled("b", "B");
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![reference(&a), reference(&b)];
    snapshot.playlists = vec![BackupPlaylist {
        added_track_reference_ids: refs(&["a", "b"]),
        ..BackupPlaylist::new("p", "Mix", 1, ids(&["b", "a"]))
    }];
    assert_eq!(
        snapshot,
        codec::decode(&codec::encode(&snapshot).unwrap()).unwrap()
    );
    let mut v9 = snapshot.clone();
    v9.format_version = 9;
    assert!(codec::encode(&v9).is_err());
    let encoded = codec::encode(&snapshot).unwrap();
    for broken in [
        encoded.replace("P\ts70\ts4d6978\t1\t0\t2", "P\ts70\ts4d6978\t1\t0\t3"),
        encoded.replace("\ts62\ts61\ts61\ts62", "\ts62\ts61\ts61\ts61"),
    ] {
        assert_ne!(broken, encoded);
        fails(&broken);
    }
    let mut legacy = snapshot.clone();
    legacy.format_version = 9;
    legacy.playlists = vec![BackupPlaylist::new("p", "Mix", 1, ids(&["b", "a"]))];
    assert_eq!(
        refs(&["b", "a"]),
        codec::decode(&codec::encode(&legacy).unwrap())
            .unwrap()
            .playlists[0]
            .added_track_reference_ids
    );
}

#[test]
fn codec_round_trips_unicode_delimiters_and_every_section() {
    let id = "file:\nКИНО\t1";
    let mut settings = BackupSettings::phone_defaults();
    settings.theme_mode = ThemeMode::Dark;
    settings.start_page = StartPage::ForYou;
    settings.track_color_mode = TrackColorMode::Smart;
    settings.smart_queue_length = 40;
    settings.save_listening_history = false;
    settings.remember_searches = true;
    settings.include_novelty_mixes = true;
    settings.normalize_volume = true;
    settings.crossfade_seconds = 7;
    settings.page_layout = PageLayout::default()
        .with_page_enabled(StartPage::Map, true)
        .with_page_enabled(StartPage::Genres, false)
        .move_page(StartPage::Albums, -4);
    settings.artist_variety = 4;
    settings.song_sort = SortChoice::new(SongSort::Recent, ASC);
    settings.album_sort = SortChoice::new(AlbumSort::Artist, DESC);
    settings.artist_album_sort = SortChoice::new(AlbumSort::Title, DESC);
    settings.group_sort_orders = GroupSortOrders {
        genres: DESC,
        ..GroupSortOrders::default()
    };
    let mut snapshot = Snapshot::empty(1_234, settings);
    snapshot.tracks = vec![TrackReference {
        original_id: id.into(),
        title: Some("Группа\nкрови".into()),
        artist: Some("КИНО | Kino".into()),
        album: None,
        duration_ms: Some(286_000),
    }];
    snapshot.playlists = vec![BackupPlaylist {
        include_in_smart: true,
        ..BackupPlaylist::new("mix\t1", "Для дороги\n🚗", 1_000, ids(&[id]))
    }];
    snapshot.listening_history = vec![BackupListen {
        track_reference_id: id.into(),
        started_at_ms: 1_100,
        played_ms: 280_000,
        track_duration_ms: Some(286_000),
        completed: true,
        skipped: false,
        shuffle_mode: Some("SMART\tlocal".into()),
        listened_ms: Some(275_000),
        origin: None,
    }];
    snapshot.recent_searches = ids(&["русский рок\n80-е"]);
    snapshot.hidden_track_reference_ids.insert(id.into());
    snapshot
        .smart_excluded_track_reference_ids
        .insert(id.into());
    snapshot
        .smart_excluded_artists
        .insert("Не предлагать\tсейчас".into());

    let encoded = codec::encode(&snapshot).unwrap();

    assert_eq!(snapshot, codec::decode(&encoded).unwrap());
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    assert!(
        !encoded.contains("Группа крови"),
        "User strings must be safely encoded"
    );
}

#[test]
fn group_order_is_not_written_before_version_eight() {
    // The codec half of groupOrderSurvivesBackupRestoreAndVersionSevenDefaultsToAscending.
    let mut legacy = empty_snapshot();
    legacy.format_version = 7;
    let encoded = codec::encode(&legacy).unwrap();
    assert!(!encoded.lines().any(|l| l.starts_with("G\t")));
    legacy.settings.group_sort_orders = GroupSortOrders {
        artists: DESC,
        genres: DESC,
        folders: ASC,
    };
    assert!(codec::encode(&legacy).is_err());
}

#[test]
fn saved_equalizer_presets_round_trip_in_the_codec_and_a_foreign_value_is_ignored() {
    let base = empty_snapshot();
    let presets = vec![CustomEqualizerPreset::new("A", vec![0; 10], 1000)];
    for value in [None, Some(Vec::new()), Some(presets.clone())] {
        let mut snapshot = base.clone();
        snapshot.settings.custom_equalizer_presets = value;
        assert_eq!(
            snapshot,
            codec::decode(&codec::encode(&snapshot).unwrap()).unwrap()
        );
    }
    let mut snapshot = base.clone();
    snapshot.settings.custom_equalizer_presets = Some(presets);
    let encoded = codec::encode(&snapshot).unwrap();
    let foreign = with_look(&encoded, |look, style| {
        k_record(&look.replace(";eq_presets=", ";eq_presets=ZZ;x="), style)
    });
    assert_eq!(
        None,
        codec::decode(&foreign)
            .unwrap()
            .settings
            .custom_equalizer_presets
    );
}

#[test]
fn the_marked_folders_round_trip_in_the_codec() {
    let base = empty_snapshot();
    let two: BTreeSet<String> = ["external_primary:Music/Live", ":Imported/Live"]
        .map(String::from)
        .into();
    for folders in [None, Some(BTreeSet::new()), Some(two)] {
        let mut snapshot = base.clone();
        snapshot.settings.album_folders = folders;
        assert_eq!(
            snapshot,
            codec::decode(&codec::encode(&snapshot).unwrap()).unwrap()
        );
    }
    // Before the look record existed there is nowhere to carry them.
    let mut legacy = base.clone();
    legacy.format_version = 10;
    legacy.settings.album_folders = Some(["external_primary:Music".to_string()].into());
    assert_eq!(
        None,
        codec::decode(&codec::encode(&legacy).unwrap())
            .unwrap()
            .settings
            .album_folders
    );
}

#[test]
fn only_a_well_formed_line_of_output_levels_enters_or_leaves_a_backup() {
    let base = empty_snapshot();
    for levels in [
        None,
        Some("7573623a63783331393933:-1800"),
        Some("757362:-600,7769726564:-2400"),
    ] {
        let mut snapshot = base.clone();
        snapshot.settings.output_levels = levels.map(String::from);
        assert_eq!(
            snapshot,
            codec::decode(&codec::encode(&snapshot).unwrap()).unwrap()
        );
    }
    // A line that could end its pair, the key list or the field never gets into the file.
    let long = "7".repeat(64 * 1024 + 1);
    for hostile in [
        "",
        "757362:-600;smart=false",
        "757362:-600\tx",
        "usb:-600",
        &long,
    ] {
        let mut snapshot = base.clone();
        snapshot.settings.output_levels = Some(hostile.to_string());
        snapshot.settings.smart_enabled = Some(true);
        let decoded = codec::decode(&codec::encode(&snapshot).unwrap())
            .unwrap()
            .settings;
        assert_eq!(
            None,
            decoded.output_levels,
            "{}",
            &hostile[..hostile.len().min(40)]
        );
        assert_eq!(Some(true), decoded.smart_enabled);
    }
    // Nor is one read from a file written by something else.
    let mut snapshot = base.clone();
    snapshot.settings.output_levels = Some("757362:-600".into());
    let written = codec::encode(&snapshot).unwrap();
    let tampered = with_look(&written, |look, style| {
        k_record(
            &look.replace("output_levels=757362:-600", "output_levels=USB:+600"),
            style,
        )
    });
    assert_eq!(
        None,
        codec::decode(&tampered).unwrap().settings.output_levels
    );
    // Before the look record existed there is nowhere to carry them.
    let mut legacy = snapshot.clone();
    legacy.format_version = 10;
    assert_eq!(
        None,
        codec::decode(&codec::encode(&legacy).unwrap())
            .unwrap()
            .settings
            .output_levels
    );
}

#[test]
fn appearance_round_trips_in_the_codec_and_rejects_invalid_duplicate_and_premature_records() {
    let mut snapshot = empty_snapshot();
    snapshot.settings.track_color_mode = TrackColorMode::Custom;
    snapshot.settings.appearance = Appearance {
        custom_accent: *CUSTOM_ACCENT_PALETTE.last().unwrap(),
        shape: ShapeStyle::Soft,
        ..Appearance::default()
    };
    snapshot.settings.page_header_style = PageHeaderStyle::Neighbours;
    let encoded = codec::encode(&snapshot).unwrap();
    assert_eq!(snapshot, codec::decode(&encoded).unwrap());

    let record = encoded.lines().find(|l| l.starts_with("K\t")).unwrap();
    let fields: Vec<&str> = record.split('\t').collect();
    for bad in [
        format!("K\t{}", fields[1]),
        format!("K\ts{}\tdots", kt::hex("not an appearance")),
        "K\tsnot-hex\tdots".to_string(),
        format!("{record}\n{record}"),
    ] {
        fails(&encoded.replace(record, &bad));
    }
    fails(&encoded.replacen("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t10", 1));
    let mut odd = snapshot.clone();
    odd.settings.appearance = Appearance {
        album_columns: 7,
        ..Appearance::default()
    };
    assert!(codec::encode(&odd).is_err());
}

#[test]
fn appearance_from_another_build_restores_field_by_field() {
    let encoded = codec::encode(&empty_snapshot()).unwrap();
    let record = encoded.lines().find(|l| l.starts_with("K\t")).unwrap();
    let foreign = "LJAP1|black=true;font=serif;previous=false;accent=ff123456;shape=sharp";
    let decoded = codec::decode(&encoded.replace(record, &k_record(foreign, "tabs"))).unwrap();
    assert_eq!(
        Appearance {
            pure_black: true,
            shape: ShapeStyle::Sharp,
            ..Appearance::default()
        },
        decoded.settings.appearance
    );
    assert_eq!(PageHeaderStyle::Tabs, decoded.settings.page_header_style);
    let later = codec::decode(&encoded.replace(record, &k_record(foreign, "carousel3d"))).unwrap();
    assert_eq!(PageHeaderStyle::Dots, later.settings.page_header_style);
}

#[test]
fn group_order_rejects_invalid_duplicate_and_premature_records() {
    let encoded = codec::encode(&empty_snapshot()).unwrap();
    let record = "G\tASCENDING,ASCENDING,ASCENDING";
    assert!(encoded.contains(record));
    for bad in [
        "G\tASCENDING".to_string(),
        "G\tDESCENDING,unknown,ASCENDING".to_string(),
        format!("{record}\n{record}"),
    ] {
        fails(&encoded.replace(record, &bad));
    }
    fails(&encoded.replacen("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t7", 1));
}

#[test]
fn codec_imports_v1_playlists_as_not_opted_in() {
    let mut legacy = empty_snapshot();
    legacy.format_version = 1;
    legacy.playlists = vec![BackupPlaylist::new("legacy", "Legacy mix", 2, ids(&[]))];
    let decoded = codec::decode(&codec::encode(&legacy).unwrap()).unwrap();
    assert_eq!(1, decoded.format_version);
    assert!(!decoded.playlists[0].include_in_smart);
}

#[test]
fn codec_reads_a_frozen_historical_v1_playlist_fixture() {
    let fixture = "LATENTJAM-LOCAL-BACKUP\t1\n\
        C\t1\n\
        S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\n\
        P\ts6c6567616379\ts4c6567616379206d6978\t2\n";
    let decoded = codec::decode(fixture).unwrap();
    assert_eq!(1, decoded.format_version);
    assert_eq!("legacy", &*decoded.playlists[0].id);
    assert_eq!("Legacy mix", &*decoded.playlists[0].name);
    assert!(!decoded.playlists[0].include_in_smart);
    assert!(!decoded.settings.include_novelty_mixes);
    assert!(!decoded.settings.normalize_volume);
    assert_eq!(0, decoded.settings.crossfade_seconds);
    assert!(decoded.listening_history.is_empty());
}

#[test]
fn artist_variety_is_a_v6_record_that_older_backups_cannot_carry() {
    let v5 = "LATENTJAM-LOCAL-BACKUP\t5\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n";
    assert_eq!(
        DEFAULT_ARTIST_VARIETY,
        codec::decode(v5).unwrap().settings.artist_variety
    );
    fails(&format!("{v5}V\t3\n"));
    let v6 = v5.replacen("\t5\n", "\t6\n", 1);
    assert_eq!(
        3,
        codec::decode(&format!("{v6}V\t3\n"))
            .unwrap()
            .settings
            .artist_variety
    );
    fails(&format!("{v6}V\t9\n"));
    fails(&format!("{v6}V\t3\nV\t3\n"));
}

#[test]
fn sort_orders_arrived_with_the_v7_bump_while_an_interim_v6_file_still_reads() {
    let v5 = "LATENTJAM-LOCAL-BACKUP\t5\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n";
    let sorts = "O\ttitle:ascending\trecent:descending\tyear:ascending\n";
    fails(&format!("{v5}{sorts}"));
    let mut base = empty_snapshot();
    base.format_version = 5;
    base.settings.song_sort = SortChoice::new(SongSort::Recent, ASC);
    assert!(codec::validate(&base).is_err());

    let v6 = v5.replacen("\t5\n", "\t6\n", 1);
    assert_eq!(
        DEFAULT_SONG_SORT,
        codec::decode(&v6).unwrap().settings.song_sort
    );
    let interim = codec::decode(&format!("{v6}{sorts}")).unwrap();
    assert_eq!(
        SortChoice::new(SongSort::Title, ASC),
        interim.settings.song_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Recent, DESC),
        interim.settings.album_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Year, ASC),
        interim.settings.artist_album_sort
    );

    let v7 = v5.replacen("\t5\n", "\t7\n", 1);
    assert_eq!(
        interim.settings,
        codec::decode(&format!("{v7}{sorts}")).unwrap().settings
    );
    for malformed in [
        "O\ttitle\trecent:descending\tyear:ascending\n",
        "O\tbpm:descending\trecent:descending\tyear:ascending\n",
        "O\ttitle:sideways\trecent:descending\tyear:ascending\n",
        "O\ttitle:ascending\trecent:descending\tartist:descending\n",
        "O\ttitle:ascending\trecent:descending\tyear:ascending\nO\ttitle:ascending\trecent:descending\tyear:ascending\n",
    ] {
        fails(&format!("{v7}{malformed}"));
    }
}

#[test]
fn codec_reads_a_frozen_historical_v6_fixture_with_and_without_the_sort_record() {
    let fixture = "LATENTJAM-LOCAL-BACKUP\t6\n\
        C\t17\n\
        S\tDARK\tmap\tsmart\t40\t1\t1\t1\t0\t5\n\
        L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n\
        V\t3\n";
    let without = codec::decode(fixture).unwrap();
    assert_eq!(6, without.format_version);
    assert_eq!(17, without.created_at_ms);
    assert_eq!(3, without.settings.artist_variety);
    assert_eq!(DEFAULT_SONG_SORT, without.settings.song_sort);
    assert_eq!(DEFAULT_ALBUM_SORT, without.settings.album_sort);
    assert_eq!(
        DEFAULT_ARTIST_ALBUM_SORT,
        without.settings.artist_album_sort
    );
    let interim = codec::decode(&format!(
        "{fixture}O\ttitle:ascending\trecent:descending\tyear:ascending\n"
    ))
    .unwrap();
    assert_eq!(
        SortChoice::new(SongSort::Title, ASC),
        interim.settings.song_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Recent, DESC),
        interim.settings.album_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Year, ASC),
        interim.settings.artist_album_sort
    );
}

#[test]
fn a_version_six_snapshot_keeps_its_sort_orders_on_a_round_trip() {
    let mut pinned = empty_snapshot();
    pinned.format_version = 6;
    pinned.settings.song_sort = SortChoice::new(SongSort::Recent, ASC);
    let encoded = codec::encode(&pinned).unwrap();
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t6\n"));
    assert!(encoded.contains("O\trecent:ascending\ttitle:ascending\tyear:descending\n"));
    // A file older than the look record counts no records: it reads as one that does not say.
    pinned.complete = false;
    assert_eq!(pinned, codec::decode(&encoded).unwrap());
}

#[test]
fn codec_reads_a_frozen_historical_v2_fixture_with_new_settings_disabled() {
    let fixture = "LATENTJAM-LOCAL-BACKUP\t2\n\
        C\t1\n\
        S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\n\
        T\ts747261636b\tn\tn\tn\tn\n\
        P\ts6964\ts6d6978\t2\t1\n\
        H\ts747261636b\t10\t20\tn\t0\t0\tn\n";
    let decoded = codec::decode(fixture).unwrap();
    assert_eq!(2, decoded.format_version);
    assert!(decoded.playlists[0].include_in_smart);
    assert!(!decoded.settings.include_novelty_mixes);
    assert!(!decoded.settings.normalize_volume);
    assert_eq!(0, decoded.settings.crossfade_seconds);
    assert_eq!(None, decoded.listening_history[0].listened_ms);
}

fn origin(
    start: Option<ListenStart>,
    position: Option<i32>,
    parent: Option<&str>,
    surface: Option<PickSurface>,
    personal: Option<bool>,
) -> ListenOrigin {
    ListenOrigin {
        start,
        smart_plan_position: position,
        parent_id: parent.map(Arc::from),
        pick_surface: surface,
        personal_changed: personal,
    }
}

#[test]
fn codec_round_trips_listening_origins_and_keeps_legacy_events_unknown() {
    let listen = |started_at_ms: i64, origin: Option<ListenOrigin>| BackupListen {
        track_reference_id: "t".into(),
        started_at_ms,
        played_ms: 1,
        track_duration_ms: Some(200_000),
        completed: false,
        skipped: true,
        shuffle_mode: Some("SMART".into()),
        listened_ms: Some(1),
        origin,
    };
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![TrackReference {
        original_id: "t".into(),
        title: Some("Title".into()),
        artist: Some("Artist".into()),
        album: None,
        duration_ms: Some(200_000),
    }];
    snapshot.listening_history = vec![
        listen(
            1,
            Some(origin(
                Some(ListenStart::AutoAdvance),
                Some(3),
                Some("folder:/Music/Кино\tLive"),
                None,
                None,
            )),
        ),
        listen(2, Some(ListenOrigin::default())),
        listen(3, None),
        listen(
            4,
            Some(origin(
                Some(ListenStart::UserPick),
                None,
                None,
                Some(PickSurface::Search),
                Some(false),
            )),
        ),
        listen(
            5,
            Some(origin(
                Some(ListenStart::AutoAdvance),
                Some(2),
                None,
                None,
                Some(true),
            )),
        ),
    ];
    let encoded = codec::encode(&snapshot).unwrap();
    assert_eq!(snapshot, codec::decode(&encoded).unwrap());
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
}

#[test]
fn codec_reads_frozen_history_records_with_and_without_an_origin() {
    let header = "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\nT\ts74\tn\tn\tn\tn\n";
    let v4 = codec::decode(&format!(
        "LATENTJAM-LOCAL-BACKUP\t4\n{header}H\ts74\t10\t20\tn\t0\t0\tn\t15\n"
    ))
    .unwrap();
    assert_eq!(None, v4.listening_history[0].origin);
    let v5 = codec::decode(&format!(
        "LATENTJAM-LOCAL-BACKUP\t5\n{header}\
         H\ts74\t10\t20\tn\t0\t0\tn\t15\t1\ts534b49505f4e455854\t2\ts616c62756d3a6b\n\
         H\ts74\t30\t20\tn\t0\t0\tn\t15\t0\tn\tn\tn\n\
         H\ts74\t50\t20\tn\t0\t0\tn\t15\t1\ts4c41544552\tn\tn\n"
    ))
    .unwrap();
    let origins: Vec<Option<ListenOrigin>> = v5
        .listening_history
        .iter()
        .map(|e| e.origin.clone())
        .collect();
    assert_eq!(
        vec![
            Some(origin(
                Some(ListenStart::SkipNext),
                Some(2),
                Some("album:k"),
                None,
                None
            )),
            None,
            Some(ListenOrigin::default()),
        ],
        origins
    );
}

#[test]
fn codec_rejects_malformed_listening_origins() {
    let prefix = "LATENTJAM-LOCAL-BACKUP\t5\nC\t1\n\
        S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\nT\ts74\tn\tn\tn\tn\n\
        H\ts74\t10\t20\tn\t0\t0\tn\t15\t";
    for origin in [
        "0\tn\t2\tn",
        "1\tn\t0\tn",
        "1\tn\tx\tn",
        "1\tn\tn\ts",
        "2\tn\tn\tn",
        "1\tn\tn",
    ] {
        fails(&format!("{prefix}{origin}\n"));
    }
    let mut legacy = empty_snapshot();
    legacy.format_version = 4;
    legacy.tracks = vec![TrackReference::bare("t")];
    legacy.listening_history = vec![BackupListen {
        track_reference_id: "t".into(),
        started_at_ms: 1,
        played_ms: 1,
        track_duration_ms: None,
        completed: false,
        skipped: false,
        shuffle_mode: None,
        listened_ms: None,
        origin: Some(ListenOrigin::default()),
    }];
    assert!(codec::validate(&legacy).is_err());
}

#[test]
fn codec_rejects_future_versions_corruption_and_dangling_references() {
    let valid = codec::encode(&empty_snapshot()).unwrap();
    fails(&valid.replacen("LOCAL-BACKUP\t12", "LOCAL-BACKUP\t13", 1));
    fails(&format!("{valid}Q\tnot-hex\n"));
    fails(
        "LATENTJAM-LOCAL-BACKUP\t2\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\nP\ts6964\ts6e616d65\t2\tmaybe\n",
    );
    let mut dangling = empty_snapshot();
    dangling.hidden_track_reference_ids.insert("missing".into());
    assert!(codec::validate(&dangling).is_err());
    let mut legacy = empty_snapshot();
    legacy.format_version = 2;
    legacy.settings.include_novelty_mixes = true;
    assert!(codec::validate(&legacy).is_err());
}

#[test]
fn codec_scans_cr_lf_and_rejects_cardinality_before_decoding_overflow_record() {
    let valid = codec::encode(&empty_snapshot()).unwrap();
    assert_eq!(
        empty_snapshot(),
        codec::decode(&valid.replace('\n', "\r\n")).unwrap()
    );
    let mut overloaded = valid.clone();
    for _ in 0..100 {
        overloaded.push_str("Q\ts61\n");
    }
    overloaded.push_str("Q\tnot-hex\n");
    assert!(fails(&overloaded).contains("Too many recent searches"));
}

#[test]
fn legacy_backups_read_the_default_pages() {
    // The codec half of legacyBackupsRestoreDefaultPagesAndRepairAHiddenMapStart.
    let legacy = codec::decode(
        "LATENTJAM-LOCAL-BACKUP\t3\nC\t1\nS\tSYSTEM\tmap\tdynamic\t20\t1\t1\t0\t0\t0\n",
    )
    .unwrap();
    assert_eq!(PageLayout::default(), legacy.settings.page_layout);
}

#[test]
fn page_layout_record_is_optional_but_duplicate_and_malformed_records_are_rejected() {
    let encoded = codec::encode(&empty_snapshot()).unwrap();
    let without: String = encoded
        .lines()
        .filter(|l| !l.starts_with("L\t"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(
        PageLayout::default(),
        codec::decode(&without).unwrap().settings.page_layout
    );
    fails(&format!("{encoded}L\tLJPL1|tracks|map\n"));
    fails(&format!("{without}L\tbroken\n"));
}

#[test]
fn a_date_modified_order_is_written_as_date_added_and_others_pass_unchanged() {
    // The pure half of aDateModifiedTracksOrderIsBackedUpAsDateAddedSo093CanRestoreIt.
    assert_eq!(
        SortChoice::new(SongSort::Recent, ASC),
        song_sort_in_backup_form(SortChoice::new(SongSort::Modified, ASC))
    );
    assert_eq!(
        SortChoice::new(SongSort::Artist, DESC),
        song_sort_in_backup_form(SortChoice::new(SongSort::Artist, DESC))
    );
}

#[test]
fn equalizer_presets_of_the_codec_encode_as_the_phone_writes_them() {
    let iem = CustomEqualizerPreset::new(
        "IEM; \"Moondrop\" = 1",
        vec![-300, -200, 0, 0, 100, 200, 300, 0, -100, -1500],
        250,
    );
    let text = eq_presets::encode(&[iem]);
    assert_eq!(
        text,
        format!(
            "{}:-300.-200.0.0.100.200.300.0.-100.-1500:250",
            kt::hex("IEM; \"Moondrop\" = 1")
        )
    );
}
