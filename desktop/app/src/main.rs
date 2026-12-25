// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Wiring only: folders, audio, the player and the window come from their crates.

// On Windows a release build is a window program, so no console opens beside the window; a debug
// build keeps the console for the messages below.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod graphics;
mod graphics_loss;
mod renderer;

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use lj_core::{MediaCommand, MediaRepeat};
use lj_player::{Command, Player, PlayerConfig, PlayerCore, RepeatMode};

/// Files and folders given on the command line (flags and names that are neither are left out);
/// a folder plays its audio files, or those of its sub-folders (`lj_player::expand_opened`).
fn files_on_command_line() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.is_file() || p.is_dir())
        .collect()
}

/// Sends the M3U playlist files among `paths` to the window, which imports them; the rest are
/// for the player.
fn playlists_to_window(paths: Vec<PathBuf>, to_window: &lj_ui::OutsideSender) -> Vec<PathBuf> {
    let (lists, rest): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|p| lj_ui::is_playlist_file(p));
    if !lists.is_empty() {
        to_window.send(lj_ui::Outside::Open(lists));
    }
    rest
}

/// Files opened with the program after it started (from Finder or the Dock on macOS, or handed
/// over by a later start of the program): the playlists go to the window, the rest to the player,
/// or wait for it while it is not made yet, as the command line's files do.
fn open_later(
    paths: Vec<PathBuf>,
    player: &Mutex<Option<Sender<Command>>>,
    waiting: &Mutex<Vec<PathBuf>>,
    to_window: &lj_ui::OutsideSender,
) {
    let paths = playlists_to_window(paths, to_window);
    if paths.is_empty() {
        return;
    }
    // The player's place stays locked while the files wait: `main` takes the waiting files and
    // fills the place under the same lock.
    let slot = player.lock().unwrap_or_else(PoisonError::into_inner);
    match slot.as_ref() {
        Some(player) => {
            let _ = player.send(Command::OpenFiles(paths));
        }
        None => waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(paths),
    }
}

/// Where a media-controls command goes: the player's command, or `None` once it went to the
/// window (Raise, Quit, the volume, an opened playlist file).
fn media_command(command: MediaCommand, to_window: &lj_ui::OutsideSender) -> Option<Command> {
    match command {
        MediaCommand::SetRepeat(r) => Some(Command::SetRepeat(match r {
            MediaRepeat::Off => RepeatMode::Off,
            MediaRepeat::All => RepeatMode::All,
            MediaRepeat::One => RepeatMode::One,
        })),
        MediaCommand::SetShuffle(on) => Some(Command::SetShuffled(on)),
        // Unmute and Volume Up are to know that it was not Mute.
        MediaCommand::SetVolume(v) => {
            to_window.send(lj_ui::Outside::Volume(v));
            None
        }
        MediaCommand::OpenFile(path) => {
            let rest = playlists_to_window(vec![path], to_window);
            (!rest.is_empty()).then_some(Command::OpenFiles(rest))
        }
        MediaCommand::Raise => {
            to_window.send(lj_ui::Outside::Raise);
            None
        }
        MediaCommand::Quit => {
            to_window.send(lj_ui::Outside::Quit);
            None
        }
    }
}

/// What a start does with its data folder.
enum Folder {
    /// Runs on it, holding its lock (`None`: the folder cannot be locked, and the program runs as
    /// before the lock).
    Use(Option<lj_platform::instance::DataLock>),
    /// Another process has it and took this start's files: end.
    HandedOver,
    /// Another process has it and keeps it: end, having written nothing.
    Refused,
}

