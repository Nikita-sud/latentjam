// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's words, in the window's language (`crate::i18n`): the phone's strings where the
//! phone has them ("Click" for "Tap"), the desktop's own where it has none. Each is looked up
//! when a view is built, so a change of language shows on the next frame. The plain texts are
//! the generated `i18n::text` functions; the ones with numbers and names are put together here.

use std::fmt::Display;

use crate::i18n::{self, fmt, tmpl};

pub use crate::i18n::text::*;

/// The app's name: the same in every language.
pub const APP: &str = "LatentJam";
/// The zoom buttons' faces (their names are the tooltips).
pub const MAP_ZOOM_IN_GLYPH: &str = "+";
pub const MAP_ZOOM_OUT_GLYPH: &str = "\u{2212}";
/// Where the source code is.
pub const SOURCE_URL: &str = "github.com/Nikita-sud/latentjam";
/// The pages About opens.
pub const SOURCE_PAGE: &str = "https://github.com/Nikita-sud/latentjam";
pub const ISSUES_PAGE: &str = "https://github.com/Nikita-sud/latentjam/issues";

fn f(template: &str, args: &[&dyn Display]) -> String {
    fmt(template, args)
}

/// A count's form: the plural's text for `n`, with `n` in it.
fn count(form: fn(u64) -> &'static str, n: usize) -> String {
    f(form(n as u64), &[&n])
}

/// "Artist variety"'s five levels.
pub fn artist_variety_levels() -> [&'static str; 5] {
    [
        variety_off(),
        variety_low(),
        variety_balanced(),
        variety_high(),
        variety_max(),
    ]
}

/// The equalizer's presets.
pub fn preset_names() -> [&'static str; 5] {
    [
        preset_flat(),
        preset_bass(),
        preset_treble(),
        preset_vocal(),
        preset_electronic(),
    ]
}

pub fn source() -> String {
    f(tmpl::source_line(), &[&SOURCE_URL])
}

/// While the analysis is not done: SMART plans with what it has. Below `required` analysed
/// tracks every queue is planned from tags (the engine's corpus gate); above, from the analysed
/// tracks, and from tags when the starting track is not analysed yet.
pub fn mode_smart_learning(done: usize, total: usize, required: usize) -> String {
    if done < required {
        f(
            tmpl::mode_smart_learning_tags(),
            &[&done, &total, &required],
        )
    } else {
        f(tmpl::mode_smart_learning_mixed(), &[&done, &total])
    }
}

/// `count_regions`.
pub fn regions(n: usize) -> String {
    count(tmpl::regions, n)
}

/// `map_headline_worlds_partial`, "Click" for "Tap".
pub fn map_headline_worlds_partial(claimed: usize, drawn: &str, regions: &str) -> String {
    f(
        tmpl::map_headline_worlds_partial(),
        &[&claimed, &drawn, &regions],
    )
}

/// `map_headline_plays`.
pub fn map_headline_plays(tracks: &str, percent: i32) -> String {
    f(tmpl::map_headline_plays(), &[&tracks, &percent])
}

/// `map_headline_never_played`.
pub fn map_headline_never_played(n: i32, total: &str, region: &str, percent: i32) -> String {
    f(
        tmpl::map_headline_never_played(),
        &[&n, &total, &region, &percent],
    )
}

/// `map_headline_skips`.
pub fn map_headline_skips(region: &str, percent: i32) -> String {
    f(tmpl::map_headline_skips(), &[&region, &percent])
}

/// `map_headline_unplayed_total`.
pub fn map_headline_unplayed_total(n: i32, total: &str) -> String {
    f(tmpl::map_headline_unplayed_total(), &[&n, &total])
}

/// `map_region_unplayed`.
pub fn map_region_unplayed(n: i32) -> String {
    f(tmpl::map_region_unplayed(), &[&n])
}

/// A region's size in the region list (`count_tracks`, kept in one piece: the list's hint
/// column splits key names at spaces).
pub fn map_region_size(n: usize) -> String {
    tracks(n).replace(' ', "\u{a0}")
}

/// `map_dot_outside_hint`.
pub fn map_dot_outside_hint(region: &str) -> String {
    f(tmpl::map_dot_outside_hint(), &[&region])
}

/// `map_empty_too_large`.
pub fn map_too_large(tracks: &str, cap: &str) -> String {
    f(tmpl::map_too_large(), &[&tracks, &cap])
}

