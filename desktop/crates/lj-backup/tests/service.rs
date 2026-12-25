// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/LocalBackupTest.kt — the service's tests (capture and
// restore through the stores), one Rust test for each Kotlin test of the same name, over a real
// data folder of synthetic files.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use common::*;
use lj_backup::codec::{self, BackupPlaylist, TrackReference};
use lj_backup::settings::*;
use lj_backup::{BackupError, RestoreMode, Section, Sections};
use lj_history::{ListenEvent, ListenOrigin, ListenStart, PickSurface};
use lj_library::{
    AlbumSort, Playlist, PlaylistSort, SongSort, SongSortDirection, TrackDescriptor, TrackId,
};

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;
const MERGE: RestoreMode = RestoreMode::Merge;
const REPLACE: RestoreMode = RestoreMode::Replace;

fn create(d: &Device, name: &str, tracks: &[&str]) -> Playlist {
    let ids: Vec<TrackId> = tracks.iter().map(|t| TrackId::new(*t)).collect();
    d.playlists().create(name, &ids).unwrap()
}

fn add(d: &Device, playlist: &str, tracks: &[&str]) {
    let ids: Vec<TrackId> = tracks.iter().map(|t| TrackId::new(*t)).collect();
    d.playlists().add_tracks(playlist, &ids).unwrap();
}

fn only_playlist(d: &Device) -> Playlist {
    let all = d.all_playlists();
    assert_eq!(1, all.len(), "{all:?}");
    all.into_iter().next().unwrap()
}

fn event_ids(d: &Device) -> Vec<String> {
    d.events()
        .iter()
        .map(|e| e.track_id.as_str().to_owned())
        .collect()
}

fn excluded_ids(d: &Device) -> BTreeSet<String> {
    d.exclusions()
        .load()
        .unwrap()
        .track_ids
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect()
}

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn with_origin(
    mut event: lj_history::ListenEvent,
    origin: ListenOrigin,
) -> lj_history::ListenEvent {
    event.origin = Some(origin);
    event
}

#[test]
fn backup_preserves_both_orders() {
    // backupPreservesBothOrdersAndKeepsLocalRecentPreferences; the desktop keeps no per-playlist
    // sort preference, so only the orders are checked.
    let a = titled("a", "A");
    let b = titled("b", "B");
    let mut source = device(vec![a.clone(), b.clone()]);
    source.replace_playlists(&[playlist("p", "Mix", &["a", "b", "a"], &["a", "a", "b"])]);
    let mut destination = device(vec![a, b]);
    destination.import(&source.export(), REPLACE);
    assert_eq!(ids(&["a", "b", "a"]), only_playlist(&destination).track_ids);
    assert_eq!(
        ids(&["a", "a", "b"]),
        only_playlist(&destination).added_track_ids
    );
    destination.import(&source.export(), MERGE);
    assert_eq!(ids(&["a", "b", "a"]), only_playlist(&destination).track_ids);
}

#[test]
fn backup_merge_appends_new_additions_without_rewriting_either_existing_order() {
    let tracks: Vec<TrackDescriptor> = ["a", "b", "c"].iter().map(|t| titled(t, t)).collect();
    let mut source = device(tracks.clone());
    let mut target = device(tracks);
    source.replace_playlists(&[playlist(
        "source",
        "Mix",
        &["c", "b", "a"],
        &["a", "b", "c"],
    )]);
    target.replace_playlists(&[playlist("target", "Mix", &["b", "a"], &["a", "b"])]);
    for _ in 0..2 {
        let encoded = source.export();
        target.import(&encoded, MERGE);
    }
    let merged = only_playlist(&target);
    assert_eq!(ids(&["b", "a", "c"]), merged.track_ids);
    assert_eq!(ids(&["a", "b", "c"]), merged.added_track_ids);
}

#[test]
fn group_order_survives_backup_restore_and_version_seven_defaults_to_ascending() {
    let source = device(Vec::new());
    let orders = GroupSortOrders {
        artists: DESC,
        genres: DESC,
        folders: ASC,
    };
    let mut kept = source.phone_settings();
    kept.group_sort_orders = orders;
    source.set_phone_settings(&kept);
    let mut source = source;
    let mut destination = device(Vec::new());
    destination.import(&source.export(), REPLACE);
    assert_eq!(orders, destination.phone_settings().group_sort_orders);

    let mut legacy = empty_snapshot();
    legacy.format_version = 7;
    let encoded = codec::encode(&legacy).unwrap();
    destination.import(&encoded, REPLACE);
    assert_eq!(
        GroupSortOrders::default(),
        destination.phone_settings().group_sort_orders
    );
}

#[test]
fn appearance_survives_backup_restore_and_older_versions_leave_the_look_alone() {
    let look = Appearance {
        custom_accent: CUSTOM_ACCENT_PALETTE[6],
        pure_black: true,
        cloud: CloudStrength::Vivid,
        cloud_motion: false,
        player_background: PlayerBackground::BlurredCover,
        shape: ShapeStyle::Sharp,
        mini_player: MiniPlayerStyle::Bar,
        left_handed: true,
        album_columns: 3,
    };
    let mut source = device(Vec::new());
    let mut kept = source.phone_settings();
    kept.appearance = look;
    kept.page_header_style = PageHeaderStyle::Pills;
    source.set_phone_settings(&kept);
    // What the desktop has a setting for comes from the desktop's; the rest is kept as it came.
    source.desktop.shape = ShapeStyle::Sharp;
    source.desktop.track_color_mode = TrackColorMode::Custom;
    source.desktop.custom_accent = look.custom_accent;
    source.desktop.pure_black = look.pure_black;
    source.desktop.cloud = look.cloud;
    source.desktop.player_background = look.player_background;
    let mut destination = device(Vec::new());
    let encoded = source.export();
    assert!(encoded
        .lines()
        .any(|l| l.starts_with("K\t") && l.ends_with("\tpills")));
    destination.import(&encoded, REPLACE);
    assert_eq!(look, destination.settings().appearance);
    assert_eq!(ShapeStyle::Sharp, destination.desktop.shape);
    // The desktop takes the look it has settings for.
    assert_eq!(TrackColorMode::Custom, destination.desktop.track_color_mode);
    assert_eq!(CUSTOM_ACCENT_PALETTE[6], destination.desktop.custom_accent);
    assert!(destination.desktop.pure_black);
    assert_eq!(CloudStrength::Vivid, destination.desktop.cloud);
    assert_eq!(
        PlayerBackground::BlurredCover,
        destination.desktop.player_background
    );
    assert_eq!(
        PageHeaderStyle::Pills,
        destination.settings().page_header_style
    );
    assert_eq!(
        TrackColorMode::Custom,
        destination.settings().track_color_mode
    );

    // A v10 file has no look record: restoring it keeps the one chosen since.
    let mut legacy = empty_snapshot();
    legacy.format_version = 10;
    let legacy_encoded = codec::encode(&legacy).unwrap();
    assert!(!legacy_encoded.lines().any(|l| l.starts_with("K\t")));
    destination.import(&legacy_encoded, REPLACE);
    assert_eq!(look, destination.settings().appearance);
    assert_eq!(ShapeStyle::Sharp, destination.desktop.shape);
    assert!(destination.desktop.pure_black);
    assert_eq!(CloudStrength::Vivid, destination.desktop.cloud);
    assert_eq!(
        PageHeaderStyle::Pills,
        destination.settings().page_header_style
    );
    assert_eq!(
        TrackColorMode::Dynamic,
        destination.settings().track_color_mode
    );
    for change in 0..3 {
        let mut snapshot = legacy.clone();
        match change {
            0 => snapshot.settings.appearance = look,
            1 => snapshot.settings.page_header_style = PageHeaderStyle::Menu,
            _ => snapshot.settings.track_color_mode = TrackColorMode::Custom,
        }
        assert!(codec::encode(&snapshot).is_err());
    }
}