/// The data folder's lock for this start. When another process holds it: `paths` go to it when
/// it takes them (not tried by a start that has the first copy's place, `listener`: nobody else
/// listens), else this start waits a few seconds for it to end (a copy whose window closed is
/// saving its last files), else it gives the place up for whoever got the folder, tries that one
/// once more, and says so in a message box. `restart`: this process takes the place of one that
/// lost its graphics device; it waits longer and shows no box, as nobody started it by hand.
fn take_data_folder(
    dirs: &lj_core::AppDirs,
    paths: &[PathBuf],
    listener: &mut Option<lj_platform::instance::Listener>,
    restart: bool,
) -> Folder {
    use lj_platform::instance::{
        hand_over_late, hand_over_to_running, lock, lock_data_folder, Locked,
    };
    let handed_over = || {
        eprintln!("[app] another copy uses the data folder: the files went to it");
        Folder::HandedOver
    };
    let mut found = lock_data_folder(&dirs.data, |_| false);
    if matches!(found, Locked::Busy) {
        if listener.is_none() && hand_over_to_running(&dirs.data, &dirs.cache, paths) {
            return handed_over();
        }
        found = if restart {
            lock_data_folder(&dirs.data, lock::wait_after_restart)
        } else {
            lock_data_folder(&dirs.data, lock::wait_at_start)
        };
        // Let go of before the message box, which may stay open for long.
        if matches!(found, Locked::Busy)
            && listener.take().is_some()
            && hand_over_late(&dirs.data, &dirs.cache, paths)
        {
            return handed_over();
        }
    }
    match found {
        Locked::Held(l) => {
            // Temporary files of writes a stopped process never finished (none of a living one).
            let (data, cache) = (dirs.data.clone(), dirs.cache.clone());
            std::thread::spawn(move || {
                use lj_core::atomic_file::{
                    remove_old_temps, remove_stale_temps, OLD_CACHE_TEMPS, OLD_DATA_TEMPS,
                    STALE_TEMP_AGE,
                };
                // And those of earlier builds, by their exact names, in these two folders only.
                remove_old_temps(&data, OLD_DATA_TEMPS, STALE_TEMP_AGE);
                remove_old_temps(&cache, OLD_CACHE_TEMPS, STALE_TEMP_AGE);
                // And those of the writers with temporary names of their own (covers, the
                // lyrics index, the window's place...), each in its own folder.
                lj_ui::sweep_leftover_temps(&data, &cache);
                // The thumbnails of songs long gone or changed.
                lj_ui::trim_covers(&cache);
                for dir in [data, cache] {
                    remove_stale_temps(&dir, 2, STALE_TEMP_AGE);
                }
            });
            Folder::Use(Some(l))
        }
        Locked::Unguarded(e) => {
            eprintln!(
                "[app] the data folder {} cannot be locked ({e}): nothing keeps a second copy \
                 of the program from using it",
                dirs.data.display()
            );
            Folder::Use(None)
        }
        Locked::Busy => {
            eprintln!(
                "[app] another copy of the program uses the data folder {}: this one ends",
                dirs.data.display()
            );
            if !restart {
                let (title, text) = lj_ui::second_copy_message(&dirs.data);
                lj_platform::tell(title, &text);
            }
            Folder::Refused
        }
    }
}