/// "On repeat: %1$s": the heading's own words in capitals, the artist's name as written.
pub fn for_you_on_repeat(artist: &str) -> String {
    f(tmpl::for_you_on_repeat(), &[&artist])
}

/// `foryou_kicker_played_times`.
pub fn for_you_played_times(n: i32) -> String {
    let n = n.max(0) as usize;
    count(tmpl::for_you_played_times, n)
}

/// `foryou_caption_played_before`.
pub fn for_you_played_before(n: i32) -> String {
    count(tmpl::for_you_played_before, n.max(0) as usize)
}

/// `foryou_caption_left_turn`.
pub fn for_you_if_you_like(title: &str) -> String {
    f(tmpl::for_you_if_you_like(), &[&title])
}

pub fn tracks(n: usize) -> String {
    count(tmpl::count_tracks, n)
}

pub fn albums(n: usize) -> String {
    count(tmpl::count_albums, n)
}

pub fn artists(n: usize) -> String {
    count(tmpl::count_artists, n)
}

pub fn genres(n: usize) -> String {
    count(tmpl::count_genres, n)
}

pub fn queue_count(n: usize) -> String {
    format!("{} \u{b7} {n}", queue())
}

pub fn playing_from(source: &str) -> String {
    f(tmpl::playing_from(), &[&source])
}

pub fn sleep_minutes(m: i32) -> String {
    count(tmpl::sleep_minutes, m.max(0) as usize)
}

pub fn sleep_remaining(m: i64) -> String {
    f(tmpl::sleep_remaining(), &[&m])
}

pub fn search_hint(n: usize) -> String {
    count(tmpl::search_hint, n)
}

pub fn search_none(q: &str) -> String {
    f(tmpl::search_none(), &[&q])
}

/// The caption over search results: "9 TRACKS".
pub fn search_count(n: usize) -> String {
    i18n::upper(&tracks(n))
}

pub fn scan_progress(done: usize, found: usize) -> String {
    if found == 0 {
        scan_looking().to_string()
    } else {
        f(tmpl::scan_progress(), &[&done, &found])
    }
}

pub fn mode_tooltip(mode: &str) -> String {
    f(tmpl::mode_tooltip(), &[&mode])
}

/// Why the analysis cannot go on, under "Analysis stopped".
pub fn analysis_stop_reason(why: lj_app_analysis::StopReason) -> &'static str {
    use lj_app_analysis::StopReason as R;
    match why {
        R::Updated => analysis_stopped_updated(),
        R::Models => analysis_stopped_models(),
        R::NotStarted => analysis_stopped_start(),
        R::Crashes => analysis_stopped_crashes(),
        R::NoAnswer => analysis_stopped_no_answer(),
        R::NotSaved => analysis_stopped_not_saved(),
    }
}

/// Why a file could not be analysed, in the list of those.
pub fn analysis_failure_reason(why: lj_app_analysis::FailureReason) -> &'static str {
    use lj_app_analysis::FailureReason as R;
    match why {
        R::Skipped => analysis_file_skipped(),
        R::TooLong => analysis_file_too_long(),
        R::Earlier => analysis_file_earlier(),
        R::Unreadable => analysis_file_unreadable(),
        R::Unusable => analysis_file_unusable(),
        R::Other => analysis_file_other(),
    }
}

/// Why the analysis runs slower now.
pub fn analysis_slower(why: lj_app_analysis::Slower) -> &'static str {
    match why {
        lj_app_analysis::Slower::Playing => analysis_slower_playing(),
        lj_app_analysis::Slower::OnBattery => analysis_slower_battery(),
        lj_app_analysis::Slower::PlayingOnBattery => analysis_slower_playing_battery(),
    }
}