fn look_of(encoded: &str) -> String {
    let record = encoded.lines().find(|l| l.starts_with("K\t")).unwrap();
    let fields: Vec<&str> = record.split('\t').collect();
    assert_eq!(3, fields.len());
    lj_backup::kt::payload_hex_decode(&fields[1][1..]).unwrap()
}

/// `encoded` as 0.9.5 wrote it: the look record of the default look and nothing more.
fn older(encoded: &str) -> String {
    encoded
        .lines()
        .map(|line| {
            if line.starts_with("K\t") {
                format!(
                    "K\ts{}\tdots",
                    lj_backup::kt::hex(&Appearance::default().encode())
                )
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_smart_switch_and_learn_from_habits_survive_backup_restore() {
    let mut source = device(Vec::new());
    source.desktop.smart_enabled = false;
    source.desktop.learn_from_habits = false;
    let encoded = source.export();

    let mut destination = device(Vec::new());
    destination.import(&encoded, REPLACE);
    assert!(!destination.desktop.smart_enabled);
    assert!(!destination.desktop.learn_from_habits);

    let look = look_of(&encoded);
    assert!(look.contains(";smart=false"));
    assert!(look.contains(";habits=false"));
    assert_eq!(source.settings().appearance, Appearance::decode(&look));

    let older = older(&encoded);
    destination.desktop.smart_enabled = true;
    destination.import(&older, REPLACE);
    assert!(destination.desktop.smart_enabled);
    assert!(!destination.desktop.learn_from_habits);
}

#[test]
fn the_smart_crossfade_switch_survives_backup_restore_without_a_new_format_version() {
    // The desktop's player has the switch: it travels as the phone's "K" record key.
    let mut source = device(Vec::new());
    source.desktop.adaptive_crossfade = true;
    let encoded = source.export();

    let mut destination = device(Vec::new());
    destination.import(&encoded, REPLACE);
    assert!(destination.desktop.adaptive_crossfade);
    assert_eq!(Some(true), destination.settings().adaptive_crossfade);

    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    let look = look_of(&encoded);
    assert!(look.contains(";adaptive_crossfade=true"));
    assert_eq!(source.settings().appearance, Appearance::decode(&look));

    // A file that does not speak of it leaves the switch as it is, on or off.
    let older = older(&encoded);
    destination.import(&older, REPLACE);
    assert!(destination.desktop.adaptive_crossfade);
    destination.desktop.adaptive_crossfade = false;
    destination.import(&older, REPLACE);
    assert!(!destination.desktop.adaptive_crossfade);
    // And a desktop backup gives it back to the phone.
    let again = destination.export();
    assert!(look_of(&again).contains(";adaptive_crossfade=false"));
}

#[test]
fn volume_normalization_travels_with_the_players_settings() {
    let mut source = device(Vec::new());
    source.desktop.normalize_volume = true;
    let encoded = source.export();
    assert!(codec::decode(&encoded).unwrap().settings.normalize_volume);

    let mut destination = device(Vec::new());
    let report = destination.import(&encoded, REPLACE);
    assert!(report.settings.unwrap().file.normalize_volume);
    assert!(destination.desktop.normalize_volume);

    // Without the settings section the switch stays as it was.
    source.desktop.normalize_volume = false;
    let off = source.export();
    let sections = Sections {
        settings: false,
        ..Sections::default()
    };
    let report = destination
        .import_sections(&off, REPLACE, sections)
        .unwrap();
    assert_eq!(None, report.settings);
    assert!(destination.desktop.normalize_volume);
}

#[test]
fn the_folders_marked_as_albums_survive_backup_restore_without_a_new_format_version() {
    let live = "external_primary:Music/Live; 1994 = \"Unplugged\"";
    let card = "1a2b-3c4d:Музыка/Концерт";
    let mut source = device(Vec::new());
    source.desktop.album_folders = set(&[live, card]);
    let encoded = source.export();

    let mut destination = device(Vec::new());
    destination.desktop.album_folders = set(&["external_primary:Old"]);
    destination.import(&encoded, REPLACE);
    assert_eq!(set(&[live, card]), destination.desktop.album_folders);

    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    let look = look_of(&encoded);
    assert!(look.contains(&format!(
        ";album_folders={}",
        album_folders::encode(&set(&[live, card]))
    )));
    assert_eq!(source.settings().appearance, Appearance::decode(&look));
    assert_eq!(
        Some(source.desktop.smart_enabled),
        codec::decode(&encoded).unwrap().settings.smart_enabled
    );

    let mut merged = device(Vec::new());
    merged.desktop.album_folders = set(&["external_primary:Old"]);
    merged.import(&encoded, MERGE);
    assert_eq!(
        set(&["external_primary:Old", live, card]),
        merged.desktop.album_folders
    );

    destination.import(&older(&encoded), REPLACE);
    assert_eq!(set(&[live, card]), destination.desktop.album_folders);

    let none = device(Vec::new()).export();
    destination.import(&none, REPLACE);
    assert_eq!(BTreeSet::new(), destination.desktop.album_folders);
}

#[test]
fn saved_equalizer_presets_survive_backup_restore_without_a_new_format_version() {
    use lj_backup::eq_presets::{self, CustomEqualizerPreset};
    let iem = CustomEqualizerPreset::new(
        "IEM; \"Moondrop\" = 1",
        vec![-300, -200, 0, 0, 100, 200, 300, 0, -100, -1500],
        250,
    );
    let buds = CustomEqualizerPreset::new("Наушники", (0..10).map(|i| 100 * i).collect(), 0);
    let presets_device = |presets: Vec<CustomEqualizerPreset>| {
        let mut d = device(Vec::new());
        d.desktop.custom_equalizer_presets = presets;
        d
    };
    let mut source = presets_device(vec![iem.clone(), buds.clone()]);
    let encoded = source.export();
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    let look = look_of(&encoded);
    assert!(look.contains(&format!(
        ";eq_presets={}",
        eq_presets::encode(&[iem.clone(), buds.clone()])
    )));
    assert_eq!(source.settings().appearance, Appearance::decode(&look));

    let old = CustomEqualizerPreset::new("Old", vec![0; 10], 0);
    let mut destination = presets_device(vec![old.clone()]);
    destination.import(&encoded, REPLACE);
    assert_eq!(
        Some(vec![iem.clone(), buds.clone()]),
        destination.settings().custom_equalizer_presets
    );

    let own_buds = CustomEqualizerPreset::new("НАУШНИКИ", vec![-100; 10], 0);
    let mut merged = presets_device(vec![old.clone(), own_buds.clone()]);
    merged.import(&encoded, MERGE);
    assert_eq!(
        Some(vec![old, own_buds, iem.clone()]),
        merged.settings().custom_equalizer_presets
    );

    destination.import(&older(&encoded), REPLACE);
    assert_eq!(
        Some(vec![iem, buds]),
        destination.settings().custom_equalizer_presets
    );

    // A backup made with none saved says so, and a restore that replaces takes them away.
    let none = presets_device(Vec::new()).export();
    destination.import(&none, REPLACE);
    assert_eq!(
        Some(Vec::new()),
        destination.settings().custom_equalizer_presets
    );
}

/// The computer's own levels go into its backup beside the ones a phone's backup brought for
/// other outputs; a restore gives the player the file's, and lowers what the next backup says.
#[test]
fn a_backup_carries_the_computers_levels_and_keeps_the_phones_other_outputs() {
    let (usb, speaker, wired) = ("7573623a63783331393933", "737065616b6572", "7769726564");
    let mut device = device(Vec::new());
    device.desktop.output_levels = Some(format!("{speaker}:-200,{wired}:-900"));
    let mut phone = empty_snapshot();
    phone.settings.output_levels = Some(format!("{usb}:-1800,{speaker}:-600,{wired}:-100"));
    let phone = codec::encode(&phone).unwrap();

    for mode in [REPLACE, MERGE] {
        device.desktop.output_levels = Some(format!("{speaker}:-200,{wired}:-900"));
        let report = device.import(&phone, mode);
        assert_eq!(
            report.settings.unwrap().file.output_levels,
            Some(format!("{usb}:-1800,{speaker}:-600,{wired}:-100")),
            "{mode:?}: what the player folds in"
        );
        assert_eq!(
            device.settings().output_levels,
            Some(format!("{usb}:-1800,{speaker}:-600,{wired}:-900")),
            "{mode:?}"
        );
        // Raised by hand since: the next backup says so, and still knows the phone's own output.
        device.desktop.output_levels = Some(format!("{speaker}:0"));
        let next = codec::decode(&device.export()).unwrap().settings;
        assert_eq!(
            next.output_levels,
            Some(format!("{usb}:-1800,{wired}:-900,{speaker}:0"))
        );
    }
}

#[test]
fn the_output_levels_travel_in_a_backup_without_a_new_format_version() {
    // A computer with no level of its own keeps the phone's line for the next backup.
    let levels = "7573623a63783331393933:-1800,737065616b6572:0";
    let mut source = device(Vec::new());
    let mut kept = source.phone_settings();
    kept.output_levels = Some(levels.into());
    source.set_phone_settings(&kept);
    let encoded = source.export();

    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    let look = look_of(&encoded);
    assert!(look.contains(&format!(";output_levels={levels}")));
    assert_eq!(source.settings().appearance, Appearance::decode(&look));
    let decoded = codec::decode(&encoded).unwrap().settings;
    assert_eq!(Some(source.desktop.smart_enabled), decoded.smart_enabled);
    assert_eq!(
        Some(source.desktop.album_folders.clone()),
        decoded.album_folders
    );

    for mode in [REPLACE, MERGE] {
        let mut destination = device(Vec::new());
        destination.import(&encoded, mode);
        assert_eq!(
            Some(levels.to_string()),
            destination.settings().output_levels,
            "{mode:?}"
        );
    }

    let none = device(Vec::new()).export();
    assert!(!none.contains(&lj_backup::kt::hex(";output_levels=")));
    for file in [older(&encoded), none] {
        let mut destination = device(Vec::new());
        destination.desktop.album_folders = set(&["external_primary:Old"]);
        destination.import(&file, MERGE);
        assert_eq!(None, destination.settings().output_levels);
        assert_eq!(
            set(&["external_primary:Old"]),
            destination.desktop.album_folders
        );
    }
}

#[test]
fn legacy_backups_restore_default_pages_and_repair_a_hidden_map_start() {
    let legacy = codec::decode(
        "LATENTJAM-LOCAL-BACKUP\t3\nC\t1\nS\tSYSTEM\tmap\tdynamic\t20\t1\t1\t0\t0\t0\n",
    )
    .unwrap();
    assert_eq!(PageLayout::default(), legacy.settings.page_layout);
    let mut destination = device(Vec::new());
    destination.desktop.page_layout = PageLayout::new(StartPage::ALL.to_vec(), &[]);
    destination.desktop.start_page = StartPage::Map;

    destination
        .restore(&legacy, REPLACE, Sections::default())
        .unwrap();

    assert_eq!(PageLayout::default(), destination.settings().page_layout);
    assert_eq!(StartPage::ForYou, destination.settings().start_page);
    // The desktop takes them as the phone would open.
    assert_eq!(PageLayout::default(), destination.desktop.page_layout);
    assert_eq!(StartPage::ForYou, destination.desktop.start_page);
}

fn phone_with_layout(layout: &PageLayout, start: StartPage) -> Device {
    let mut d = device(Vec::new());
    d.desktop.page_layout = layout.clone();
    d.desktop.start_page = layout.resolve_start_page(start);
    d
}

#[test]
fn backup_restores_layout_before_selecting_an_enabled_map_start() {
    let layout = PageLayout::default()
        .with_page_enabled(StartPage::Map, true)
        .with_page_enabled(StartPage::Folders, false)
        .move_page(StartPage::Map, -1);
    let mut source = phone_with_layout(&layout, StartPage::Map);
    let mut destination = device(Vec::new());
    destination.import(&source.export(), REPLACE);
    assert_eq!(layout, destination.settings().page_layout);
    assert_eq!(StartPage::Map, destination.settings().start_page);
    assert_eq!(layout, destination.desktop.page_layout);
    assert_eq!(StartPage::Map, destination.desktop.start_page);
}

#[test]
fn backup_restores_optional_statistics_order_visibility_and_start_page() {
    let layout = PageLayout::default()
        .with_page_enabled(StartPage::Statistics, true)
        .with_page_enabled(StartPage::Folders, false)
        .move_page(StartPage::Statistics, i32::MIN);
    let mut source = phone_with_layout(&layout, StartPage::Statistics);
    let mut destination = device(Vec::new());
    let encoded = source.export();
    destination.import(&encoded, REPLACE);
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    assert_eq!(layout, destination.settings().page_layout);
    assert_eq!(StartPage::Statistics, destination.settings().start_page);
}

#[test]
fn older_version_four_backups_keep_statistics_hidden_and_custom_pages_unchanged() {
    let legacy = codec::decode(
        "LATENTJAM-LOCAL-BACKUP\t4\nC\t0\n\
         S\tSYSTEM\tmap\tdynamic\t20\t1\t1\t0\t0\t0\n\
         L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n",
    )
    .unwrap();
    let mut destination = device(Vec::new());
    destination
        .restore(&legacy, REPLACE, Sections::default())
        .unwrap();
    let layout = destination.settings().page_layout;
    assert_eq!(StartPage::Map, layout.visible_pages()[0]);
    assert_eq!(StartPage::Statistics, *layout.order.last().unwrap());
    assert_eq!(
        vec![StartPage::Genres, StartPage::Statistics],
        layout.hidden_pages()
    );
    assert_eq!(StartPage::Map, destination.settings().start_page);
}

#[test]
fn restoring_without_settings_preserves_the_current_page_layout() {
    let layout = PageLayout::default().move_page(StartPage::Albums, -4);
    let mut destination = phone_with_layout(&layout, StartPage::Albums);
    destination
        .restore(&empty_snapshot(), REPLACE, no_sections())
        .unwrap();
    assert_eq!(layout, destination.settings().page_layout);
    assert_eq!(StartPage::Albums, destination.settings().start_page);
}

#[test]
fn a_date_modified_tracks_order_is_backed_up_as_date_added_so_093_can_restore_it() {
    let song = track("a", "A", "B", "C", 1_000);
    let mut source = device(vec![song.clone()]);
    source.desktop.song_sort = SortChoice::new(SongSort::Modified, ASC);
    let encoded = source.export();
    let orders = encoded.lines().find(|l| l.starts_with("O\t")).unwrap();
    assert_eq!("recent:ascending", orders.split('\t').nth(1).unwrap());
    let mut destination = device(vec![song]);
    destination.import(&encoded, REPLACE);
    assert_eq!(
        SortChoice::new(SongSort::Recent, ASC),
        destination.desktop.song_sort
    );
}

#[test]
fn service_restores_portable_matches_and_reports_unsafe_unresolved_tracks() {
    let source_track = track(
        "old-kino-id",
        "Группа крови",
        "КИНО",
        "Группа крови",
        286_000,
    );
    let mut source = device(vec![source_track.clone()]);
    let created = create(&source, "Русский рок", &[]);
    add(&source, &created.id, &["old-kino-id", "missing-old-id"]);
    assert!(source
        .playlists()
        .toggle_include_in_smart(&created.id)
        .unwrap());
    source.record(event("old-kino-id", 100));
    source.record(event("missing-old-id", 200));
    source.searches().record("Виктор Цой").unwrap();
    source.hide("old-kino-id");
    source
        .exclusions()
        .exclude_track(&hid("old-kino-id"))
        .unwrap();
    source
        .exclusions()
        .exclude_artist("Various Artists")
        .unwrap();
    source.desktop.theme = ThemeMode::Dark;
    source.desktop.start_page = StartPage::ForYou;
    let mut kept = source.phone_settings();
    kept.artist_album_sort = SortChoice::new(AlbumSort::Year, ASC);
    source.set_phone_settings(&kept);
    let groups = lj_backup::settings::GroupSortOrders::strict("DESCENDING,ASCENDING,DESCENDING");
    source.desktop.group_sort_orders = groups;
    source.desktop.track_color_mode = TrackColorMode::Smart;
    source.desktop.smart_queue_length = 40;
    source.desktop.include_novelty_mixes = true;
    source.desktop.crossfade_seconds = 9;
    source.desktop.normalize_volume = true;
    source.desktop.artist_variety = 0;
    source.desktop.song_sort = SortChoice::new(SongSort::Recent, DESC);
    source.desktop.album_sort = SortChoice::new(AlbumSort::Artist, ASC);
    source.desktop.save_listening_history = false;

    let encoded = source.export();

    // Media ids changed. The old id is also reused by an unrelated track, which must never win.
    let destination_track = TrackDescriptor {
        id: TrackId::new("new-kino-id"),
        ..source_track
    };
    let unrelated = track(
        "old-kino-id",
        "Completely different",
        "Someone else",
        "Other",
        100_000,
    );
    let unsafe_id_only = TrackDescriptor {
        id: TrackId::new("missing-old-id"),
        ..unrelated.clone()
    };
    let mut destination = device(vec![destination_track, unrelated, unsafe_id_only]);

    let report = destination.import(&encoded, REPLACE);

    assert_eq!(1, report.resolved_track_references);
    assert_eq!(1, report.unresolved_track_references);
    assert_eq!(
        vec![
            Section::Playlists,
            Section::Favorites,
            Section::ListeningHistory,
            Section::RecentSearches,
            Section::HiddenTracks,
            Section::SmartExclusions,
            Section::DuplicateDecisions,
            Section::Settings,
        ],
        report.completed_sections
    );
    assert_eq!(ids(&["new-kino-id"]), only_playlist(&destination).track_ids);
    assert!(only_playlist(&destination).include_in_smart);
    assert_eq!(ids(&["new-kino-id"]), event_ids(&destination));
    assert_eq!(
        ids(&["Виктор Цой"]),
        destination.searches().recent(usize::MAX).unwrap()
    );
    assert_eq!(set(&["new-kino-id"]), destination.hidden_ids());
    assert_eq!(set(&["new-kino-id"]), excluded_ids(&destination));
    assert!(destination
        .exclusions()
        .load()
        .unwrap()
        .artists
        .contains("Various Artists"));
    assert_eq!(ThemeMode::Dark, destination.desktop.theme);
    let settings = destination.settings();
    assert_eq!(StartPage::ForYou, settings.start_page);
    assert_eq!(StartPage::ForYou, destination.desktop.start_page);
    assert_eq!(TrackColorMode::Smart, settings.track_color_mode);
    assert_eq!(TrackColorMode::Smart, destination.desktop.track_color_mode);
    assert_eq!(40, destination.desktop.smart_queue_length);
    assert!(destination.desktop.include_novelty_mixes);
    assert!(settings.include_novelty_mixes);
    assert!(settings.normalize_volume);
    assert_eq!(9, destination.desktop.crossfade_seconds);
    assert_eq!(0, destination.desktop.artist_variety);
    assert_eq!(
        SortChoice::new(SongSort::Recent, DESC),
        destination.desktop.song_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Artist, ASC),
        destination.desktop.album_sort
    );
    assert_eq!(
        SortChoice::new(AlbumSort::Year, ASC),
        settings.artist_album_sort
    );
    assert_eq!(groups, destination.desktop.group_sort_orders);
    assert!(!destination.desktop.save_listening_history);
}

#[test]
fn a_song_retagged_since_the_backup_keeps_its_place_in_a_replace_restore() {
    let kept = track("a", "Song A", "Artist", "Album", 200_000);
    let before = track("b", "song b (live", "artist", "Album", 240_000);
    let mut source = device(vec![kept.clone(), before.clone()]);
    let created = create(&source, "Mix", &[]);
    add(&source, &created.id, &["a", "b"]);
    source.record(event("b", 100));
    let encoded = source.export();

    let after = TrackDescriptor {
        title: Some("Song B (Live)".into()),
        artist: Some("Artist".into()),
        ..before
    };
    let mut d = device(vec![kept, after]);
    let report = d.import(&encoded, REPLACE);
    assert_eq!(0, report.unresolved_track_references);
    assert_eq!(ids(&["a", "b"]), only_playlist(&d).track_ids);
    assert_eq!(ids(&["b"]), event_ids(&d));
}

#[test]
fn an_id_that_now_names_another_song_is_not_taken_for_a_retag() {
    let kept = track("a", "Song A", "Artist", "Album", 200_000);
    let before = track("b", "Song B", "Artist", "Album", 240_000);
    let mut source = device(vec![kept.clone(), before]);
    let created = create(&source, "Mix", &[]);
    add(&source, &created.id, &["a", "b"]);
    let encoded = source.export();

    let other = track("b", "Unrelated", "Someone", "Other", 100_000);
    let mut same = device(vec![kept, other]);
    same.record(event("b", 50));
    let own = create(&same, "Own", &[]);
    add(&same, &own.id, &["b"]);
    same.import(&encoded, REPLACE);
    assert_eq!(ids(&["a"]), only_playlist(&same).track_ids);
    assert!(same.events().is_empty());

    let mut foreign = device(vec![
        track("a", "X", "Y", "Z", 200_000),
        track("b", "Q", "R", "S", 240_000),
        track("c", "Song A", "Artist", "Album", 200_000),
    ]);
    foreign.import(&encoded, REPLACE);
    assert_eq!(ids(&["c"]), only_playlist(&foreign).track_ids);
}

#[test]
fn a_replace_restore_keeps_songs_whose_storage_is_out_but_not_songs_proven_gone() {
    let internal = track("a", "Song A", "Artist", "Album", 200_000);
    let on_card = track("b", "Song B", "Artist", "Album", 240_000);
    let deleted = track("c", "Song C", "Artist", "Album", 180_000);
    let mut source = device(vec![internal.clone(), on_card, deleted]);
    let created = create(&source, "Mix", &[]);
    add(&source, &created.id, &["a", "b", "c"]);
    source.record(event("b", 100));
    source.favorites().toggle(&hid("b")).unwrap();
    let encoded = source.export();

    let mut d = device(vec![internal]);
    d.library.missing.insert(TrackId::new("c"));
    let current = create(&d, "Mix", &[]);
    add(&d, &current.id, &["a", "b", "c"]);
    let report = d.import(&encoded, REPLACE);

    assert_eq!(ids(&["a", "b"]), only_playlist(&d).track_ids);
    assert_eq!(ids(&["b"]), event_ids(&d));
    assert_eq!(ids(&["b"]), d.hearts());
    assert_eq!(1, report.unresolved_track_references);
}

#[test]
fn a_replace_restore_on_another_device_keeps_no_id_it_cannot_confirm() {
    let first = track("a", "Song A", "Artist", "Album", 200_000);
    let second = track("b", "Song B", "Artist", "Album", 240_000);
    let mut source = device(vec![first, second]);
    let created = create(&source, "Mix", &[]);
    add(&source, &created.id, &["a", "b"]);
    let encoded = source.export();

    let mut d = device(vec![track("z", "Song A", "Artist", "Album", 200_000)]);
    let own = create(&d, "Own", &[]);
    add(&d, &own.id, &["b"]);
    d.import(&encoded, REPLACE);
    assert_eq!(ids(&["z"]), only_playlist(&d).track_ids);
}

/// The order of each playlist's page goes with the playlist, whatever id the restore gives it;
/// a file that does not say changes none.
#[test]
fn the_order_of_each_playlist_survives_backup_restore_without_a_new_format_version() {
    let title = (PlaylistSort::Title, SongSortDirection::Descending);
    let plays = (PlaylistSort::Plays, SongSortDirection::Ascending);
    let mut source = device(vec![track("a", "A", "Artist", "Album", 1_000)]);
    let mix = create(&source, "Mix; \"1\"|=", &["a"]);
    let other = create(&source, "Other", &["a"]);
    source.desktop.playlist_orders.set_playlist(&mix.id, title);
    source.desktop.playlist_orders.set_favorites(plays);
    let encoded = source.export();
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    // What the phone reads of the look is what it was.
    let look = look_of(&encoded);
    assert_eq!(source.settings().appearance, Appearance::decode(&look));
    let read = codec::decode(&encoded).unwrap().settings;
    assert_eq!(read.album_folders, Some(BTreeSet::new()));
    assert_eq!(
        read.playlist_orders,
        Some(source.desktop.playlist_orders.clone())
    );

    let tracks = || vec![track("a", "A", "Artist", "Album", 1_000)];
    let mut replaced = device(tracks());
    replaced.desktop.playlist_orders.set_playlist("gone", plays);
    replaced.import(&encoded, REPLACE);
    assert_eq!(
        replaced.desktop.playlist_orders,
        source.desktop.playlist_orders
    );

    // Merged by name into playlists with ids of their own.
    let mut merged = device(tracks());
    let mine = create(&merged, "Mix; \"1\"|=", &[]);
    let ordered = create(&merged, "Other", &[]);
    merged
        .desktop
        .playlist_orders
        .set_playlist(&ordered.id, plays);
    merged.import(&encoded, MERGE);
    let orders = merged.desktop.playlist_orders.clone();
    assert_ne!(mine.id, mix.id);
    assert_eq!(orders.playlist(&mine.id), title);
    assert_eq!(orders.playlist(&ordered.id), plays);
    assert_eq!(orders.favorites(), plays);

    // The device's own order stays in a merge; an older file, or a damaged value, says nothing.
    source
        .desktop
        .playlist_orders
        .set_playlist(&other.id, title);
    source.desktop.playlist_orders.set_favorites(title);
    merged.import(&source.export(), MERGE);
    assert_eq!(merged.desktop.playlist_orders.favorites(), plays);
    assert_eq!(merged.desktop.playlist_orders.playlist(&ordered.id), plays);
    let damaged = {
        let at = lj_backup::kt::hex(";playlist_orders=");
        encoded.replace(&at, &format!("{at}{}", lj_backup::kt::hex("zz")))
    };
    for file in [older(&encoded), damaged] {
        assert_eq!(codec::decode(&file).unwrap().settings.playlist_orders, None);
        merged.import(&file, MERGE);
        assert_eq!(merged.desktop.playlist_orders.playlist(&mine.id), title);
    }
}

#[test]
fn merge_is_idempotent_for_history_and_merges_same_named_playlist() {
    let current = track("current", "Current", "Artist", "Album", 120_000);
    let imported = track("imported", "Imported", "Artist", "Album", 121_000);
    let mut d = device(vec![current, imported.clone()]);
    let existing = create(&d, "Mix", &[]);
    add(&d, &existing.id, &["current"]);
    d.playlists()
        .set_artwork(&existing.id, Some("local-cover.jpg"))
        .unwrap();
    let existing_event = event("current", 100);
    d.record(existing_event.clone());

    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![reference(&imported)];
    snapshot.playlists = vec![BackupPlaylist {
        include_in_smart: true,
        ..BackupPlaylist::new("foreign", "mix", 5, ids(&["imported"]))
    }];
    snapshot.listening_history = vec![backup_event(&event("imported", 200))];

    d.restore(&snapshot, MERGE, Sections::default()).unwrap();
    d.restore(&snapshot, MERGE, Sections::default()).unwrap();

    let merged = only_playlist(&d);
    assert_eq!(ids(&["current", "imported"]), merged.track_ids);
    assert!(merged.include_in_smart);
    assert_eq!(
        Some("local-cover.jpg".to_string()),
        merged.custom_artwork_ref
    );
    assert_eq!(vec![existing_event, event("imported", 200)], d.events());
}

#[test]
fn merging_its_own_backup_leaves_two_playlists_of_one_name_as_they_were() {
    let tracks = vec![
        track("a", "A", "Artist", "Album", 120_000),
        track("b", "B", "Artist", "Album", 130_000),
        track("c", "C", "Artist", "Album", 140_000),
    ];
    let mut d = device(tracks);
    let first = create(&d, "Workout", &["a"]);
    let second = create(&d, "workout", &["b", "c"]);
    let encoded = d.export();
    d.import(&encoded, MERGE);
    d.import(&encoded, MERGE);
    let all = d.all_playlists();
    assert_eq!(2, all.len());
    let by_id = |id: &str| all.iter().find(|p| p.id == id).unwrap().track_ids.clone();
    assert_eq!(ids(&["a"]), by_id(&first.id));
    assert_eq!(ids(&["b", "c"]), by_id(&second.id));
}

#[test]
fn merging_into_an_empty_device_keeps_two_playlists_of_one_name_apart() {
    let tracks = vec![
        track("a", "A", "Artist", "Album", 120_000),
        track("b", "B", "Artist", "Album", 130_000),
    ];
    let mut source = device(tracks.clone());
    create(&source, "Workout", &["a"]);
    create(&source, "Workout", &["b"]);
    let encoded = source.export();
    let mut target = device(tracks);
    target.import(&encoded, MERGE);
    target.import(&encoded, MERGE);
    let mut lists: Vec<Vec<String>> = target
        .all_playlists()
        .into_iter()
        .map(|p| p.track_ids)
        .collect();
    lists.sort();
    assert_eq!(vec![ids(&["a"]), ids(&["b"])], lists);
}

#[test]
fn a_playlist_renamed_since_the_backup_is_merged_by_its_id_not_added_again() {
    let mut d = device(vec![
        track("a", "A", "Artist", "Album", 120_000),
        track("b", "B", "Artist", "Album", 130_000),
    ]);
    let created = create(&d, "Old name", &["a"]);
    let encoded = d.export();
    d.playlists().rename(&created.id, "New name").unwrap();
    add(&d, &created.id, &["b"]);
    d.import(&encoded, MERGE);
    let merged = only_playlist(&d);
    assert_eq!("New name", merged.name);
    assert_eq!(ids(&["a", "b"]), merged.track_ids);
}

#[test]
fn merging_a_backup_back_in_keeps_one_copy_of_each_listen_with_its_origin() {
    let mut d = device(vec![track("song", "Song", "Artist", "Album", 120_000)]);
    let listen = with_origin(
        event("song", 100),
        ListenOrigin {
            start: Some(ListenStart::UserPick),
            parent_id: Some(Arc::from("playlist:p")),
            ..ListenOrigin::default()
        },
    );
    d.record(listen.clone());
    let encoded = d.export();
    d.import(&encoded, MERGE);
    assert_eq!(vec![listen], d.events());
}

#[test]
fn merging_a_backup_leaves_the_place_the_listener_went_back_to() {
    let mut d = device(vec![track("song", "Song", "Artist", "Album", 120_000)]);
    let plain = with_origin(
        event("song", 100),
        ListenOrigin::of_start(ListenStart::UserPick),
    );
    let listen = ListenEvent {
        left_at_ms: Some(plain.played_ms - 1),
        ..plain.clone()
    };
    d.record(listen.clone());

    // The backup does not carry the place; it is the same listen all the same.
    let encoded = d.export();
    d.import(&encoded, MERGE);
    assert_eq!(vec![listen], d.events());

    // Put back whole, the listen is there once, its place unknown.
    d.import(&encoded, REPLACE);
    assert_eq!(vec![plain], d.events());
    d.import(&encoded, MERGE);
    assert_eq!(1, d.events().len());
}

#[test]
fn merging_a_v11_backup_of_the_same_listens_adds_nothing() {
    let mut d = device(vec![track("song", "Song", "Artist", "Album", 120_000)]);
    let listen = with_origin(
        event("song", 100),
        ListenOrigin {
            start: Some(ListenStart::UserPick),
            parent_id: Some(Arc::from("playlist:p")),
            pick_surface: Some(PickSurface::Collection),
            ..ListenOrigin::default()
        },
    );
    d.record(listen.clone());
    let mut snapshot = codec::decode(&d.export()).unwrap();
    snapshot.format_version = 11;
    for event in &mut snapshot.listening_history {
        if let Some(origin) = event.origin.as_mut() {
            origin.pick_surface = None;
        }
    }
    let v11 = codec::encode(&snapshot).unwrap();
    d.import(&v11, MERGE);
    assert_eq!(vec![listen], d.events());
}

#[test]
fn metadata_backup_restores_automatic_artwork_without_exporting_local_cover_references() {
    let member = track("one", "One", "Artist", "Album", 120_000);
    let mut d = device(vec![member.clone()]);
    let created = create(&d, "Custom cover", &["one"]);
    let cover = "b174a44e-3e93-42f5-a26a-0f4ad2577591.jpg";
    d.playlists().set_artwork(&created.id, Some(cover)).unwrap();

    let encoded = d.export();
    let captured = codec::decode(&encoded).unwrap().playlists[0].clone();
    assert_eq!(
        BackupPlaylist::new(
            created.id.clone(),
            created.name.clone(),
            created.created_at_ms,
            created.track_ids.clone()
        ),
        captured
    );
    assert!(!encoded.contains(cover));
    assert!(!encoded.contains(&lj_backup::kt::hex(cover)));

    let mut other = device(vec![member]);
    other.import(&encoded, REPLACE);
    assert_eq!(None, only_playlist(&other).custom_artwork_ref);

    d.import(&encoded, REPLACE);
    let restored = only_playlist(&d);
    assert_eq!(created.id, restored.id);
    assert_eq!(created.name, restored.name);
    assert_eq!(created.track_ids, restored.track_ids);
    assert_eq!(Some(cover.to_string()), restored.custom_artwork_ref);
}

#[test]
fn disabled_source_tracks_keep_portable_metadata_and_restore_their_references() {
    // The library's every known track (a disabled source's included) is what a backup reads.
    let visible = track("visible", "Visible", "Artist", "Album", 120_000);
    let disabled = track("disabled", "Deep Cut", "Artist", "Album", 180_000);
    let mut source = device(vec![visible.clone(), disabled.clone()]);
    let created = create(&source, "All sources", &[]);
    add(&source, &created.id, &["disabled"]);
    source.record(event("disabled", 100));
    let encoded = source.export();
    let captured = codec::decode(&encoded).unwrap();
    assert_eq!(
        Some("Deep Cut".into()),
        captured
            .tracks
            .iter()
            .find(|t| &*t.original_id == "disabled")
            .unwrap()
            .title
    );
    let mut destination = device(vec![visible, disabled]);
    let report = destination.import(&encoded, REPLACE);
    assert_eq!(1, report.resolved_track_references);
    assert_eq!(0, report.unresolved_track_references);
    assert_eq!(ids(&["disabled"]), only_playlist(&destination).track_ids);
    assert_eq!(ids(&["disabled"]), event_ids(&destination));
}

fn described(
    id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
    duration: Option<i64>,
) -> TrackReference {
    TrackReference {
        original_id: id.into(),
        title: title.map(Into::into),
        artist: artist.map(Into::into),
        album: album.map(Into::into),
        duration_ms: duration,
    }
}

/// A backup of a device with `songs`: a playlist and hearts of all, a listen of each, the first one
/// hidden and out of SMART.
fn backup_of(songs: &[TrackDescriptor]) -> String {
    let mut source = device(songs.to_vec());
    let ids: Vec<&str> = songs.iter().map(|t| t.id.0.as_str()).collect();
    create(&source, "Mix", &ids);
    source.set_hearts(&ids);
    for (at, id) in ids.iter().enumerate() {
        source.record(event(id, 1_001 + at as i64));
    }
    source.hide(ids[0]);
    source.exclusions().exclude_track(&hid(ids[0])).unwrap();
    source.export()
}

/// Every list of [`backup_of`] `songs` is on `d` again.
fn assert_holds_all(d: &Device, songs: &[TrackDescriptor], context: &str) {
    let ids: Vec<String> = songs.iter().map(|t| t.id.0.clone()).collect();
    let first = BTreeSet::from([ids[0].clone()]);
    assert_eq!(ids, only_playlist(d).track_ids, "{context}");
    assert_eq!(ids, d.hearts(), "{context}");
    assert_eq!(ids, event_ids(d), "{context}");
    assert_eq!(first, d.hidden_ids(), "{context}");
    assert_eq!(first, excluded_ids(d), "{context}");
}

fn of_length(track: &TrackDescriptor, duration_ms: i64) -> TrackDescriptor {
    TrackDescriptor {
        duration_ms: Some(duration_ms),
        ..track.clone()
    }
}

#[test]
fn a_song_whose_length_an_older_version_misread_keeps_its_places_in_a_restore() {
    for kind in [
        "aac", "aif", "aiff", "AIFC", "mp3", "OGG", "oga", "opus", "wav",
    ] {
        let long = track(
            &format!("/m/a.{kind}"),
            "Song A",
            "Artist",
            "Album",
            968_500,
        );
        let retagged = track("/m/b.flac", "song b (live", "Artist", "Album", 200_000);
        let songs = [long.clone(), retagged.clone()];
        let old = backup_of(&songs);
        // The true length, and the other song's tags corrected, which only trusted ids get over.
        let now = vec![
            of_length(&long, 240_000),
            TrackDescriptor {
                title: Some("Song B (Live)".into()),
                ..retagged
            },
        ];
        for mode in [MERGE, REPLACE] {
            let mut d = device(now.clone());
            let report = d.import(&old, mode);
            assert_eq!(0, report.unresolved_track_references, "{kind} {mode:?}");
            assert_holds_all(&d, &songs, &format!("{kind} {mode:?}"));
        }
    }
}

#[test]
fn a_song_without_tags_and_of_another_length_keeps_its_places_only_where_the_ids_are_known() {
    let song = TrackDescriptor {
        duration_ms: Some(243_800),
        ..titled("/m/Track 01.ogg", "Track 01")
    };
    let now = of_length(&song, 240_000);
    // Another song that did not change shows that the ids are this computer's.
    let steady = track("/m/b.flac", "Song B", "Artist", "Album", 200_000);
    let songs = [song.clone(), steady.clone()];
    let mut here = device(vec![now.clone(), steady]);
    here.import(&backup_of(&songs), REPLACE);
    assert_holds_all(&here, &songs, "beside a song that did not change");
    // Another computer has another "Track 01.ogg".
    let mut other = device(vec![now]);
    other.import(&backup_of(&[song]), MERGE);
    assert!(only_playlist(&other).track_ids.is_empty());
    assert!(other.hearts().is_empty());
    assert!(other.events().is_empty());
}

#[test]
fn songs_that_differ_in_length_alone_say_nothing_against_the_ids() {
    // Three files titled by their names: only trusted ids find them.
    let untagged = |n: i64| TrackDescriptor {
        duration_ms: Some(100_000 + n * 50_000),
        ..titled(&format!("/m/{n}.wav"), &format!("Track {n}"))
    };
    let steady = track("/m/a.flac", "Song A", "Artist", "Album", 200_000);
    let songs = [untagged(1), untagged(2), untagged(3), steady.clone()];
    let old = backup_of(&songs);
    let mut now: Vec<TrackDescriptor> = songs[..3].iter().map(|t| of_length(t, 40_000)).collect();
    now.push(steady);
    let mut d = device(now);
    d.import(&old, REPLACE);
    assert_holds_all(&d, &songs, "");
}

#[test]
fn another_length_is_another_song_where_the_length_was_never_misread_or_the_tags_differ() {
    let hearts_after = |saved: &TrackDescriptor, here: TrackDescriptor| {
        let mut source = device(vec![saved.clone()]);
        source.set_hearts(&[saved.id.0.as_str()]);
        let mut d = device(vec![here]);
        d.import(&source.export(), MERGE);
        d.hearts()
    };
    let mp3 = track("/m/a.mp3", "Song A", "Artist", "Album", 243_800);
    assert_eq!(
        ids(&["/m/a.mp3"]),
        hearts_after(&mp3, of_length(&mp3, 240_000))
    );
    for other in [
        track("/m/a.mp3", "Song Z", "Artist", "Album", 240_000),
        track("/m/a.mp3", "Song A", "Another", "Album", 240_000),
        track("/m/a.mp3", "Song A", "Artist", "Live", 240_000),
    ] {
        assert!(hearts_after(&mp3, other).is_empty());
    }
    for id in ["/m/a.flac", "/m/a.m4a", "77"] {
        let saved = track(id, "Song A", "Artist", "Album", 243_800);
        assert!(
            hearts_after(&saved, of_length(&saved, 240_000)).is_empty(),
            "{id}"
        );
    }
}

#[test]
fn two_songs_of_the_same_tags_are_still_told_apart_by_their_length() {
    // On another computer the two files have each other's names.
    let short = track("/m/Interlude.ogg", "Interlude", "Artist", "Album", 40_000);
    let long = track(
        "/m/Interlude (2).ogg",
        "Interlude",
        "Artist",
        "Album",
        60_000,
    );
    let old = backup_of(&[short.clone(), long.clone()]);
    let mut both = device(vec![of_length(&short, 60_000), of_length(&long, 40_000)]);
    both.import(&old, REPLACE);
    assert_eq!(
        ids(&["/m/Interlude (2).ogg", "/m/Interlude.ogg"]),
        only_playlist(&both).track_ids
    );
    let mut one = device(vec![of_length(&short, 60_000)]);
    let report = one.import(&old, REPLACE);
    assert_eq!(1, report.unresolved_track_references);
    let starts: Vec<i64> = one.events().iter().map(|e| e.started_at_ms).collect();
    assert_eq!(vec![1_002], starts);
}

#[test]
fn a_listen_written_with_a_misread_length_is_one_listen_after_a_merge() {
    let of_kind = |kind: &str| {
        let id = format!("/m/a.{kind}");
        let song = track(&id, "Song A", "Artist", "Album", 240_000);
        let old = of_length(&song, 243_800);
        // One of this player, and one taken from another service: that one has the song's length
        // for what was played.
        let listens = |length: i64| {
            [
                ListenEvent::new(hid(&id), 5_001, 60_000, Some(length), false, false),
                ListenEvent::new(hid(&id), 7_000, length, Some(length), true, false),
            ]
        };
        let mut source = device(vec![old]);
        for listen in listens(243_800) {
            source.record(listen);
        }
        let mut d = device(vec![song]);
        for listen in listens(240_000) {
            d.record(listen);
        }
        d.import(&source.export(), MERGE);
        (d.events(), listens(240_000).to_vec())
    };
    for kind in ["opus", "mp3", "wav"] {
        let (merged, own) = of_kind(kind);
        assert_eq!(own, merged, "{kind}");
    }
    // Another listen of the song is one of its own.
    let song = track("/m/a.mp3", "Song A", "Artist", "Album", 240_000);
    let mut source = device(vec![song.clone()]);
    source.record(event("/m/a.mp3", 5_001));
    let mut d = device(vec![song]);
    d.record(event("/m/a.mp3", 5_002));
    d.import(&source.export(), MERGE);
    assert_eq!(2, d.events().len());
}

#[test]
fn indexed_resolver_preserves_duration_uniqueness_and_ambiguity() {
    let mut d = device(vec![
        track("new-a", "Shared", "Artist", "Album", 100_000),
        track("new-b", "Shared", "Artist", "Album", 101_000),
        track("new-c", "Shared", "Artist", "Album", 110_000),
    ]);
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![
        described(
            "old-ambiguous",
            Some(" shared "),
            Some("ARTIST"),
            Some("Album"),
            Some(100_500),
        ),
        described(
            "old-unique",
            Some("Shared"),
            Some("Artist"),
            Some("Album"),
            Some(110_000),
        ),
    ];
    let report = d.restore_a_playlist_of_all(&mut snapshot);
    assert_eq!(1, report.resolved_track_references);
    assert_eq!(1, report.unresolved_track_references);
}

#[test]
fn a_song_held_twice_is_restored_on_another_phone_to_the_copy_of_its_exact_length() {
    let mut source = device(vec![
        track("11", "Song", "Artist", "Album", 215_000),
        track("12", "Song", "Artist", "Album", 215_040),
    ]);
    source.favorites().toggle(&hid("11")).unwrap();
    source.record(event("12", 100));
    let encoded = source.export();
    let mut d = device(vec![
        track("801", "Song", "Artist", "Album", 215_000),
        track("802", "Song", "Artist", "Album", 215_040),
    ]);
    let report = d.import(&encoded, REPLACE);
    assert_eq!(0, report.unresolved_track_references);
    assert_eq!(ids(&["801"]), d.hearts());
    assert_eq!(ids(&["802"]), event_ids(&d));
}

#[test]
fn two_copies_of_one_length_stay_unresolved_on_another_phone() {
    let mut source = device(vec![track("11", "Song", "Artist", "Album", 215_000)]);
    source.favorites().toggle(&hid("11")).unwrap();
    let encoded = source.export();
    let mut d = device(vec![
        track("801", "Song", "Artist", "Album", 215_000),
        track("802", "Song", "Artist", "Album", 215_000),
    ]);
    let report = d.import(&encoded, MERGE);
    assert_eq!(1, report.unresolved_track_references);
    assert!(d.hearts().is_empty());
}

#[test]
fn indexed_resolver_handles_large_metadata_fallback_without_library_wide_scan_per_reference() {
    let count = 5_000;
    let tracks: Vec<TrackDescriptor> = (0..count)
        .map(|i| track(&format!("new-{i}"), "Shared", "Artist", "Album", i * 5_000))
        .collect();
    let mut snapshot = empty_snapshot();
    snapshot.tracks = (0..count)
        .map(|i| {
            described(
                &format!("old-{i}"),
                Some("Shared"),
                Some("Artist"),
                Some("Album"),
                Some(i * 5_000),
            )
        })
        .collect();
    let mut d = device(tracks);
    let report = d.restore_a_playlist_of_all(&mut snapshot);
    assert_eq!(count as usize, report.resolved_track_references);
    assert_eq!(0, report.unresolved_track_references);
}

#[test]
fn id_only_references_restore_while_the_device_still_confirms_the_ids() {
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![
        TrackReference::bare("bare"),
        described("untagged", None, None, None, Some(180_000)),
    ];
    snapshot.playlists = vec![BackupPlaylist::new(
        "mix",
        "Mix",
        1,
        ids(&["bare", "untagged"]),
    )];
    let mut d = device(vec![
        track("bare", "Title", "Artist", "Album", 120_000),
        TrackDescriptor {
            duration_ms: Some(180_000),
            ..TrackDescriptor::new("untagged")
        },
    ]);
    let report = d
        .restore(
            &snapshot,
            REPLACE,
            Sections {
                playlists: true,
                ..no_sections()
            },
        )
        .unwrap();
    assert_eq!(2, report.resolved_track_references);
    assert_eq!(0, report.unresolved_track_references);
    assert_eq!(ids(&["bare", "untagged"]), only_playlist(&d).track_ids);
}

#[test]
fn an_id_only_reference_stays_unresolved_when_the_device_ids_were_reassigned() {
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![
        described(
            "moved",
            Some("Old title"),
            Some("Artist"),
            Some("Album"),
            Some(100_000),
        ),
        TrackReference::bare("bare"),
    ];
    let mut d = device(vec![
        track("moved", "New title", "Artist", "Album", 100_000),
        track("bare", "Something else", "Other", "Other", 100_000),
    ]);
    let report = d.restore_a_playlist_of_all(&mut snapshot);
    assert_eq!(0, report.resolved_track_references);
    assert_eq!(2, report.unresolved_track_references);
}

#[test]
fn an_id_only_reference_stays_unresolved_when_a_described_reference_lost_its_track() {
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![
        described(
            "gone",
            Some("Old title"),
            Some("Artist"),
            Some("Album"),
            Some(100_000),
        ),
        TrackReference::bare("bare"),
    ];
    let mut d = device(vec![track(
        "bare",
        "Something else",
        "Other",
        "Other",
        100_000,
    )]);
    let report = d.restore_a_playlist_of_all(&mut snapshot);
    assert_eq!(0, report.resolved_track_references);
    assert_eq!(2, report.unresolved_track_references);
}

#[test]
fn id_only_snapshot_without_any_described_reference_restores_on_the_same_device() {
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![TrackReference::bare("bare")];
    snapshot.playlists = vec![BackupPlaylist::new("mix", "Mix", 1, ids(&["bare"]))];
    let mut d = device(vec![track("bare", "Title", "Artist", "Album", 120_000)]);
    let report = d
        .restore(
            &snapshot,
            REPLACE,
            Sections {
                playlists: true,
                ..no_sections()
            },
        )
        .unwrap();
    assert_eq!(1, report.resolved_track_references);
    assert_eq!(0, report.unresolved_track_references);
    assert_eq!(ids(&["bare"]), only_playlist(&d).track_ids);
}

fn refused_replace_keeps_everything(
    destination_tracks: Vec<TrackDescriptor>,
    kept_playlist_tracks: &[&str],
) {
    let song = track("song", "Song", "Artist", "Album", 120_000);
    let mut source = device(vec![song]);
    create(&source, "Mix", &["song"]);
    source.record(event("song", 100));
    source.hide("song");
    source.exclusions().exclude_track(&hid("song")).unwrap();
    let encoded = source.export();

    let mut destination = device(destination_tracks);
    create(&destination, "Kept", kept_playlist_tracks);
    destination.record(event("kept", 50));
    destination.hide("kept");
    destination
        .exclusions()
        .exclude_track(&hid("kept"))
        .unwrap();
    let before = destination.files();

    let failure = destination.import_sections(&encoded, REPLACE, Sections::default());

    assert!(
        matches!(failure, Err(BackupError::LibraryUnavailable)),
        "{failure:?}"
    );
    assert_eq!(
        vec!["Kept".to_string()],
        destination
            .all_playlists()
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    );
    assert_eq!(ids(&["kept"]), event_ids(&destination));
    assert_eq!(set(&["kept"]), destination.hidden_ids());
    assert_eq!(set(&["kept"]), excluded_ids(&destination));
    assert_eq!(before, destination.files(), "not one byte changed");
}

#[test]
fn replace_restore_is_refused_while_the_device_library_reports_no_tracks() {
    refused_replace_keeps_everything(Vec::new(), &[]);
}

#[test]
fn replace_restore_is_refused_when_nothing_matches_a_non_empty_library() {
    refused_replace_keeps_everything(
        vec![track(
            "other",
            "Other",
            "Other artist",
            "Other album",
            90_000,
        )],
        &["kept"],
    );
}

#[test]
fn merge_restore_still_imports_from_an_empty_device_library() {
    let mut source = device(vec![track("song", "Song", "Artist", "Album", 120_000)]);
    create(&source, "Mix", &["song"]);
    source.record(event("song", 100));
    let encoded = source.export();

    let mut destination = device(Vec::new());
    destination.replace_playlists(&[Playlist::new("kept-id", "Kept", ids(&["kept"]))]);
    destination.record(event("kept", 50));
    let report = destination.import(&encoded, MERGE);

    assert_eq!(0, report.resolved_track_references);
    assert_eq!(1, report.unresolved_track_references);
    let names: Vec<String> = destination
        .all_playlists()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(2, names.len());
    assert!(names.contains(&"Kept".to_string()));
    assert!(names.contains(&"Mix".to_string()));
    assert_eq!(ids(&["kept"]), event_ids(&destination));
}

#[test]
fn replace_restore_of_sections_without_track_references_works_without_a_library() {
    let mut source = device(vec![track("song", "Song", "Artist", "Album", 120_000)]);
    source.desktop.theme = ThemeMode::Dark;
    source.searches().record("Виктор Цой").unwrap();
    let encoded = source.export();

    let mut destination = device(Vec::new());
    let report = destination
        .import_sections(
            &encoded,
            REPLACE,
            Sections {
                settings: true,
                recent_searches: true,
                ..no_sections()
            },
        )
        .unwrap();
    assert_eq!(
        vec![Section::RecentSearches, Section::Settings],
        report.completed_sections
    );
    assert_eq!(ThemeMode::Dark, destination.desktop.theme);
    assert_eq!(
        ids(&["Виктор Цой"]),
        destination.searches().recent(usize::MAX).unwrap()
    );
}

/// The settings alone, on a computer without the songs: nothing of them is lost, so no song is
/// told of as unmatched; the playlists' own songs are.
#[test]
fn only_references_the_restored_sections_use_may_be_unmatched() {
    let mut source = device(vec![
        track("a", "Song", "Artist", "Album", 100_000),
        track("b", "Else", "Artist", "Album", 200_000),
    ]);
    source
        .playlists()
        .create("Mix", &[TrackId::new("a")])
        .unwrap();
    source.hide("b");
    let encoded = source.export();
    for (sections, unmatched) in [
        (
            Sections {
                settings: true,
                ..no_sections()
            },
            0,
        ),
        (
            Sections {
                playlists: true,
                ..no_sections()
            },
            1,
        ),
        (
            Sections {
                playlists: true,
                hidden_tracks: true,
                ..no_sections()
            },
            2,
        ),
    ] {
        let mut other = device(vec![track("x", "Other", "Other", "Other", 300_000)]);
        let report = other
            .import_sections(&encoded, RestoreMode::Merge, sections)
            .unwrap();
        assert_eq!(unmatched, report.unresolved_track_references);
        assert_eq!(0, report.resolved_track_references);
    }
}

/// A song with guests: the phone names it by its credit, and so does the desktop now; the
/// desktop's first versions wrote the listed artists joined.
#[test]
fn a_song_with_guests_is_found_by_its_credit_and_by_its_listed_artists() {
    for (credit, found) in [
        ("Gorillaz feat. Bootie Brown", 1),
        ("Gorillaz, Bootie Brown", 1),
        ("Gorillaz", 0),
    ] {
        let mut source = device(vec![track(
            "a",
            "Dirty Harry",
            credit,
            "Demon Days",
            230_000,
        )]);
        source
            .playlists()
            .create("Mix", &[TrackId::new("a")])
            .unwrap();
        let encoded = source.export();
        let mut here = track(
            "x",
            "Dirty Harry",
            "Gorillaz feat. Bootie Brown",
            "Demon Days",
            230_000,
        );
        here.artists = vec!["Gorillaz".into(), "Bootie Brown".into()];
        let mut other = device(vec![here]);
        let sections = Sections {
            playlists: true,
            ..no_sections()
        };
        let report = other
            .import_sections(&encoded, RestoreMode::Merge, sections)
            .unwrap();
        assert_eq!(report.resolved_track_references, found, "{credit}");
    }
}