fn main() -> std::process::ExitCode {
    let started = std::time::Instant::now();
    lj_platform::memory::keep_large_blocks_apart();
    // The library analysis runs in a process of its own: this program, started by itself with
    // this switch (lj-app-analysis). It opens no window and plays nothing. It starts no log of
    // its own: its standard error is the one it inherits, the log's pipe (lj_platform::log), so
    // its notes and its panics land in the app's log between the app's own lines.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == lj_app_analysis::WORKER_ARG)
    {
        return lj_app_analysis::worker_main();
    }
    // Whether this process takes the place of one that lost its graphics device.
    let restart = graphics_loss::told_at_start();
    // One running copy per data folder: a later start hands its files to the running copy, which
    // opens them as if started with them and comes to the front, and ends here. Before anything
    // else is started; it never keeps the program from starting (lj_platform::instance).
    let dirs = lj_platform::app_dirs();
    let opened_at_start = files_on_command_line();
    // A restart too: the person may have started the program again while the old process saved.
    // That one no longer listens by then.
    let part = lj_platform::instance::part_from_env();
    let mut instance =
        match lj_platform::instance::start(&dirs.data, &dirs.cache, &opened_at_start, part) {
            lj_platform::instance::Start::HandedOver => return std::process::ExitCode::SUCCESS,
            lj_platform::instance::Start::First(listener) => Some(listener),
            lj_platform::instance::Start::Alone => None,
        };
    // One process per data folder, for as long as this one runs: every other guard of the
    // folder's files holds inside one process only (lj_platform::instance::lock). Taken before a
    // file of the folder is read and before any sweep or recovery of it runs.
    let _data_lock =
        match take_data_folder(&dirs, &opened_at_start, &mut instance, restart.is_some()) {
            Folder::Use(lock) => lock,
            Folder::HandedOver => return std::process::ExitCode::SUCCESS,
            Folder::Refused => return std::process::ExitCode::FAILURE,
        };
    // Which renderer and which graphics card: before the toolkit and before any thread.
    renderer::settle(restart.map(|r| r.draw));
    // The log file in the cache folder (lj_platform::log): from here on the standard error, this
    // program's and the analysis process's, goes there too, and so does a panic. Only once the
    // data folder is held: a second copy must not move the running one's log aside.
    let renderer = renderer::described();
    if let Err(e) = lj_platform::log::start(&lj_platform::log::Header {
        app_version: env!("CARGO_PKG_VERSION"),
        renderer: &renderer,
        data: &dirs.data,
        cache: &dirs.cache,
    }) {
        eprintln!("[log] no log file: {e}");
    }
    if let Some(restart) = &restart {
        eprintln!("[app] started again after the graphics device was lost: {restart:?}");
    }
    // Files opened from Finder or the Dock arrive through the application delegate, which must be
    // in place before the window toolkit starts the run loop. They wait here for the player.
    let player_slot: Arc<Mutex<Option<Sender<Command>>>> = Arc::new(Mutex::new(None));
    let waiting: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    // The window's way in: playlist files opened with the app, and the media controls' Raise and
    // Quit. What is sent before the window is up waits for it.
    let (to_window, window_inbox) = lj_ui::outside();
    #[cfg(target_os = "macos")]
    {
        let slot = player_slot.clone();
        let waiting = waiting.clone();
        let to_window = to_window.clone();
        lj_platform::on_files_opened(move |paths| open_later(paths, &slot, &waiting, &to_window));
    }
    // The folder is this copy's, but another start had the place meanwhile: later starts are to
    // reach the copy that has the folder.
    if instance.is_none() && _data_lock.is_some() {
        instance = lj_platform::instance::listen_late(&dirs.data, &dirs.cache, part);
    }
    // Later starts of the program: their files as above, and the window to the front (also when
    // they had no files).
    let serving = instance.and_then(|listener| {
        let slot = player_slot.clone();
        let waiting = waiting.clone();
        let to_window = to_window.clone();
        listener
            .serve(move |paths| {
                open_later(paths, &slot, &waiting, &to_window);
                to_window.send(lj_ui::Outside::Raise);
            })
            .inspect_err(|e| eprintln!("[instance] not listening for later starts: {e}"))
            .ok()
    });

    graphics::listen();
    eprintln!(
        "[app] data {} | cache {}",
        dirs.data.display(),
        dirs.cache.display()
    );
    let _ = std::fs::create_dir_all(&dirs.data);
    // A backup restore a stop interrupted is finished (all new files, or all previous ones)
    // before the player or the window reads a file of it. One that cannot be finished now (a file
    // held by another program, a full disk) is tried again before every write of these files,
    // and an export or a restore is refused until it is. The program runs on meanwhile: refusing
    // its writes would lose this run's listens and hearts, and a file written meanwhile is never
    // replaced by the finishing (it stays; the restore's copies of it are kept beside it).
    match lj_backup::device::recover(&dirs.data) {
        Ok(lj_backup::device::Recovered::Nothing) => {}
        Ok(done) => eprintln!("[backup] an interrupted restore was finished: {done:?}"),
        Err(e) => eprintln!(
            "[backup] an interrupted restore is left as it is for now; it is tried again before \
             the next write: {e}"
        ),
    }
    let config = PlayerConfig {
        data_dir: Some(dirs.data.clone()),
        data_dir_is_shared: _data_lock.is_none(),
        ..PlayerConfig::default()
    };
    let tag_reader = Arc::new(lj_audio::OwnTagReader);
    // The sound device the listener chose (the system default unless they chose another), kept
    // by the player.
    let mut core = PlayerCore::with_device_output(config, Arc::new(lj_audio::AppDecoders));
    core.set_tag_reader(tag_reader.clone());
    // The end of the program, whoever asks for it.
    let ending = graphics_loss::Ending::default();
    // The system's media panel and keys: made here, on the main thread, once.
    if let Some(mut media) = lj_platform::system_media_controls() {
        let slot = player_slot.clone();
        media.set_button_handler(Box::new(move |button| {
            if let Some(player) = slot.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
                let _ = player.send(Command::Media(button));
            }
        }));
        // Repeat, shuffle, volume and a file to play go to the player; Raise and Quit to the
        // window (MPRIS on Linux; the other systems' controls send none of them).
        let slot = player_slot.clone();
        let to_window = to_window.clone();
        let ending = ending.clone();
        media.set_command_handler(Box::new(move |command| {
            if matches!(command, MediaCommand::Quit) {
                ending.leave();
            }
            let to_player = media_command(command, &to_window);
            if let Some(c) = to_player {
                if let Some(player) = slot.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
                    let _ = player.send(c);
                }
            }
        }));
        core.set_media_controls(media);
    }
    // SMART: the engine over the stored analysis, on a thread of its own; it reads the listens
    // the player writes from the player's own copy of the log, and nothing until the library
    // arrives.
    let smart = Arc::new(lj_smart_service::SmartService::start(
        lj_smart_service::ServiceConfig {
            models_dir: lj_app_analysis::locate_models(),
            history: core.history().map(|h| h.shared_history()),
            smart_log: core.history().map(|h| h.smart_log()),
            // Settings → SMART reads the status when it changes, not on a timer.
            on_status: Some({
                let to_window = to_window.clone();
                Box::new(move || to_window.send(lj_ui::Outside::SmartStatus))
            }),
            ..lj_smart_service::ServiceConfig::new(dirs.data.clone())
        },
    ));
    core.set_smart_planner(smart.planner());
    let player = Arc::new(Player::start(core));
    smart.connect(player.sender());
    {
        let mut slot = player_slot.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(player.sender());
        // The queue is there, paused at its place: it goes on if it played before the restart.
        for command in restart.iter().flat_map(|r| r.commands()) {
            player.send(command);
        }
        let mut opened =
            std::mem::take(&mut *waiting.lock().unwrap_or_else(PoisonError::into_inner));
        opened.extend(playlists_to_window(opened_at_start, &to_window));
        if !opened.is_empty() {
            player.send(Command::OpenFiles(opened));
        }
    }
    // The library analysis: it starts after the first scan (the window passes the library on);
    // without models it says so in Settings and does nothing.
    let analysis = Arc::new(lj_app_analysis::Analysis::start(
        lj_app_analysis::Config::for_app(dirs.data.clone()),
    ));
    {
        let analysis = analysis.clone();
        player.subscribe(Box::new(move |s| analysis.set_playing(s.playing)));
    }
    // A song SMART starts from that is not analysed yet is analysed first.
    {
        let analysis = Arc::downgrade(&analysis);
        smart.connect_analysis(Arc::new(move |track, reply| match analysis.upgrade() {
            Some(analysis) => analysis.analyse_first(track, reply),
            None => reply(None),
        }));
    }
    // New analysis is read by SMART when the analysis stops (now and then while it runs).
    {
        let smart = smart.clone();
        analysis.watch(Box::new(move |s| smart.set_analysis_running(s.active())));
    }
    // What every end of the program does, whichever way it comes. The jobs on music files are told
    // first and waited for last: the file being written is finished, however long it takes.
    let writing = lj_ui::Writing::default();
    let save = {
        let writing = writing.clone();
        let player = player.clone();
        let analysis = analysis.clone();
        let smart = smart.clone();
        let data = dirs.data.clone();
        let serving = Arc::new(Mutex::new(serving));
        move || {
            // A start from now on is a new first copy: files handed to this one would be lost.
            drop(
                serving
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take(),
            );
            writing.end();
            // Saves the queue and writes the listen in progress.
            player.shutdown();
            // Tells the analysis process to stop; what it did is saved.
            analysis.shutdown();
            smart.shutdown();
            lj_ui::wait_settings_saved(&data);
            lj_ui::finish_writing(&data);
            writing.wait();
        }
    };
    // Once: a second call only waits for the first, should that be under way on another thread.
    let save_and_end = {
        let ending = ending.clone();
        let save = save.clone();
        move || ending.once(&save)
    };
    // `kill`, Ctrl+C in a terminal and the end of a session elsewhere than on Windows: the same
    // end as Quit.
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let quit = lj_platform::quit_app;
        #[cfg(not(target_os = "macos"))]
        let quit = {
            let to_window = to_window.clone();
            let ending = ending.clone();
            move || {
                ending.leave();
                to_window.send(lj_ui::Outside::Quit)
            }
        };
        if let Err(e) = lj_platform::on_quit_signal(quit) {
            eprintln!("[app] signals end the program without its saving: {e}");
        }
    }
    // Quit on macOS (the menu, ⌘Q, the Dock, logging out) ends the program without coming back
    // from the window's loop, so the lines after it never run: the save is done here. The window
    // could not answer while a file is finished: it goes first.
    #[cfg(target_os = "macos")]
    {
        let save_and_end = save_and_end.clone();
        let writing = writing.clone();
        lj_platform::on_will_terminate(move || {
            if lj_ui::still_writing(&writing) {
                lj_platform::hide_all_windows();
            }
            save_and_end();
            lj_platform::log::finish();
        });
    }
    // Signing out of Windows, restarting or shutting down stops the program without closing its
    // window, so `run` below never returns: the save is done here as well. While a music file or
    // a playlist is written Windows is asked for more than its few seconds.
    #[cfg(target_os = "windows")]
    {
        let writing = writing.clone();
        lj_platform::session_end_waits_for(move || {
            lj_ui::still_writing(&writing).then(lj_ui::saving_words)
        });
        lj_platform::on_session_end(save_and_end.clone());
    }
    // A graphics device that is lost takes the window with it: the program starts again.
    graphics_loss::watch(
        started,
        restart,
        ending,
        graphics_loss::Work {
            look: {
                let player = player.clone();
                Box::new(move || {
                    let now = player.state();
                    graphics_loss::Playing {
                        playing: now.playing,
                        sleep: now.sleep_timer,
                    }
                })
            },
            save: Box::new(save),
        },
    );
    let deps = lj_ui::Deps {
        dirs,
        tag_reader,
        player: player.clone(),
        analysis: analysis.clone(),
        smart: smart.clone(),
        outside: window_inbox,
        writing,
    };
    let result = lj_ui::run(deps);
    save_and_end();
    let code = match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[app] {e}");
            std::process::ExitCode::FAILURE
        }
    };
    // The last lines are in the log (and the terminal) before the program ends.
    lj_platform::log::finish();
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MPRIS: loop, shuffle and a file to play reach the player; the volume, Raise, Quit and a
    /// playlist file reach the window.
    #[test]
    fn media_commands_go_to_the_player_or_the_window() {
        let (tx, inbox) = lj_ui::outside();
        let dir = std::env::temp_dir().join(format!("lj-app-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join("mix.m3u8");
        std::fs::write(&list, "#EXTM3U\n").unwrap();
        let song = dir.join("song.flac");
        assert!(matches!(
            media_command(MediaCommand::SetRepeat(MediaRepeat::One), &tx),
            Some(Command::SetRepeat(RepeatMode::One))
        ));
        assert!(matches!(
            media_command(MediaCommand::SetShuffle(true), &tx),
            Some(Command::SetShuffled(true))
        ));
        assert!(media_command(MediaCommand::SetVolume(0.25), &tx).is_none());
        assert!(matches!(
            media_command(MediaCommand::OpenFile(song.clone()), &tx),
            Some(Command::OpenFiles(p)) if p == [song.clone()]
        ));
        assert!(media_command(MediaCommand::OpenFile(list.clone()), &tx).is_none());
        assert!(media_command(MediaCommand::Raise, &tx).is_none());
        assert!(media_command(MediaCommand::Quit, &tx).is_none());
        let sent: Vec<String> = inbox
            .drain()
            .into_iter()
            .map(|o| format!("{o:?}"))
            .collect();
        assert_eq!(
            sent,
            [
                "Volume(0.25)".to_string(),
                format!("Open([{list:?}])"),
                "Raise".to_string(),
                "Quit".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