/// "m:ss", or "h:mm:ss" past an hour (the same in every language, as on the phone).
pub fn time(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn listens(n: usize) -> String {
    count(tmpl::listens, n)
}

pub fn folders_line(folders: usize, tracks: usize) -> String {
    if folders == 0 {
        return self::tracks(tracks);
    }
    format!(
        "{} \u{2022} {}",
        folders_count(folders),
        self::tracks(tracks)
    )
}

pub fn folders_count(n: usize) -> String {
    count(tmpl::count_folders, n)
}

pub fn favorites_added(n: usize) -> String {
    count(tmpl::favorites_added, n)
}

/// "N were already in favorites", after how many were added.
pub fn favorites_already(n: usize) -> String {
    count(tmpl::favorites_already, n)
}

pub fn favorites_removed(n: usize) -> String {
    count(tmpl::favorites_removed, n)
}

pub fn hidden(n: usize) -> String {
    count(tmpl::hidden, n)
}

pub fn interrupted_saves_body(n: usize) -> String {
    count(tmpl::interrupted_saves_body, n)
}

/// "A whole copy of the song was put beside the file: Song (original).flac"
pub fn interrupted_forget_kept(file: &str) -> String {
    f(tmpl::interrupted_forget_kept(), &[&file])
}

pub fn tag_recovery_done(n: usize) -> String {
    count(tmpl::tag_recovery_done, n)
}

pub fn tag_recovery_undone(n: usize) -> String {
    count(tmpl::tag_recovery_undone, n)
}

pub fn tag_recovery_left(n: usize) -> String {
    count(tmpl::tag_recovery_left, n)
}

pub fn tag_recovery_waiting(n: usize) -> String {
    count(tmpl::tag_recovery_waiting, n)
}

pub fn playlist_created(name: &str) -> String {
    f(tmpl::playlist_created(), &[&name])
}
pub fn playlist_deleted(name: &str) -> String {
    f(tmpl::playlist_deleted(), &[&name])
}
pub fn added_to_playlist(name: &str) -> String {
    f(tmpl::added_to_playlist(), &[&name])
}
pub fn removed_from_playlist(name: &str) -> String {
    f(tmpl::removed_from_playlist(), &[&name])
}
pub fn m3u_imported_all(n: usize) -> String {
    count(tmpl::m3u_imported_all, n)
}
/// "Imported 3 of 5 tracks": the plural follows the whole.
pub fn m3u_imported_partial(found: usize, of: usize) -> String {
    f(tmpl::m3u_imported_partial(of as u64), &[&found, &of])
}
/// "Found 3 of 5 tracks": the plural follows the whole.
pub fn m3u_import_found(found: usize, of: usize) -> String {
    f(tmpl::m3u_import_found(of as u64), &[&found, &of])
}
pub fn m3u_import_playlists(n: usize) -> String {
    count(tmpl::m3u_import_playlists, n)
}
pub fn m3u_import_skipped(n: usize) -> String {
    count(tmpl::m3u_import_skipped, n)
}
pub fn new_playlist_count(n: usize) -> String {
    count(tmpl::new_playlist_count, n)
}
pub fn second_copy(folder: &str) -> String {
    f(tmpl::second_copy(), &[&folder])
}
pub fn m3u_exported(file: &str) -> String {
    f(tmpl::m3u_exported(), &[&file])
}
/// "Playlist saved as Mix.m3u8. 2 of its tracks aren't on this computer and were left out."
pub fn m3u_exported_left_out(file: &str, left_out: usize) -> String {
    f(
        tmpl::m3u_exported_left_out(left_out as u64),
        &[&file, &left_out],
    )
}
/// "Backup exported. 3 lines of the listening history, the playlists or the heart times didn't
/// fit in it and were left out; …"
pub fn backup_exported_left_out(n: usize) -> String {
    count(tmpl::backup_exported_left_out, n)
}
pub fn m3u_stream(scheme: &str) -> String {
    f(tmpl::m3u_stream(), &[&scheme])
}
/// "Backup restored; 3 track references could not be matched on this device."
pub fn backup_restored_unmatched(n: usize) -> String {
    f(tmpl::backup_restored_unmatched(), &[&n])
}
pub fn backup_decisions_not_kept(n: usize) -> String {
    count(tmpl::backup_decisions_not_kept, n)
}
/// The history import's lines: "Listens read: 5000" and the summary's counts.
pub fn history_import_progress(n: u64) -> String {
    f(tmpl::history_import_progress(), &[&n])
}
pub fn history_import_imported(n: usize) -> String {
    f(tmpl::history_import_imported(), &[&n])
}
pub fn history_import_songs(n: usize) -> String {
    f(tmpl::history_import_songs(), &[&n])
}
pub fn history_import_not_in_library(n: u64) -> String {
    f(tmpl::history_import_not_in_library(), &[&n])
}
pub fn history_import_already_present(n: usize) -> String {
    f(tmpl::history_import_already_present(), &[&n])
}
pub fn history_import_over_limit(n: usize) -> String {
    f(tmpl::history_import_over_limit(), &[&n])
}
pub fn history_import_unreadable(n: u64) -> String {
    f(tmpl::history_import_unreadable(), &[&n])
}
/// The empty library page when nothing LatentJam plays is in `folders`, which were read: the one
/// folder by its name (its whole path when it has none, such as a drive's root), several by how
/// many they are.
pub fn library_no_music(folders: &[std::path::PathBuf]) -> String {
    match folders {
        [one] => {
            let name = one.file_name().unwrap_or(one.as_os_str());
            f(tmpl::library_no_music(), &[&name.to_string_lossy()])
        }
        _ => count(tmpl::library_no_music_folders, folders.len()),
    }
}
/// The line under [`library_no_music`]: what the scan picks up, from its own list.
pub fn library_no_music_hint() -> String {
    let kinds = lj_core::library::AUDIO_EXTENSIONS.join(", ").to_uppercase();
    f(tmpl::library_no_music_hint(), &[&kinds])
}
pub fn playlist_missing(n: usize) -> String {
    count(tmpl::playlist_missing, n)
}
pub fn bulk_files(n: usize) -> String {
    count(tmpl::count_files, n)
}
/// "+N more images in the file, kept" under the editor's cover.
pub fn cover_more(n: usize) -> String {
    count(tmpl::cover_more, n)
}
pub fn bulk_refused(n: usize) -> String {
    count(tmpl::bulk_refused, n)
}
/// "and N more" under a list of files cut short.
pub fn bulk_more(n: usize) -> String {
    count(tmpl::bulk_more, n)
}
pub fn bulk_not_changed(n: usize) -> String {
    count(tmpl::bulk_not_changed, n)
}
pub fn bulk_saving(done: usize, of: usize) -> String {
    f(tmpl::bulk_saving(), &[&done, &of])
}
/// A file and why its tags are as they were.
pub fn bulk_file_reason(file: &str, why: &str) -> String {
    f(tmpl::bulk_file_reason(), &[&file, &why])
}
pub fn bulk_result(saved: usize, of: usize) -> String {
    f(tmpl::bulk_result(), &[&saved, &of])
}
/// "N of M · about X min left" (the phone's notification line), or "N of M" before there is a
/// pace.
pub fn analysis_progress(done: usize, total: usize, minutes: Option<u32>) -> String {
    match minutes {
        Some(m) => f(tmpl::analysis_progress_eta(), &[&done, &total, &m]),
        None => f(tmpl::analysis_progress(), &[&done, &total]),
    }
}

/// "N of M tracks analysed".
pub fn analysis_done(done: usize, total: usize) -> String {
    f(tmpl::analysis_done(), &[&done, &total])
}

/// "Paused by you · N of M analysed".
pub fn analysis_paused(done: usize, total: usize) -> String {
    f(tmpl::analysis_paused(), &[&done, &total])
}

/// "Could not analyse: N".
pub fn analysis_failed(n: usize) -> String {
    f(tmpl::analysis_failed(), &[&n])
}

/// The sidebar's line while the analysis runs: "Analysing · N of M".
pub fn analysis_sidebar(done: usize, total: usize) -> String {
    f(tmpl::analysis_sidebar(), &[&done, &total])
}

pub fn hidden_count(n: usize) -> String {
    count(tmpl::hidden_count, n)
}
pub fn comparison(delta_ms: i64, days: i32) -> String {
    let t = duration_words(delta_ms.abs());
    if delta_ms > 0 {
        f(tmpl::comparison_more(), &[&t, &days])
    } else if delta_ms < 0 {
        f(tmpl::comparison_less(), &[&t, &days])
    } else {
        f(tmpl::comparison_same(), &[&days])
    }
}
pub fn comparison_first(days: i32) -> String {
    f(tmpl::comparison_first(), &[&days])
}
/// "41 h 12 min", "52 min", "< 1 min", and "0 min" for nothing at all (the phone's
/// `durationLabel`).
pub fn duration_words(ms: i64) -> String {
    if (1..60_000).contains(&ms) {
        return under_minute().to_string();
    }
    let min = ms.max(0) / 60_000;
    let (h, m) = (min / 60, min % 60);
    match (h, m) {
        (0, m) => format!("{m} {}", minutes_short()),
        (h, 0) => format!("{h} {}", hours_short()),
        (h, m) => format!("{h} {} {m} {}", hours_short(), minutes_short()),
    }
}
/// How long songs of these lengths play (the phone's `playlistDurationLabel`): "3 min+" when some
/// lengths are not known, nothing when none is.
pub fn playing_time(lengths: impl IntoIterator<Item = i64>) -> Option<String> {
    let (mut sum, mut whole) = (0i64, true);
    for ms in lengths {
        whole &= ms > 0;
        sum = sum.saturating_add(ms.max(0));
    }
    let more = if whole { "" } else { "+" };
    (sum > 0).then(|| format!("{}{more}", duration_words(sum)))
}
/// "on 3 days · 12 listens".
pub fn on_days(days: i32, plays: i32) -> String {
    let d = count(tmpl::on_days, days.max(0) as usize);
    format!("{d} \u{b7} {}", listens(plays.max(0) as usize))
}
pub fn week_days(n: i32) -> String {
    f(tmpl::week_days(), &[&n])
}
/// "12 d": a number of days, short (the phone's `stats_days_short`).
pub fn days(n: i64) -> String {
    format!("{n} {}", days_short())
}
pub fn days_ago(n: i64) -> String {
    match n {
        0 => stats_today().to_string(),
        1 => yesterday().to_string(),
        n => count(tmpl::days_ago, n.max(0) as usize),
    }
}
pub fn stats_months_ago(n: i64) -> String {
    count(tmpl::stats_months_ago, n.max(0) as usize)
}
pub fn stats_years_ago(n: i64) -> String {
    count(tmpl::stats_years_ago, n.max(0) as usize)
}
pub fn stats_calendar_days(n: usize) -> String {
    count(tmpl::stats_calendar_days, n)
}
pub fn stats_last_months(n: usize) -> String {
    count(tmpl::stats_last_months, n)
}
pub fn stats_days_of_music(n: i64) -> String {
    count(tmpl::stats_days_of_music, n.max(0) as usize)
}
pub fn stats_of_100(n: u32) -> String {
    f(tmpl::stats_of_100(), &[&n])
}
pub fn stats_sessions(n: i32) -> String {
    count(tmpl::stats_sessions, n.max(0) as usize)
}
/// "312 of 5,000".
pub fn stats_x_of_y(x: i32, y: i32) -> String {
    let n = |n: i32| i18n::count(n.max(0) as u64);
    f(tmpl::stats_x_of_y(), &[&n(x), &n(y)])
}
pub fn stats_decade(year: i32) -> String {
    f(tmpl::stats_decade(), &[&year])
}
pub fn stats_locked_plays(n: i32) -> String {
    count(tmpl::stats_locked_plays, n.max(0) as usize)
}
/// "12 new tracks · 3 new artists".
pub fn stats_new_counts(tracks: i32, artists: i32) -> String {
    let t = count(tmpl::stats_new_tracks_count, tracks.max(0) as usize);
    let a = count(tmpl::stats_new_artists_count, artists.max(0) as usize);
    format!("{t} \u{b7} {a}")
}
pub fn stats_new_previous(days: i32, percent: u32) -> String {
    let share = i18n::percent(percent as i32);
    f(tmpl::stats_new_previous(), &[&days, &share])
}
pub fn stats_log_age(days: i32) -> String {
    count(tmpl::stats_log_age, days.max(0) as usize)
}
/// "3 days ago: 12 listens · 41 min": one bar of the chart.
pub fn stats_bar_summary(when: &str, plays: i32, played_ms: i64) -> String {
    f(
        tmpl::stats_bar_summary(),
        &[
            &when,
            &listens(plays.max(0) as usize),
            &duration_words(played_ms),
        ],
    )
}
pub fn listened_caption(period: &str) -> String {
    format!("{} \u{b7} {}", listened(), i18n::upper(period))
}
/// "Level reserve: −3 dB".
pub fn level_reserve(db: f32) -> String {
    f(tmpl::level_reserve(), &[&db_number(db)])
}
/// "−3 dB", "+1.5 dB", "0 dB".
pub fn db_words(db: f32) -> String {
    f(tmpl::db_value(), &[&db_number(db)])
}
/// The rate the equalizer's graph is drawn for: "48 kHz", or "Preview at 48 kHz" with none open.
pub fn eq_rate(rate: Option<u32>, drawn: i32) -> String {
    let khz = trim_khz(drawn as f32);
    match rate {
        Some(_) => format!("{khz} kHz"),
        None => f(tmpl::freq_preview(), &[&khz]),
    }
}
/// Hertz as kilohertz, with no trailing ".0": "44.1", "48".
pub fn trim_khz(hz: f32) -> String {
    trim_num(hz / 1000.0)
}
/// Why one song did not play, by its title.
pub fn song_cannot_play(file: &lj_player::FailedFile) -> String {
    let title = match file.title.trim() {
        "" => untitled(),
        title => title,
    };
    let form = match file.unsupported {
        true => tmpl::song_unsupported(),
        false => tmpl::song_unreadable(),
    };
    f(form, &[&title])
}
/// "Next: Title — Artist".
pub fn next_up(title: &str, artist: &str) -> String {
    f(
        tmpl::next_up(),
        &[&i18n::join(&[title, artist], " \u{2014} ")],
    )
}
/// "Output: DacMagic": the output the level is for.
pub fn output_route(name: &str) -> String {
    f(tmpl::output_route(), &[&name])
}
/// "System default (MacBook Pro Speakers)", or without a name where the system gives none.
pub fn output_system_default_named(name: Option<&str>) -> String {
    match name {
        Some(name) => f(tmpl::output_system_default_named(), &[&name]),
        None => output_system_default().to_string(),
    }
}
/// Decibels with their sign, to a tenth: "−3", "+1.5", "0".
pub fn db_number(db: f32) -> String {
    let r = (db * 10.0).round() / 10.0;
    if r == 0.0 {
        "0".to_string()
    } else if r < 0.0 {
        format!("\u{2212}{}", trim_num(-r))
    } else {
        format!("+{}", trim_num(r))
    }
}
fn trim_num(v: f32) -> String {
    let s = format!("{v:.1}");
    i18n::decimal(s.strip_suffix(".0").unwrap_or(&s))
}
/// "This track is reduced by 3.5 dB.": the reduction to a tenth, written as the phone's
/// `formatReductionDb` writes it (always one decimal).
pub fn normalization_reduced(db: f32) -> String {
    let figure = format!("{:.1}", (db * 10.0).round() / 10.0);
    f(tmpl::normalization_reduced(), &[&i18n::decimal(&figure)])
}
pub fn seconds(n: i32) -> String {
    f(tmpl::seconds(), &[&n])
}
pub fn version_line(v: &str) -> String {
    format!("{} {}", version(), i18n::isolate(v))
}
/// "34.2 MB", "120 MB", "512 KB".
pub fn size_words(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        crate::app::duplicates::megabytes(i64::try_from(bytes).unwrap_or(i64::MAX))
    } else {
        f(
            tmpl::kilobytes(),
            &[&((bytes as f64 / 1000.0).round() as u64)],
        )
    }
}
/// "1 010 kbps" (the number already grouped).
pub fn kbps_words(grouped: &str) -> String {
    f(tmpl::kbps(), &[&grouped])
}
/// The macOS menu bar's words.
#[cfg(target_os = "macos")]
pub fn menu_titles() -> lj_platform::MenuTitles {
    let s = |t: &str| t.to_string();
    lj_platform::MenuTitles {
        about: menu_about_app(),
        settings: s(menu_settings()),
        services: s(menu_services()),
        hide: menu_hide_app(),
        hide_others: s(menu_hide_others()),
        show_all: s(menu_show_all()),
        quit: menu_quit_app(),
        file: s(menu_file()),
        add_folder: s(menu_add_folder()),
        refresh: s(menu_refresh()),
        close_window: s(menu_close_window()),
        view: s(menu_view()),
        search: s(menu_search()),
        queue: s(menu_queue()),
        lyrics: s(menu_lyrics()),
        player: s(menu_player()),
        pages: [
            tab_for_you(),
            tab_map(),
            tab_playlists(),
            tab_tracks(),
            tab_albums(),
            tab_artists(),
            tab_genres(),
            tab_folders(),
            tab_statistics(),
        ]
        .map(s),
        back: s(menu_back()),
        full_screen: s(menu_full_screen()),
        controls: s(menu_controls()),
        play_pause: s(menu_play_pause()),
        next: s(menu_next()),
        previous: s(menu_previous()),
        volume_up: s(menu_volume_up()),
        volume_down: s(menu_volume_down()),
        mute: s(menu_mute()),
        shuffle: s(menu_shuffle()),
        repeat: s(menu_repeat()),
        track: s(menu_track()),
        favorite: s(menu_favorite()),
        information: s(menu_information()),
        edit_tags: s(menu_edit_tags()),
        window: s(menu_window()),
        minimize: s(menu_minimize()),
        zoom: s(menu_zoom()),
        bring_all_to_front: s(menu_bring_all_to_front()),
    }
}

/// The macOS menu items naming the app.
#[cfg(target_os = "macos")]
pub fn menu_about_app() -> String {
    f(tmpl::menu_about(), &[&APP])
}
#[cfg(target_os = "macos")]
pub fn menu_hide_app() -> String {
    f(tmpl::menu_hide(), &[&APP])
}
#[cfg(target_os = "macos")]
pub fn menu_quit_app() -> String {
    f(tmpl::menu_quit(), &[&APP])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time(0), "0:00");
        assert_eq!(time(65_400), "1:05");
        assert_eq!(time(3_725_000), "1:02:05");
        assert_eq!(time(-5), "0:00");
    }

    #[test]
    fn plurals() {
        assert_eq!(tracks(1), "1 track");
        assert_eq!(tracks(12), "12 tracks");
        assert_eq!(queue_count(3), "Queue \u{b7} 3");
        crate::i18n::set(crate::i18n::Lang::Pl);
        assert_eq!(tracks(1), "1 utwór");
        assert_eq!(tracks(3), "3 utwory");
        assert_eq!(tracks(5), "5 utworów");
        crate::i18n::set(crate::i18n::Lang::En);
    }

    #[test]
    fn durations_and_levels_keep_their_numbers() {
        assert_eq!(duration_words(0), "0 min");
        assert_eq!(duration_words(1), "< 1 min");
        assert_eq!(duration_words(59_999), "< 1 min");
        assert_eq!(playing_time([200_000, 0]).as_deref(), Some("3 min+"));
        assert_eq!(playing_time([200_000, 1]).as_deref(), Some("3 min"));
        assert_eq!(playing_time([0, 0]), None);
        assert_eq!(duration_words(52 * 60_000), "52 min");
        assert_eq!(duration_words(120 * 60_000), "2 h");
        assert_eq!(db_words(-3.0), "\u{2212}3 dB");
        assert_eq!(level_reserve(1.5), "Level reserve: +1.5 dB");
        assert_eq!(days_ago(3), "3 days ago");
        assert_eq!(source(), "Source code: github.com/Nikita-sud/latentjam");
    }

    #[test]
    fn decimals_are_written_as_the_language_writes_them() {
        use crate::i18n::{set, Lang};
        set(Lang::En);
        assert_eq!(db_number(-0.5), "\u{2212}0.5");
        assert_eq!(trim_khz(44_100.0), "44.1");
        assert!(normalization_reduced(3.0).contains("3.0"));
        assert_eq!(size_words(34_200_000), "34.2 MB");
        set(Lang::De);
        assert_eq!(db_number(-0.5), "\u{2212}0,5");
        assert_eq!(db_number(3.0), "+3");
        assert_eq!(db_number(0.0), "0");
        assert_eq!(db_words(1.5), "+1,5 dB");
        assert_eq!(trim_khz(44_100.0), "44,1");
        assert_eq!(trim_khz(48_000.0), "48");
        assert_eq!(eq_rate(Some(44_100), 44_100), "44,1 kHz");
        assert!(normalization_reduced(3.46).contains("3,5"));
        assert_eq!(size_words(34_200_000), "34,2 MB");
        // From 100 MB up a decimal says nothing; under 1 MB there are kilobytes.
        assert_eq!(size_words(120_400_000), "120 MB");
        assert_eq!(size_words(850_000), "850 KB");
        set(Lang::PtBr);
        assert_eq!(db_number(1.5), "+1,5");
        set(Lang::Ar);
        assert_eq!(trim_khz(44_100.0), "44\u{66b}1");
        set(Lang::En);
    }
}
