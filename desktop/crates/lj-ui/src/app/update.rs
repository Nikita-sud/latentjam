// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Everything that changes the window's state.

use std::sync::Arc;

use iced::futures::channel::oneshot;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::{window, Point, Rectangle, Size, Task};
use lj_library::{AlbumSort, SongSortDirection};
use lj_player::{Command, PickSurface, QueueSource, QueueSourceKind, TrackDescriptor, TrackId};

use super::keys::{self, Action};
use super::library::{self, Item, Lib, Sections};
use super::queue_edits::QueueEdit;
use super::{
    Act, App, MenuKind, Message, OpenMenu, Page, Panel, QueueEvent, RowEvent, MAIN_LIST,
    QUEUE_LIST, SEARCH_FIELD, SUBMENU_MIN,
};
use crate::covers::Done;
use crate::theme::accent::Accent;
use crate::theme::{size, Look, Shape};
use crate::ui::menu::{self, Entry};
use crate::ui::selection;
use crate::ui::vlist::Offsets;

/// Runs `f` on a thread of its own and delivers its result as a message.
fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    to: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::perform(rx, move |r| match r {
        Ok(v) => to(v),
        Err(_) => Message::Nothing,
    })
}

/// Scrolls the form in front so far that the field with the keyboard is seen (iced does not).
fn show_focused() -> Task<Message> {
    let list = super::extra::FORM_LIST;
    iced::advanced::widget::operate(super::tagform::focused_in(list.into()))
        .then(move |y| operation::scroll_to(list, AbsoluteOffset { x: 0.0, y }))
}

/// The end of a hand's hold on the lyrics, `ms` from now: one timer, armed only while held.
fn hold_timer(ms: i64) -> Task<Message> {
    let ms = u64::try_from(ms).unwrap_or(0);
    blocking(
        move || std::thread::sleep(std::time::Duration::from_millis(ms)),
        |()| Message::LyricsHoldOver,
    )
}

/// The lyrics list put at offset `y`.
fn put_lyrics(y: f32) -> Task<Message> {
    operation::scroll_to(super::LYRICS_LIST, AbsoluteOffset { x: 0.0, y })
}

/// Turns of the wheel closer than this are one: a flick on a trackpad goes on by itself for a
/// while, with a turn for nearly every frame of the screen.
const WHEEL_PAUSE_MS: i64 = 300;

/// A number that changes from call to call, for picking where a shuffle starts.
fn random_below(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // splitmix64
    let mut z = t.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) % n as u64) as usize
}

impl App {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        // Steady reports may have moved only the seek line's picture (`patch`): the window
        // catches up with the player's newest position before and after it works.
        self.catch_up();
        let began = crate::frames::step();
        let name = began.map(|_| crate::frames::name(&message));
        let picked = self.list.sel.revision();
        let hidden = self.page_hidden();
        let asked = self.x.dialog.is_some();
        let task = self.update_inner(message);
        let task = match hidden && !self.page_hidden() {
            true => self.page_again().chain(task),
            false => task,
        };
        self.follow_held_line();
        // One list at a time is what the keys act on: rows picked on the page take over from the
        // queue's (`pick_queue_row` is the other way).
        if self.list.sel.revision() != picked && !self.list.sel.is_empty() {
            self.queue_sel = None;
        }
        self.held_backup();
        let held = self.held_import();
        let adding = self.held_file();
        // A dialog that opens takes the keyboard from the search field under it, before it gives
        // it to a field of its own.
        let task = match !asked && self.x.dialog.is_some() {
            true => super::focus::leave().chain(task),
            false => task,
        };
        // A change of the lists refused while a duplicate merge writes them is said, not dropped
        // without a word.
        let refused = if std::mem::take(&mut self.x.stores.refused) {
            self.show_snack(crate::strings::lists_busy().to_string())
        } else {
            Task::none()
        };
        let unread = match self.x.unread_notice.take() {
            Some(words) => self.tell(words),
            None => Task::none(),
        };
        self.sync_smart();
        // A cut-off restore the start could not finish, finished since by a write of the data
        // folder (`lj_backup::device::lock_data`, on whichever thread): said at the first message
        // after, with no watch of its own. A look in a short list when there is none.
        let left_restore = self.tell_left_restore();
        // The same for a cut-off "Clear history".
        let left_clearing = self.tell_left_clearing();
        // A heart given just now whose time could not be saved (the heart itself is kept).
        let heart_time = if std::mem::take(&mut self.hearts.untold) {
            self.tell(crate::strings::heart_time_failed().to_string())
        } else {
            Task::none()
        };
        // What the views show of a selection.
        self.selected_songs();
        let task = Task::batch([
            task,
            held,
            adding,
            refused,
            unread,
            left_restore,
            left_clearing,
            heart_time,
            self.follow_lyrics(),
            self.sync_foryou(),
            self.sync_map(),
            self.sync_search(),
        ]);
        crate::frames::step_done(began, || format!("update {}", name.unwrap_or_default()));
        self.catch_up();
        let (from, until) = self.quiet();
        self.patch.set_quiet(from, until);
        // A window on screen whose owner is in another program follows the position only now and
        // then (`gate`), unless something in it moves with the music.
        let calm = !self.focused && !self.big && self.panel != Some(Panel::Lyrics);
        self.gate
            .calm
            .store(calm, std::sync::atomic::Ordering::Relaxed);
        let watched = self.analysis_on_screen();
        if self
            .analysis_watched
            .swap(watched, std::sync::atomic::Ordering::Relaxed)
            != watched
        {
            // The card came or went: a status it waits for goes at once.
            self.analysis_wake.0.ring();
        }
        task
    }

    /// The player's newest position, when the seek line is a picture that steady reports move.
    fn catch_up(&mut self) {
        if let Some(ms) = self.patch.latest() {
            self.ps.position_ms = ms;
        }
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        crate::frames::message(&message);
        match message {
            Message::Focus(focused) => {
                self.focused = focused;
                // Let go in another window, it is not told of here.
                self.enter_held = false;
                if focused {
                    // The seek line and the clock catch up at once.
                    self.gate.reset();
                    let state = Task::done(Message::Player(Box::new(self.deps.player.state())));
                    // X11 keeps a request for attention until it is taken back (`raise_steps`).
                    let state = match self.window {
                        Some(id) if cfg!(target_os = "linux") => {
                            Task::batch([state, window::request_user_attention(id, None)])
                        }
                        _ => state,
                    };
                    let state = Task::batch([state, self.came_back()]);
                    // A list that could not be read is tried again as the listener comes back
                    // (perhaps from fixing it); a list known already costs nothing.
                    if self.x.stores.retry_unknown() {
                        self.rebuild();
                        return Task::batch([state, self.rebuild_library()]);
                    }
                    return state;
                }
                Task::none()
            }
            Message::Nothing => Task::none(),
            Message::Returned => self.came_back(),
            Message::Frame => {
                // Out of sight, a travel of the lyrics list is over at once.
                let y = if self
                    .x
                    .window_shown
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    self.lyrics_glide.frame(self.clock.steady_ms())
                } else {
                    self.lyrics_glide.finish()
                };
                y.map_or_else(Task::none, put_lyrics)
            }
            Message::Player(s) => {
                let old = self.ps.track.as_ref().map(|t| t.id.clone());
                let (queue, playing) = (self.ps.queue.clone(), self.ps.queue_index);
                let mut s = *s;
                let begins = s.playing && !self.ps.playing;
                self.queue_edits.lay_over(&mut s);
                self.ps = s;
                self.queue_changed(&queue, playing);
                let new = self.ps.track.as_ref().map(|t| t.id.clone());
                if self.ps.track.is_none() {
                    self.big = false;
                }
                self.on_player_change();
                let cleared = self.history_cleared();
                let error = self.tell_player_error();
                // A file that was away when its words were read may be back, now that it plays.
                if old != new || (begins && self.lyrics_unread) {
                    return Task::batch([cleared, error, self.load_lyrics()]);
                }
                Task::batch([cleared, error])
            }
            Message::ScanProgress(g, p) => {
                if g == self.scan_generation {
                    self.scanning = Some(p);
                }
                Task::none()
            }
            Message::ScanFinished(g, tracks, stats, reach) => {
                if g != self.scan_generation {
                    return Task::none();
                }
                let s = &stats;
                eprintln!(
                    "[library] scan done: {} files, {} from cache, {} tags read, {} failed; walk {} ms, scan {} ms",
                    s.files, s.from_cache, s.tags_read, s.failed, s.walk_ms, s.total_ms
                );
                for (folders, what) in [
                    (reach.away_folders(), "away"),
                    (
                        reach.emptied_folders(),
                        "read but showing none of their songs",
                    ),
                ] {
                    if !folders.is_empty() {
                        eprintln!(
                            "[library] {what} this scan, their songs and analysis kept: {}",
                            folders
                                .iter()
                                .map(|f| f.display().to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                    }
                }
                let old = std::mem::replace(&mut self.x.scanned, tracks);
                crate::app::release::later(old);
                self.x.scanned_by = g;
                self.x.scan_reach = reach;
                self.send(Command::Rescanned {
                    found: self.x.scanned.clone(),
                    reach: self.x.scan_reach.clone(),
                });
                self.x.scanned_once = true;
                self.rebuild_library()
            }
            Message::LibraryReady(g, lib) => {
                if lib.build < self.lib.build {
                    // Begun before the one shown, and ready after it.
                    crate::app::release::later(lib);
                    return Task::none();
                }
                if g == self.scan_generation {
                    self.scanning = None;
                }
                // The scanned files less the hidden ones (`rebuild_library`).
                self.send(Command::SetLibrary(lib.core.clone()));
                // An open menu names its songs by their places in the library that goes now.
                self.menu = None;
                let picked = self.picked_names();
                let lifted = self.x.pl_drag.and_then(|n| self.row_name(n));
                let old = std::mem::replace(&mut self.lib, lib);
                let tree = self.x.folder_tree.take();
                let folder = self.x.folder.take();
                let folders = std::mem::take(&mut self.list.folders);
                self.covers.look_again();
                self.accent_for = None;
                self.on_player_change();
                let left = self.keep_pages(&old);
                // The playing song's words may be others: a `.lrc` was put beside it or edited, which
                // nothing in the library tells, or its file was. The words shown stay until these
                // are read. A library from before the scan under way gives way to that scan's.
                let lyrics = if g == self.scan_generation || self.playing_file_changed(&old) {
                    self.load_lyrics()
                } else {
                    Task::none()
                };
                // The last generation's files go on another thread, and with them the memory
                // they held goes back to the system (`release`).
                crate::app::release::later((old, tree, folder, folders));
                if self.page == Page::Search {
                    self.map_results();
                }
                self.lay_out();
                self.keep_drag(lifted);
                let left = match left {
                    Some(scroll) => {
                        self.list.sel.clear();
                        self.scroll_page(scroll)
                    }
                    None => {
                        self.pick_names(picked);
                        Task::none()
                    }
                };
                // Statistics count the library's songs and name them.
                let stats = match self.page {
                    Page::Statistics => self.load_history(),
                    _ => Task::none(),
                };
                Task::batch([
                    left,
                    stats,
                    lyrics,
                    self.duplicates_after_library(),
                    self.listens_after_library(),
                    self.backup_after_library(),
                    self.m3u_after_library(),
                ])
            }
            Message::AddFolder => super::chooser::ask(
                lj_platform::pick_folder(crate::strings::add_folder()),
                Message::FolderPicked,
            ),
            Message::FolderPicked(None) => Task::none(),
            Message::NoFileChooser => self.no_file_chooser(),
            Message::FolderPicked(Some(folder)) => match self.library.add_folder(folder) {
                Ok(true) => self.start_scan(),
                // Picked again: there is music in it now.
                Ok(false) => self.update(Message::Refresh),
                Err(e) => {
                    eprintln!("[ui] cannot save the folder list: {e}");
                    self.tell(crate::strings::manage_failed().to_string())
                }
            },
            Message::Refresh => {
                if self.library.folders().is_empty() || self.scanning.is_some() {
                    Task::none()
                } else {
                    self.start_scan()
                }
            }
            Message::Go(page) => self.go(page),
            Message::GoAlbumAt(n) => match self.lib.album_key(n) {
                Some(key) => self.go(Page::Album(key)),
                None => Task::none(),
            },
            Message::Back => self.go_back(),
            Message::Scrolled(v) => {
                self.list.scroll = v.absolute_offset().y;
                self.list.height = v.bounds().height;
                Task::none()
            }
            Message::QueueScrolled(v) => {
                self.queue_scroll = v.absolute_offset().y;
                self.queue_height = v.bounds().height;
                Task::none()
            }
            Message::Row(e) => self.row_event(e),
            Message::Queue(e) => self.queue_event(e),
            Message::Jump(item) => {
                let y = self.list_top() + self.item_offsets().start(item);
                operation::scroll_to(
                    MAIN_LIST,
                    AbsoluteOffset {
                        x: None,
                        y: Some(y),
                    },
                )
            }
            Message::ToggleSortDir => {
                if self.x_toggle_dir() {
                    return Task::none();
                }
                match self.page {
                    Page::Artist(_) => {
                        let (by, dir) = self.artist_album_sort();
                        self.set_artist_album_sort((by, dir.toggled()));
                    }
                    Page::Artists | Page::Genres => {
                        let st = &mut self.settings;
                        st.group_orders_chosen = true;
                        let desc = if self.page == Page::Artists {
                            &mut st.artists_desc
                        } else {
                            &mut st.genres_desc
                        };
                        *desc = !*desc;
                    }
                    Page::Albums => {
                        self.album_sort.1 = self.album_sort.1.toggled();
                        self.settings.album_desc =
                            self.album_sort.1 == SongSortDirection::Descending;
                    }
                    _ => {
                        self.track_sort.1 = self.track_sort.1.toggled();
                        self.settings.track_desc =
                            self.track_sort.1 == SongSortDirection::Descending;
                    }
                }
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                self.scroll_top()
            }
            Message::ShuffleAll => {
                let songs = self.page_songs();
                self.shuffle(songs);
                Task::none()
            }
            Message::ClearSelection => {
                self.list.sel.clear();
                Task::none()
            }
            Message::Menu(kind, anchor) => {
                self.open_anchored(kind, anchor);
                Task::none()
            }
            Message::CloseMenu => {
                self.menu = None;
                Task::none()
            }
            Message::Submenu(i) => self.open_submenu(i),
            Message::MenuScrolled(y) => {
                if let Some(menu) = &mut self.menu {
                    menu.scroll = y;
                    // It hung at an entry that has moved.
                    menu.sub = None;
                }
                Task::none()
            }
            Message::Act(a) => {
                self.menu = None;
                self.act(a)
            }
            Message::Toggle => {
                self.toggle();
                Task::none()
            }
            Message::Next => {
                self.send(Command::Next);
                Task::none()
            }
            Message::Previous => {
                self.send(Command::Previous);
                Task::none()
            }
            Message::CycleRepeat => {
                self.send(Command::CycleRepeat);
                Task::none()
            }
            Message::CycleMode => {
                self.send(Command::ToggleShuffle);
                Task::none()
            }
            Message::SeekPreview(ms) => {
                let (play, line) = (self.play_shown(), self.seek_line());
                let held = self
                    .held_line
                    .get_or_insert_with(|| keys::HeldLine::new(play.clone(), line));
                if held.seeks(&play) {
                    self.seeking = Some(ms);
                }
                Task::none()
            }
            Message::SeekCommit => {
                self.held_line = None;
                if let Some(ms) = self.seeking.take() {
                    self.send(Command::SeekTo(ms as i64));
                    // Shown at once; the player's own word follows.
                    self.ps.position_ms = ms as i64;
                    self.patch.note_position(ms as i64);
                }
                Task::none()
            }
            Message::SeekWheel(dy) => {
                if self.ps.track.is_some() && dy != 0.0 {
                    let now = self.clock.steady_ms();
                    let last = self.wheel_at.replace(now);
                    let again = last.is_some_and(|at| now - at < WHEEL_PAUSE_MS);
                    let forward = dy > 0.0;
                    if self.seek_wheel.moves(self.play_shown(), forward, again)
                        && self.seek_by(if forward { 5 } else { -5 })
                    {
                        self.seek_wheel.spend();
                    }
                }
                Task::none()
            }
            Message::ToggleTime => {
                self.settings.time_remaining = !self.settings.time_remaining;
                self.settings.save(&self.deps.dirs.data);
                Task::none()
            }
            Message::Volume(v) => {
                self.change_volume(v);
                Task::none()
            }
            Message::Mute => {
                self.mute();
                Task::none()
            }
            Message::TogglePanel(p) => {
                if self.big && self.frame().mode == crate::ui::layout::Mode::Narrow {
                    // No room beside the big player here: the panel opens in the window under
                    // it, whatever was open there.
                    self.big = false;
                    self.menu = None;
                    self.panel = None;
                }
                self.panel = if self.panel == Some(p) { None } else { Some(p) };
                if self.big {
                    // In the big player, Lyrics swaps the right card; the queue is always there.
                    if p == Panel::Queue {
                        self.panel = None;
                    }
                }
                self.lyrics_follow.again();
                self.lyrics_glide.stop();
                if self.panel == Some(Panel::Lyrics) && self.lyrics.is_none() {
                    return self.load_lyrics();
                }
                // The big player's queue comes back in the place of the words.
                let beside = self.big && self.panel != Some(Panel::Lyrics);
                if self.panel == Some(Panel::Queue) || beside {
                    return self.reveal_playing_in_queue();
                }
                Task::none()
            }
            Message::ClosePanel => {
                self.panel = None;
                Task::none()
            }
            Message::OpenSource => self.open_source(),
            Message::BigPlayer(open) => {
                self.big = open && self.ps.track.is_some();
                // The lyrics are another list there.
                self.lyrics_follow.again();
                self.lyrics_glide.stop();
                self.menu = None;
                if self.big && self.panel == Some(Panel::Queue) {
                    self.panel = None;
                }
                if self.big && self.panel != Some(Panel::Lyrics) {
                    return self.reveal_playing_in_queue();
                }
                Task::none()
            }
            Message::Covers(batch) => {
                let playing = self.playing_key();
                let mut touched = false;
                for d in batch {
                    match d {
                        Done::Image { thumb, rgba } => {
                            let rgba = Arc::try_unwrap(rgba).unwrap_or_else(|a| (*a).clone());
                            self.note_backdrop(thumb, &rgba);
                            self.memory.insert(thumb, rgba);
                        }
                        Done::None { key } => {
                            touched |= Some(key) == playing;
                            self.no_picture.insert(key);
                        }
                        Done::Accent { key, seed } => {
                            touched |= Some(key) == playing;
                            self.seeds.insert(key, seed);
                        }
                        Done::Changed { keys } => {
                            let keys = keys.into_iter().collect();
                            self.memory.forget(&keys);
                            self.forget_backdrop(&keys);
                            self.no_picture.retain(|k| !keys.contains(k));
                            self.seeds.retain(|k, _| !keys.contains(k));
                            touched |= playing.is_some_and(|k| keys.contains(&k));
                        }
                    }
                }
                if touched {
                    self.accent_for = None;
                    self.on_player_change();
                }
                Task::none()
            }
            Message::Lyrics(id, l) => {
                if self.ps.track.as_ref().map(|t| &t.id.0) == Some(&id) {
                    // Words read again after an edit: the list stays where it is.
                    let again =
                        l.is_some() && matches!(&self.lyrics, Some((of, Some(_))) if *of == id);
                    self.lyrics = Some((id, l));
                    if !again {
                        self.lyrics_follow.reset();
                        self.lyrics_glide.stop();
                    }
                }
                Task::none()
            }
            Message::LyricsUnread(id) => {
                if self.ps.track.as_ref().map(|t| &t.id.0) == Some(&id) {
                    self.lyrics_unread = true;
                    // The words shown stay.
                    if self.lyrics.is_none() {
                        self.lyrics = Some((id, None));
                    }
                }
                Task::none()
            }
            Message::LyricsHand(on) => {
                // The hand has the list from this moment: no frame moves it under it.
                self.lyrics_glide.stop();
                match self.lyrics_follow.hand(on, self.clock.steady_ms()) {
                    Some(ms) => hold_timer(ms),
                    None => Task::none(),
                }
            }
            Message::LyricsAimed(a) => {
                let now = self.clock.steady_ms();
                // Measured before a hand came, or for a panel since closed: nothing to do.
                if self.panel != Some(Panel::Lyrics) || self.lyrics_follow.held(now) {
                    return Task::none();
                }
                let jump = self.lyrics_glide.go(a, now);
                if !self
                    .x
                    .window_shown
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    return self
                        .lyrics_glide
                        .finish()
                        .map_or_else(Task::none, put_lyrics);
                }
                jump.map_or_else(Task::none, put_lyrics)
            }
            Message::LyricsHoldOver => match self.lyrics_follow.hold_over(self.clock.steady_ms()) {
                super::lyrics::HoldOver::Again(ms) => hold_timer(ms),
                // `follow_lyrics`, after every message, aims at the line being sung.
                super::lyrics::HoldOver::Follow | super::lyrics::HoldOver::Nothing => Task::none(),
            },
            Message::LyricsSeek(ms) => {
                if self.ps.track.is_some() {
                    let to = ms.max(0);
                    self.send(Command::SeekTo(to));
                    self.ps.position_ms = to;
                    self.patch.note_position(to);
                }
                Task::none()
            }
            // A minimised window (Windows): it comes back as it was.
            Message::Resized(s) if !crate::place::is_size(s.width, s.height) => Task::none(),
            Message::Moved(p) if !crate::place::is_position(p.x, p.y) => Task::none(),
            Message::Resized(s) => {
                let narrow = |app: &App| app.frame().mode == crate::ui::layout::Mode::Narrow;
                let was = narrow(self);
                self.size = s;
                self.lyrics_follow.again();
                // Aimed again from where the list now is, in its new size.
                self.lyrics_glide.stop();
                // The queue has another place in a narrow window, and none beside the big player
                // there: where it comes to is a new widget, at its start.
                let queue = match was != narrow(self) {
                    true if self.big && was && self.panel != Some(Panel::Lyrics) => {
                        self.reveal_playing_in_queue()
                    }
                    true if !self.big && self.panel == Some(Panel::Queue) => {
                        let y = self.queue_scroll;
                        operation::scroll_to(QUEUE_LIST, AbsoluteOffset { x: 0.0, y })
                    }
                    _ => Task::none(),
                };
                Task::batch([queue, self.place_later()])
            }
            Message::FieldEscape => match self.menu {
                None => self.dialog_escape().unwrap_or_else(Task::none),
                Some(_) => Task::none(),
            },
            Message::Moved(p) => {
                self.at = Some(p);
                self.place_later()
            }
            Message::SavePlace(g) => {
                match self.window {
                    // Asked once more, now that it is at rest: some Linux desktops resize a
                    // window first and call it maximised after.
                    Some(id) if g == self.place_gen => {
                        crate::place::ask(id).map(move |now| Message::WindowNow(Some(g), now))
                    }
                    _ => Task::none(),
                }
            }
            Message::WindowNow(at_rest, now) => {
                use crate::place::{self, Now};
                if at_rest.is_some_and(|g| g != self.place_gen) {
                    // It moved again: a later request writes the place.
                    return Task::none();
                }
                let data = &self.deps.dirs.data;
                match now {
                    Now::Own(own) => place::note(data, own.unwrap_or_else(|| self.place())),
                    // What was noted on the way there was not its own.
                    Now::Maximised if at_rest.is_some() => place::forget(data),
                    Now::Maximised | Now::Away => {}
                }
                if at_rest.is_some() {
                    place::save_noted(data);
                    return Task::none();
                }
                if self.place_asked.take() == Some(self.place_gen) {
                    return Task::none();
                }
                self.ask_place()
            }
            Message::Screen(screen) => {
                let Some(id) = self.window else {
                    return Task::none();
                };
                let now = self.place();
                match screen {
                    Some(s) => {
                        let fit = now.fit((s.width, s.height));
                        let mut tasks = Vec::new();
                        if (fit.width, fit.height) != (now.width, now.height) {
                            tasks.push(window::resize(id, Size::new(fit.width, fit.height)));
                        }
                        Task::batch(tasks)
                    }
                    // On no screen at all (a monitor that is gone): back to the main one. Windows
                    // never says so; there it is seen to before the window is made (`place`).
                    None => window::move_to(id, Point::new(40.0, 40.0)),
                }
            }
            Message::Scale(s) => {
                self.scale = s;
                crate::ui::icons::set_scale(s);
                Task::none()
            }
            // The window leaves the screen and stays alive with all it shows; the player goes on,
            // and quitting (⌘Q) is what ends the program and saves.
            Message::CloseRequested => {
                #[cfg(target_os = "macos")]
                if let Some(id) = self.window {
                    return window::raw_id::<Message>(id).then(|raw| {
                        lj_platform::hide_window(raw);
                        Task::none()
                    });
                }
                Task::none()
            }
            Message::Window(id) => {
                self.window = Some(id);
                Task::batch([
                    window::scale_factor(id).map(Message::Scale),
                    window::size(id).map(Message::Resized),
                    window::position(id).map(|p| match p {
                        Some(p) => Message::Moved(p),
                        None => Message::Nothing,
                    }),
                    window::monitor_size(id).map(Message::Screen),
                ])
            }
            Message::SystemTheme(mode) => {
                self.system_dark = match mode {
                    iced::theme::Mode::Dark => Some(true),
                    iced::theme::Mode::Light => Some(false),
                    iced::theme::Mode::None => None,
                };
                self.apply_look();
                Task::none()
            }
            Message::DesktopTheme(dark) => {
                if self.system_dark.is_none() && dark.is_some() {
                    self.system_dark = dark;
                    self.apply_look();
                }
                Task::none()
            }
            Message::SetTheme(t) => {
                self.settings.theme = t;
                self.settings.save(&self.deps.dirs.data);
                self.apply_look();
                Task::none()
            }
            Message::SetShape(s) => {
                self.settings.shape = s.name().to_string();
                self.settings.save(&self.deps.dirs.data);
                self.apply_look();
                Task::none()
            }
            Message::SetLanguage(l) => {
                self.settings.language = l.map_or("system", |l| l.code()).to_string();
                self.settings.save(&self.deps.dirs.data);
                crate::i18n::set(crate::i18n::choose(
                    &self.settings.language,
                    &self.system_languages,
                ));
                if !cfg!(test) {
                    crate::fonts::install(crate::i18n::lang(), &self.system_languages);
                }
                // The next view is built in it; the menu bar and the For You page (its mixes'
                // titles are made with the page) follow.
                #[cfg(target_os = "macos")]
                self.relabel_menu();
                self.sync_foryou()
            }
            Message::ToggleRemaining => self.update(Message::ToggleTime),
            Message::Look(lk) => self.update_look(lk),
            Message::Pages(po) => self.update_pages(po),
            Message::SearchInput(q) => {
                if q != self.search || self.page != Page::Search {
                    // Rows chosen on another page or for other words are not a choice among what
                    // is found now: Enter would play one of them.
                    self.list.sel.clear();
                }
                self.enter_held = false;
                self.search = q;
                if self.page != Page::Search {
                    self.back.push((self.page.clone(), self.list.scroll));
                    self.page = Page::Search;
                }
                // "Playing from" asks for a search from the big player too, and beside the panel.
                self.uncover();
                self.rebuild();
                self.scroll_top()
            }
            Message::Search(sx) => self.update_search(sx),
            Message::HistoryChanged => {
                // Out of sight it waits for the return (`came_back`).
                let seen = self
                    .x
                    .window_shown
                    .load(std::sync::atomic::Ordering::Relaxed);
                let page = if seen {
                    self.load_history()
                } else {
                    Task::none()
                };
                Task::batch([self.search_history_changed(), page])
            }
            Message::ForYou(m) => self.update_foryou(m),
            Message::Map(m) => self.update_map(m),
            Message::X(x) => self.update_x(x),
            Message::M3u(m) => self.update_m3u(m),
            Message::Output(o) => self.update_output(o),
            Message::Backup(b) => self.update_backup(b),
            Message::Listens(l) => self.update_listens(l),
            Message::Duplicates(d) => self.update_duplicates(d),
            Message::Interrupted(i) => self.update_interrupted(i),
            Message::Outside(o) => self.on_outside(o),
            Message::EnterReleased => {
                self.enter_held = false;
                Task::none()
            }
            Message::SearchSubmit => {
                // One press does one thing, however long the key is held.
                if std::mem::replace(&mut self.enter_held, true) {
                    return Task::none();
                }
                if self.settings.remember_searches && !self.search.trim().is_empty() {
                    let q = self.search.trim().to_string();
                    self.x.stores.record_search(&q);
                }
                if self.page != Page::Search || self.list.sections.count() == 0 {
                    return Task::none();
                }
                if self.list.sel.is_empty() {
                    self.list.sel.move_to(0, false);
                    return Task::none();
                }
                // A result is chosen (↓, a click, Enter before): it plays, as from the list.
                self.routed(Some(Action::Enter))
            }
            Message::MenuAction(a) => {
                // The menu bar is there with the window closed or in the Dock: what is done in
                // the window brings it back first.
                let away = !self
                    .x
                    .window_shown
                    .load(std::sync::atomic::Ordering::Relaxed);
                // The player's reports do not reach a window nobody sees: what plays now is asked.
                let now = if away {
                    self.update(Message::Player(Box::new(self.deps.player.state())))
                } else {
                    Task::none()
                };
                if away && a == Action::Favorite {
                    // What a page out of sight has selected is not what the listener means.
                    let song = self.playing_standing().into_iter().collect();
                    return now.chain(self.update(Message::X(super::extra::X::Favorite(song))));
                }
                let shown = if away && a.wants_window() {
                    self.on_outside(crate::Outside::Raise)
                } else {
                    Task::none()
                };
                now.chain(shown).chain(self.routed(Some(a)))
            }
            Message::Key(key, mods) => self.pressed(&key, mods, false),
            Message::KeyHeld(key, mods) => self.pressed(&key, mods, true),
        }
    }

    /// A key no text field took. `again`: it is held, and the system repeats it.
    fn pressed(
        &mut self,
        key: &iced::keyboard::Key,
        mods: iced::keyboard::Modifiers,
        again: bool,
    ) -> Task<Message> {
        if let Some(k) = self.map_key_for(key, mods) {
            if again && k == super::map::Key::Enter {
                return Task::none();
            }
            return self.update_map(super::map::Mp::Key(k));
        }
        if let Some(forward) = self.foryou_key_for(key, mods) {
            return self.foryou_across(forward);
        }
        if let Some(n) = self.album_key_for(key, mods) {
            self.list.sel.move_to(n, false);
            return self.reveal(n);
        }
        let action = keys::action(key, mods, cfg!(target_os = "macos"));
        match action {
            Some(a) if again && !a.repeats() => return Task::none(),
            Some(Action::Seek(secs)) => {
                if !self.seek_key.moves(self.play_shown(), secs > 0, again) {
                    return Task::none();
                }
            }
            // Shift alone is no action: pressed on the way, it only changes the step.
            Some(_) if !again => self.seek_key.end(),
            _ => {}
        }
        self.routed(action)
    }

    /// Playlist files that waited for a dialog: offered now that none is open.
    fn held_import(&mut self) -> Task<Message> {
        if self.x.dialog.is_some() {
            return Task::none();
        }
        let Some(offer) = self.x.m3u_held.take() else {
            return Task::none();
        };
        self.update_m3u(super::m3u::M3::Read(offer))
    }

    /// What a key or a menu bar command asks for, sent where it belongs.
    fn routed(&mut self, action: Option<Action>) -> Task<Message> {
        match action {
            // A dialog takes only its own keys; the page under it waits.
            Some(a) if self.x.dialog.is_some() => match a {
                Action::Escape if self.menu.is_none() => {
                    self.dialog_escape().unwrap_or_else(Task::none)
                }
                Action::Escape => {
                    self.menu = None;
                    Task::none()
                }
                Action::Focus(back) => super::focus::step(back).chain(show_focused()),
                _ => Task::none(),
            },
            Some(a) => self.key(a),
            None => Task::none(),
        }
    }

    pub(super) fn apply_look(&mut self) {
        let shape = Shape::from_name(&self.settings.shape).unwrap_or_default();
        let p = self.palette();
        let look = Look { p, shape };
        if look == self.look {
            return;
        }
        let theme_changed = look.p.dark != self.look.p.dark;
        let floor_changed = look.p != self.look.p;
        self.look = look;
        if floor_changed {
            // The blurred cover's dim is worked out for the floor it lies on.
            self.make_backdrop();
        }
        if theme_changed {
            // Nothing to fade from: the old colour belongs to the other theme.
            let seed = self.seed_for_playing().flatten();
            self.fade.snap(Accent::target(seed, &p));
        }
    }

    /// Reads the playing song's lyrics. The words of the same song stay until the new are read;
    /// another song's go at once.
    pub(super) fn load_lyrics(&mut self) -> Task<Message> {
        use std::sync::atomic::Ordering::SeqCst;
        let number = self.lyrics_asked.fetch_add(1, SeqCst) + 1;
        self.lyrics_unread = false;
        let playing = self.ps.track.as_ref().map(|t| &t.id.0);
        if self.lyrics.as_ref().map(|(id, _)| id) != playing {
            self.lyrics = None;
        }
        let Some(t) = &self.ps.track else {
            return Task::none();
        };
        let id = t.id.0.clone();
        let Some(path) = t.file() else {
            return Task::none();
        };
        let asked = Arc::clone(&self.lyrics_asked);
        blocking(
            move || (id, super::lyrics::read_for_panel(&path)),
            move |(id, l)| match l {
                // Asked for again meanwhile: these may be the words from before an edit.
                _ if asked.load(SeqCst) != number => Message::Nothing,
                Ok(l) => Message::Lyrics(id, l),
                Err(()) => Message::LyricsUnread(id),
            },
        )
    }

    /// Whether the playing song's file is another one than in the library `old`, by its time or
    /// size.
    fn playing_file_changed(&self, old: &Lib) -> bool {
        let Some(t) = &self.ps.track else {
            return false;
        };
        let file = |lib: &Lib| {
            let &i = lib.by_id.get(&t.id.0)?;
            lib.core.get(i).map(|t| (t.mtime_ms, t.file_size))
        };
        matches!((file(old), file(&self.lib)), (Some(a), Some(b)) if a != b)
    }

    /// Keeps the line being sung in view (`lyrics::Follow`): only when it changes, the lyrics
    /// or their list are new, or the window changes size; never while a hand holds the list.
    fn follow_lyrics(&mut self) -> Task<Message> {
        if self.panel != Some(Panel::Lyrics) {
            self.lyrics_follow.again();
            self.lyrics_glide.stop();
            return Task::none();
        }
        let Some((_, Some(l))) = &self.lyrics else {
            return Task::none();
        };
        let line = super::lyrics::followed(l, self.ps.position_ms);
        match self.lyrics_follow.aim(line, self.clock.steady_ms()) {
            super::lyrics::Aim::Stay => Task::none(),
            // New words from their top: nothing on screen to travel from.
            super::lyrics::Aim::Top => {
                self.lyrics_glide.stop();
                put_lyrics(0.0)
            }
            super::lyrics::Aim::Line => {
                iced::advanced::widget::operate(super::lyrics::follow_line(
                    super::LYRICS_LIST.into(),
                    super::lyrics::LYRICS_NOW.into(),
                    super::lyrics::ACTIVE_LINE_FRACTION,
                ))
                .map(Message::LyricsAimed)
            }
        }
    }

    // ----- pages and lists -----

    /// Closes what has the page's place: the big player, and in a narrow window the panel.
    fn uncover(&mut self) {
        self.big = false;
        if self.frame().mode == crate::ui::layout::Mode::Narrow {
            self.panel = None;
        }
    }

    pub(super) fn go(&mut self, page: Page) -> Task<Message> {
        self.menu = None;
        self.uncover();
        // Asked for from what was drawn before the library changed: its list, if it is gone.
        let page = (self.still_there(&page))
            .or_else(|| page.section())
            .unwrap_or(page);
        if page == self.page {
            return self.scroll_top();
        }
        if page != Page::Search {
            self.search.clear();
        }
        // Sidebar pages start a new trail; pages inside a section add to it.
        if Page::SIDEBAR.contains(&page) || page == Page::Settings {
            self.back.clear();
        } else {
            self.back.push((self.page.clone(), self.list.scroll));
        }
        crate::ui::widgets::row::opened_a_page();
        self.page = page;
        self.list.sel.clear();
        self.rebuild();
        let load = self.load_page();
        Task::batch([load, self.scroll_top()])
    }

    /// Reads what the page just opened shows.
    fn load_page(&mut self) -> Task<Message> {
        let sound = match self.page {
            // The section open last time shows again.
            Page::Settings => self.update_output(super::outputs::Out::Shown),
            _ => Task::none(),
        };
        Task::batch([sound, self.load_history()])
    }

    /// Reads what the page open shows of the listening history: when it opens, and when the
    /// history changes under it. The page stays as it is until that is read.
    pub(super) fn load_history(&mut self) -> Task<Message> {
        let load = match self.page {
            Page::Statistics => self.load_stats(),
            // Settings: Privacy counts the listens.
            Page::Playlists | Page::Playlist(_) | Page::Settings => self.load_plays(),
            _ => return Task::none(),
        };
        self.x.history_read = Some(self.visit_in(self.clock.zone()));
        load
    }

    /// The listener is back at the window (it has the keyboard again, or is on screen again):
    /// the page left open is brought up to the history, the day and the zone of now. A few
    /// comparisons when none of them changed.
    fn came_back(&mut self) -> Task<Message> {
        self.fy.came_back();
        let shows_history = matches!(
            self.page,
            Page::Statistics | Page::Playlists | Page::Playlist(_) | Page::Settings
        );
        if shows_history && self.x.history_read != Some(self.visit_in(self.clock.zone())) {
            return self.load_history();
        }
        Task::none()
    }

    fn go_back(&mut self) -> Task<Message> {
        self.menu = None;
        let Some((page, scroll)) = self.back.pop() else {
            return Task::none();
        };
        if self.page == Page::Search {
            self.search.clear();
        }
        self.page = page;
        self.list.sel.clear();
        self.rebuild();
        let load = self.load_page();
        Task::batch([load, self.scroll_page(scroll)])
    }

    fn scroll_top(&mut self) -> Task<Message> {
        self.scroll_page(0.0)
    }

    /// The page is seen again after the big player, or a panel in its place: its lists are new
    /// widgets, at their start, and go back to where they were.
    fn page_again(&mut self) -> Task<Message> {
        let mut tasks = vec![self.scroll_page(self.list.scroll)];
        if self.page == Page::ForYou {
            tasks.extend(self.fy.row_x.iter().map(|(&row, &x)| {
                let to = AbsoluteOffset {
                    x: Some(x),
                    y: None,
                };
                operation::scroll_to(super::foryou::row_id(row), to)
            }));
        }
        Task::batch(tasks)
    }

    fn scroll_page(&mut self, to: f32) -> Task<Message> {
        self.list.scroll = to;
        operation::scroll_to(
            MAIN_LIST,
            AbsoluteOffset {
                x: None,
                y: Some(to),
            },
        )
    }

    /// `page` as the library and the lists have it now: an artist or a genre spelled as there;
    /// `None` when what it shows is gone.
    fn still_there(&self, page: &Page) -> Option<Page> {
        let lib = &self.lib;
        match page {
            Page::Album(key) => (lib.album_index.contains_key(key)).then(|| page.clone()),
            Page::Artist(tag) => {
                let i = lib.artist_at(tag.as_deref())?;
                Some(Page::Artist(lib.artist_tag(i)))
            }
            Page::Genre(tag) => {
                let i = lib.genre_at(tag.as_deref())?;
                Some(Page::Genre(lib.genre_tag(i)))
            }
            Page::Folder(key) => lib.tree.node(key).map(|_| page.clone()),
            // Playlists that could not be read are not gone.
            Page::Playlist(super::extra::PlRef::User(id)) => {
                let stores = &self.x.stores;
                (!stores.playlists_known || stores.playlist(id).is_some()).then(|| page.clone())
            }
            other => Some(other.clone()),
        }
    }

    /// The pages open and on the way back, as the library has them now (`old`: the one before).
    /// An album renamed is followed by its songs, the first of them still there. A page whose
    /// album, artist, genre, folder or playlist is gone gives way to their list: the answer is
    /// where that was scrolled to.
    fn keep_pages(&mut self, old: &Lib) -> Option<f32> {
        let renamed = |app: &App, page: &Page| {
            let Page::Album(key) = page else {
                return None;
            };
            let album = &old.catalog.albums[*old.album_index.get(key)?];
            let song = lj_library::catalog::in_album_order(&album.tracks)
                .iter()
                .find_map(|t| app.lib.index_of(t))?;
            app.lib.album_key(song).map(Page::Album)
        };
        let now = |app: &App, page: &Page| app.still_there(page).or_else(|| renamed(app, page));
        let mut back = std::mem::take(&mut self.back);
        back.retain_mut(|(page, _)| match now(self, page) {
            Some(p) => {
                *page = p;
                true
            }
            None => false,
        });
        self.back = back;
        if let Some(page) = now(self, &self.page) {
            self.page = page;
            return None;
        }
        self.page = self.page.section().unwrap_or(Page::Tracks);
        match self.back.last() {
            Some((page, scroll)) if *page == self.page => {
                let scroll = *scroll;
                self.back.pop();
                Some(scroll)
            }
            _ => Some(0.0),
        }
    }

    /// The lifted row of a playlist after the page was laid out again: it is found by its song,
    /// and let go when that is gone.
    fn keep_drag(&mut self, lifted: Option<String>) {
        if self.x.pl_drag.is_none() {
            return;
        }
        let rows = self.list.sections.count();
        self.x.pl_drag =
            lifted.and_then(|name| (0..rows).find(|&n| self.row_name(n).as_ref() == Some(&name)));
    }

    /// Lays out the page's list again (new page, new sort, new library).
    /// A request from outside the window: playlist files to import, Raise, Quit.
    pub(super) fn on_outside(&mut self, o: crate::Outside) -> Task<Message> {
        match o {
            // They are asked about in the window, which may be closed or in the Dock (macOS).
            crate::Outside::Open(paths) => {
                let shown = self.on_outside(crate::Outside::Raise);
                shown.chain(self.update_m3u(super::m3u::M3::Open(paths)))
            }
            crate::Outside::Raise => {
                let Some(id) = self.window else {
                    return Task::none();
                };
                #[cfg(target_os = "macos")]
                let shown = window::raw_id::<Message>(id).then(|raw| {
                    lj_platform::show_window(raw);
                    Task::none()
                });
                #[cfg(not(target_os = "macos"))]
                let shown = Task::none();
                let steps = raise_steps(cfg!(target_os = "linux"), self.focused);
                Task::batch(
                    std::iter::once(shown).chain(steps.iter().map(|step| match step {
                        RaiseStep::Restore => window::minimize(id, false),
                        RaiseStep::Focus => window::gain_focus(id),
                        RaiseStep::Attention => window::request_user_attention(
                            id,
                            Some(window::UserAttention::Informational),
                        ),
                    })),
                )
            }
            // As closing the window: the program saves the queue once the window's loop ends.
            crate::Outside::Quit => iced::exit(),
            crate::Outside::Volume(v) => {
                self.change_volume(v);
                Task::none()
            }
            crate::Outside::SmartStatus => self.update_smart(super::smart_page::Sp::Status),
        }
    }

    pub(super) fn rebuild(&mut self) {
        let picked = self.picked_names();
        let lifted = self.x.pl_drag.and_then(|n| self.row_name(n));
        self.lay_out();
        self.keep_drag(lifted);
        self.pick_names(picked);
    }

    /// [`App::rebuild`], for a test of another module.
    #[cfg(test)]
    pub(crate) fn rebuild_now(&mut self) {
        self.rebuild();
    }

    fn lay_out(&mut self) {
        let lib = self.lib.clone();
        let one = |songs: Vec<usize>| Sections::from_groups(vec![(String::new(), songs)]);
        if let Some(sections) = self.x_sections() {
            self.list.sections = sections;
            let count = self.list.sections.count();
            self.list.sel.clamp(count);
            if count == 0 {
                self.list.sel.clear();
            }
            return;
        }
        self.list.sections = match &self.page {
            Page::Tracks => library::track_sections(&lib, self.track_sort.0, self.track_sort.1),
            Page::Search => one(self.searching.songs.clone()),
            page @ (Page::Album(_) | Page::Artist(_) | Page::Genre(_)) => {
                self.group_sections(page).unwrap_or_default()
            }
            Page::Mix(key) => match &self.fy.mix {
                Some((k, _, ids)) if k == key => one(ids
                    .iter()
                    .filter_map(|id| lib.by_id.get(id).copied())
                    .collect()),
                _ => Sections::default(),
            },
            Page::Artists => {
                let names = lib.catalog.artists.iter().map(|a| a.name.as_deref());
                library::name_sections(names, self.settings.artists_desc)
            }
            Page::Genres => {
                let names = lib.catalog.genres.iter().map(|g| g.name.as_deref());
                library::name_sections(names, self.settings.genres_desc)
            }
            Page::Albums => {
                let groups = library::album_sections(&lib, self.album_sort.0, self.album_sort.1);
                Sections::from_groups(groups)
            }
            _ => Sections::default(),
        };
        let count = self.list.sections.count();
        self.list.sel.clamp(count);
        if count == 0 {
            self.list.sel.clear();
        }
    }

    /// The songs of the page, in its order.
    pub fn page_songs(&self) -> Arc<[usize]> {
        if !self.page.is_track_list() {
            if self.page == Page::Albums && !self.lib.catalog.albums.is_empty() {
                // Every album's tracks, album after album.
                return (self.list.sections.values())
                    .flat_map(|&a| self.lib.indices(&self.lib.catalog.albums[a].tracks))
                    .collect();
            }
            return self.lib.songs.iter().map(|s| s.core).collect();
        }
        self.list.sections.values().copied().collect()
    }

    /// The order of an artist page's albums: the phone's Year, newest first, until chosen.
    pub fn artist_album_sort(&self) -> (AlbumSort, SongSortDirection) {
        let c = lj_backup::settings::strict_artist_album_sort(&self.settings.artist_album_sort)
            .unwrap_or(lj_backup::settings::DEFAULT_ARTIST_ALBUM_SORT);
        (c.sort, c.direction)
    }

    fn set_artist_album_sort(&mut self, (by, dir): (AlbumSort, SongSortDirection)) {
        use lj_backup::settings::{encode_album_sort, SortChoice};
        self.settings.artist_album_sort = encode_album_sort(SortChoice::new(by, dir));
    }

    /// Heights of the page's list items.
    pub fn item_offsets(&self) -> Offsets {
        if self.page == Page::Albums {
            return crate::views::album_grid(self).offsets;
        }
        let row = match self.page {
            Page::Artists | Page::Genres => size::GROUP_ROW,
            _ => size::ROW,
        };
        // A search result found by its lyrics has their line under the artist.
        let lyrics = (self.page == Page::Search).then_some(&self.searching.snippets);
        Offsets::new(self.list.sections.items.iter().map(|it| match it {
            Item::Header(_) => size::LETTER,
            Item::Chapter(_) => size::CHAPTER,
            Item::Row(_, song) if lyrics.is_some_and(|l| l.contains_key(song)) => {
                super::search::row_height(true)
            }
            Item::Row(..) => row,
            Item::Folder(_) => size::GROUP_ROW,
        }))
    }

    pub(super) fn reveal(&mut self, n: usize) -> Task<Message> {
        let item = match self.page {
            Page::Albums => self.grid_item(n),
            _ => self.list.sections.rows.get(n).copied(),
        };
        let Some(item) = item else {
            return Task::none();
        };
        let offsets = self.item_offsets();
        let top = self.list_top();
        let shifted = offsets.reveal(item, self.list.scroll - top, self.list_height());
        match shifted {
            Some(y) => operation::scroll_to(
                MAIN_LIST,
                AbsoluteOffset {
                    x: None,
                    y: Some(y + top),
                },
            ),
            None => Task::none(),
        }
    }

    /// What scrolls above the page's rows: the pages of an album, an artist, a genre and a
    /// playlist have the hero there, a folder its actions.
    pub fn list_top(&self) -> f32 {
        match self.page {
            Page::Album(_) | Page::Artist(_) | Page::Genre(_) | Page::Playlist(_) => {
                self.hero_height()
            }
            Page::Folders | Page::Folder(_) => crate::views::folder_top(self),
            Page::Search => size::SEARCH_CAPTION,
            _ => 0.0,
        }
    }

    /// The height the page's list has on screen.
    pub fn list_height(&self) -> f32 {
        (self.frame().body_height() - size::HEADER).max(0.0)
    }

    pub fn hero_height(&self) -> f32 {
        let small = self.frame().hero_side() < super::HERO_COVER.0;
        // The line on files that are gone does not fit beside the small cover.
        let gone = !self.x.pl_gone.is_empty() && matches!(self.page, Page::Playlist(_));
        // It takes two lines there, and the button under it a third.
        let mut more = if small && gone { 62.0 } else { 0.0 };
        // Nor does the line that SMART keeps its songs together, above the buttons.
        let together = match &self.page {
            Page::Playlist(super::extra::PlRef::User(id)) => {
                (self.x.stores.playlist(id)).is_some_and(|p| p.include_in_smart)
            }
            _ => false,
        };
        if small && together {
            more += 24.0;
        }
        (if small { 132.0 } else { 200.0 }) + 24.0 + more
    }

    // ----- playing -----

    /// Plays `songs` of the page in front, or of what is selected there.
    pub(super) fn play(&mut self, songs: Arc<[usize]>, index: usize) {
        let source = self.source_of(&songs);
        self.play_from(source, songs, index);
    }

    pub(super) fn play_from(
        &mut self,
        source: Option<QueueSource>,
        songs: Arc<[usize]>,
        index: usize,
    ) {
        if songs.is_empty() {
            return;
        }
        if self.page == Page::Search && self.settings.remember_searches {
            let q = self.answered_search();
            if !q.is_empty() {
                self.x.stores.record_search(&q);
            }
        }
        self.start_from(source);
        let index = index.min(songs.len() - 1);
        self.send_songs(&songs, move |tracks| Command::PlayTracks { tracks, index });
    }

    fn shuffle(&mut self, songs: Arc<[usize]>) {
        let source = self.source_of(&songs);
        self.shuffle_from(source, songs);
    }

    pub(super) fn shuffle_from(&mut self, source: Option<QueueSource>, songs: Arc<[usize]>) {
        if songs.is_empty() {
            return;
        }
        self.send(Command::SetShuffle(true));
        let start = random_below(songs.len());
        self.play_from(source, songs, start);
    }

    /// "SMART from here", as the phone's Collection and Folders do it: the mode first, then the
    /// list.
    pub(super) fn smart_from(
        &mut self,
        source: Option<QueueSource>,
        songs: Arc<[usize]>,
        index: usize,
    ) {
        self.send(Command::SetShuffleMode(lj_player::ShuffleMode::Smart));
        self.play_from(source, songs, index);
    }

    /// Names where the start sent next comes from: for "Playing from", and for the history.
    pub(super) fn start_from(&mut self, source: Option<QueueSource>) {
        self.ps.source = source.clone().map(Arc::new);
        // The page the listener picked it on (`PersonalSignals.pick`'s callers).
        let surface = match source.as_ref().map(|s| s.kind) {
            Some(QueueSourceKind::Search) => PickSurface::Search,
            Some(QueueSourceKind::ForYou) => PickSurface::ForYou,
            _ => PickSurface::Collection,
        };
        self.send(Command::NextStartFrom {
            source,
            surface: Some(surface),
        });
    }

    fn toggle(&mut self) {
        if self.ps.track.is_none() && self.ps.queue.is_empty() {
            // What a page out of sight has selected is not what the listener asks for.
            let seen = !self.page_hidden();
            if seen && self.picking() {
                let songs = self.selected_songs();
                return self.play(songs, 0);
            }
            let cursor = self.list.sel.only().filter(|_| seen);
            let at = cursor.and_then(|n| self.song_place(n));
            let songs = self.page_songs();
            // No list of their own songs is on these: all songs play, and are named so.
            let no_albums = self.page == Page::Albums && self.lib.catalog.albums.is_empty();
            if no_albums || matches!(self.page, Page::ForYou | Page::Map) {
                let source = QueueSource::of(QueueSourceKind::Tracks);
                return self.play_from(Some(source), songs, 0);
            }
            self.play(songs, at.unwrap_or(0));
        } else {
            self.send(Command::Toggle);
        }
    }

    /// The play the seek line shows.
    fn play_shown(&self) -> keys::Play {
        (
            self.ps.track.as_ref().map(|t| t.id.0.clone()),
            self.ps.play_number,
        )
    }

    /// Lets the seek line go when another play is shown than the one it was taken hold of in,
    /// and forgets the drag when its line went (the big player opened or closed): no release
    /// comes from it then, and the clock would stand still.
    fn follow_held_line(&mut self) {
        if self.held_line.is_none() {
            return;
        }
        let (play, line) = (self.play_shown(), self.seek_line());
        self.held_line.take_if(|held| !held.is_on(line));
        if !self.held_line.as_mut().is_some_and(|h| h.seeks(&play)) {
            self.seeking = None;
        }
    }

    /// Seeks from where the song is; true when that is the end it went towards.
    fn seek_by(&mut self, secs: i64) -> bool {
        let Some(t) = &self.ps.track else {
            return false;
        };
        let end = self.ps.duration_ms.max(t.duration_ms.unwrap_or(0)).max(0);
        let to = (self.ps.position_ms + secs * 1000).clamp(0, end);
        self.send(Command::SeekTo(to));
        self.ps.position_ms = to;
        self.patch.note_position(to);
        to == if secs > 0 { end } else { 0 }
    }

    fn set_volume(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.ps.volume = v;
        self.send(Command::SetVolume(v));
    }

    /// The volume moved by its line, the wheel, a key or the system's panel. Changes that follow
    /// each other closely are one move, which began where the volume rested before it.
    fn change_volume(&mut self, v: f32) {
        let now = self.clock.now_ms();
        let from = match self.volume_move {
            Some((from, last)) if (0..VOLUME_REST_MS).contains(&(now - last)) => from,
            _ => self.ps.volume,
        };
        self.volume_move = Some((from, now));
        self.set_volume(v);
        self.volume_ran_down(from);
    }

    /// The volume was brought to nothing by itself, not by Mute, from `from`: Unmute goes back
    /// there, and Volume Up begins at nothing.
    fn volume_ran_down(&mut self, from: f32) {
        if self.ps.volume > 0.0 {
            return;
        }
        let old = (self.settings.muted, self.settings.unmuted_volume);
        self.settings.muted = false;
        if from > 0.0 {
            self.settings.unmuted_volume = from;
        }
        if old != (self.settings.muted, self.settings.unmuted_volume) {
            self.settings.save(&self.deps.dirs.data);
        }
    }

    fn mute(&mut self) {
        self.volume_move = None;
        if self.ps.volume > 0.0 {
            self.settings.unmuted_volume = self.ps.volume;
            self.settings.muted = true;
            self.settings.save(&self.deps.dirs.data);
            self.set_volume(0.0);
        } else {
            self.set_volume(unmuted_level(self.settings.unmuted_volume));
        }
    }

    // ----- rows -----

    fn row_event(&mut self, e: RowEvent) -> Task<Message> {
        self.menu = None;
        match e {
            RowEvent::Press(n, mods) => {
                self.list.sel.click(n, mods);
                Task::none()
            }
            RowEvent::Open(n, mods) if mods != selection::Mods::default() => {
                self.list.sel.click(n, mods);
                Task::none()
            }
            RowEvent::Open(n, _) => match self.group_at(n) {
                Some(page) => self.go(page),
                None => Task::none(),
            },
            RowEvent::Double(n) | RowEvent::Play(n) => {
                if let Some(at) = self.song_place(n) {
                    let songs = self.page_songs();
                    self.play(songs, at);
                }
                Task::none()
            }
            RowEvent::Context(n, at) => {
                self.list.sel.context(n);
                let entries = self.row_menu(n);
                self.open_at(entries, 260.0, at);
                Task::none()
            }
            RowEvent::More(n, anchor) => {
                self.list.sel.context(n);
                let entries = self.row_menu(n);
                self.open_under(entries, 260.0, anchor, true);
                Task::none()
            }
        }
    }

    fn queue_event(&mut self, e: QueueEvent) -> Task<Message> {
        match e {
            QueueEvent::Press(i) => {
                self.menu = None;
                self.pick_queue_row(i);
                Task::none()
            }
            QueueEvent::Double(i) => {
                self.pick_queue_row(i);
                self.send(Command::PlayAt(self.ps.queue_row(i)));
                Task::none()
            }
            QueueEvent::Context(i, at) => {
                self.pick_queue_row(i);
                let entries = self.queue_menu(i);
                self.open_at(entries, 240.0, at);
                self.menu_of_queue_row(i);
                Task::none()
            }
            QueueEvent::More(i, anchor) => {
                self.pick_queue_row(i);
                let entries = self.queue_menu(i);
                self.open_under(entries, 240.0, anchor, true);
                self.menu_of_queue_row(i);
                Task::none()
            }
            QueueEvent::DragStart(i) => {
                self.menu = None;
                self.drag = Some(i);
                self.pick_queue_row(i);
                Task::none()
            }
            QueueEvent::Drop(from, to) => {
                // Let go of already when the queue changed under it (`queue_changed`).
                if self.drag.take().is_some() {
                    self.move_queue_row(from, to);
                }
                Task::none()
            }
            QueueEvent::DragCancel => {
                self.drag = None;
                Task::none()
            }
            QueueEvent::AutoScroll(dy) => {
                operation::scroll_by(QUEUE_LIST, AbsoluteOffset { x: 0.0, y: dy })
            }
        }
    }

    /// Row `i` of the queue is what the keys act on now, not the page's rows or cards.
    fn pick_queue_row(&mut self, i: usize) {
        self.queue_sel = Some(i);
        self.queue_sel_id = self.ps.queue.get(i).map(|t| t.id.clone());
        self.list.sel.clear();
        self.fy.cursor = None;
    }

    /// The queue's row the keys act on: picked last, and its list on screen.
    pub(super) fn queue_in_hand(&self) -> Option<usize> {
        let shown = if self.big {
            self.panel != Some(Panel::Lyrics)
                && self.frame().mode != crate::ui::layout::Mode::Narrow
        } else {
            self.panel == Some(Panel::Queue)
        };
        self.queue_sel.filter(|_| shown)
    }

    /// The library's song at row `i` of the queue.
    pub(super) fn queue_song(&self, i: usize) -> Option<usize> {
        let id = &self.ps.queue.get(i)?.id.0;
        self.lib.by_id.get(id).copied()
    }

    /// The song that stands for row `i` of the queue ([`App::standing_song`]).
    pub(super) fn queue_standing(&self, i: usize) -> Option<usize> {
        self.standing_song(&self.ps.queue.get(i)?.id.0)
    }

    /// Row `from` put at `to`; it stays in hand there, so the keys pressed again move it on.
    fn move_queue_row(&mut self, from: usize, to: usize) {
        if from.max(to) >= self.ps.queue.len() {
            return;
        }
        self.pick_queue_row(from);
        if from != to {
            let row = self.ps.queue_row(from);
            self.edit_queue(
                Command::MoveQueueItem { from: row, to },
                QueueEdit::Move { from, to },
            );
            self.queue_sel = Some(to);
        }
    }

    /// Removes row `i`; the one after it is in hand then, and shown so: the keys pressed again
    /// remove that one.
    fn remove_queue_row(&mut self, i: usize) {
        if i >= self.ps.queue.len() {
            return;
        }
        let row = self.ps.queue_row(i);
        self.edit_queue(Command::RemoveQueueItem(row), QueueEdit::Remove(i));
        match self.ps.queue.len().checked_sub(1) {
            Some(last) => self.pick_queue_row(i.min(last)),
            None => self.queue_sel = None,
        }
    }

    /// Sends the listener's edit of the queue to the player and shows it at once.
    fn edit_queue(&mut self, command: Command, edit: QueueEdit) {
        self.send(command);
        let (old, playing) = (self.ps.queue.clone(), self.ps.queue_index);
        self.queue_edits.make(edit, &mut self.ps);
        self.queue_changed(&old, playing);
    }

    /// The open menu is of the queue's row `i`.
    fn menu_of_queue_row(&mut self, i: usize) {
        let id = self.ps.queue.get(i).map(|t| t.id.clone());
        if let (Some(menu), Some(id)) = (&mut self.menu, id) {
            menu.queue_row = Some((i, id));
        }
    }

    /// The player's queue is another one than `old`, or another row of it plays than `playing`:
    /// the row selected, lifted, or under an open menu stays the same song, or is let go.
    fn queue_changed(&mut self, old: &Arc<[TrackDescriptor]>, playing: i32) {
        let new = self.ps.queue.clone();
        // SMART adds to the end all the time: every row keeps its place.
        let moved = !Arc::ptr_eq(old, &new)
            && (new.len() < old.len() || old.iter().zip(new.iter()).any(|(a, b)| a.id != b.id));
        // The song may be in the queue twice: the nearest one.
        let find = |i: usize, id: &TrackId| {
            (0..new.len())
                .filter(|&n| new[n].id == *id)
                .min_by_key(|n| n.abs_diff(i))
        };
        if moved {
            self.drag = None;
            self.queue_sel = match (self.queue_sel, &self.queue_sel_id) {
                (Some(i), Some(id)) => find(i, id),
                _ => None,
            };
        }
        if !moved && self.ps.queue_index == playing {
            return;
        }
        // Its entries hold the row, and where "Play next" is.
        let Some((i, id)) = self.menu.as_ref().and_then(|m| m.queue_row.clone()) else {
            return;
        };
        let row = if moved { find(i, &id) } else { Some(i) };
        let entries = row.map(|i| self.queue_menu(i));
        match (&mut self.menu, row, entries) {
            (Some(menu), Some(i), Some(entries)) => {
                menu.sub = menu.sub.filter(|_| menu.entries.len() == entries.len());
                menu.entries = entries;
                menu.queue_row = Some((i, id));
            }
            _ => self.menu = None,
        }
    }

    // ----- menus -----

    /// Scrolls the queue (panel or the big player's card) so the playing row is the second in
    /// view, with the one before it above.
    pub(super) fn reveal_playing_in_queue(&mut self) -> Task<Message> {
        let y = queue_reveal_offset(self.ps.queue_index, self.ps.queue.len());
        self.queue_scroll = y;
        operation::scroll_to(QUEUE_LIST, AbsoluteOffset { x: 0.0, y })
    }

    /// The window's place now.
    fn place(&self) -> crate::place::Place {
        crate::place::Place {
            width: self.size.width,
            height: self.size.height,
            at: self.at.map(|p| (p.x, p.y)),
            dpi: None,
        }
    }

    /// Asks the window what it is, for its place to be noted while it is an ordinary one: one
    /// question at a time, however fast the window moves (`Message::WindowNow` asks again when it
    /// moved since).
    fn ask_place(&mut self) -> Task<Message> {
        match self.window {
            Some(id) if self.place_asked.is_none() => {
                self.place_asked = Some(self.place_gen);
                crate::place::ask(id).map(|now| Message::WindowNow(None, now))
            }
            _ => Task::none(),
        }
    }

    /// Saves the window's place half a second after it stops changing, or at the end of the
    /// program (`finish_writing`). In full screen or maximised the place from before it stays.
    fn place_later(&mut self) -> Task<Message> {
        if self.window.is_none() {
            return Task::none();
        }
        self.place_gen += 1;
        let g = self.place_gen;
        let ask = self.ask_place();
        let save = Task::perform(
            async move {
                let (tx, rx) = oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    let _ = tx.send(());
                });
                let _ = rx.await;
            },
            move |_| Message::SavePlace(g),
        );
        Task::batch([ask, save])
    }

    fn window_size(&self) -> Size {
        self.size
    }

    /// `b`, a box as the pointer meets it, where the window lays things out before it mirrors
    /// them: menus are placed there and turned with everything else.
    fn before_mirror(&self, b: Rectangle) -> Rectangle {
        if !crate::i18n::rtl() {
            return b;
        }
        Rectangle {
            x: self.window_size().width - b.x - b.width,
            ..b
        }
    }

    pub(super) fn open_at(&mut self, entries: Vec<Entry<Act>>, width: f32, at: Point) {
        if entries.is_empty() {
            return;
        }
        let width = menu::width(&entries, width, self.window_size().width);
        let size = menu::size_in(&entries, width, self.window_size());
        let at = self
            .before_mirror(Rectangle::new(at, Size::ZERO))
            .position();
        let at = menu::place_at(at, size, self.window_size());
        self.menu = Some(OpenMenu {
            entries,
            at,
            width,
            scroll: 0.0,
            sub: None,
            queue_row: None,
        });
    }

    pub(super) fn open_under(
        &mut self,
        entries: Vec<Entry<Act>>,
        width: f32,
        anchor: Rectangle,
        end: bool,
    ) {
        if entries.is_empty() {
            return;
        }
        let width = menu::width(&entries, width, self.window_size().width);
        let size = menu::size_in(&entries, width, self.window_size());
        let anchor = self.before_mirror(anchor);
        let at = menu::place_under(anchor, size, self.window_size(), end);
        self.menu = Some(OpenMenu {
            entries,
            at,
            width,
            scroll: 0.0,
            sub: None,
            queue_row: None,
        });
    }

    fn open_anchored(&mut self, kind: MenuKind, anchor: Rectangle) {
        match kind {
            MenuKind::Sort => {
                if let Some(entries) = self.x_sort_menu() {
                    self.open_under(entries, 200.0, anchor, false);
                    return;
                }
                let entries = match self.page {
                    Page::Albums => self.album_sort_menu(),
                    Page::Artist(_) => self.artist_album_sort_menu(),
                    _ => self.track_sort_menu(),
                };
                self.open_under(entries, 190.0, anchor, false);
            }
            MenuKind::Player => {
                let entries = self.player_menu();
                self.open_under(entries, 260.0, anchor, true);
            }
            MenuKind::Mode => {
                let entries = self.mode_entries();
                self.open_under(entries, 220.0, anchor, true);
            }
            MenuKind::SaveQueue => {
                let entries = self.save_queue_menu();
                self.open_under(entries, 220.0, anchor, true);
            }
            MenuKind::Artists(song) => {
                let entries = self.artists_menu(song);
                self.open_under(entries, 200.0, anchor, false);
            }
            MenuKind::Album => {
                let songs = self.page_songs();
                let entries = self.album_menu(songs);
                self.open_under(entries, 220.0, anchor, true);
            }
            MenuKind::Page => {
                let entries = self.page_menu();
                self.open_under(entries, 260.0, anchor, true);
            }
            MenuKind::Selection => {
                let first = self.list.sel.rows().next().unwrap_or(0);
                let entries = self.row_menu(first);
                self.open_under(entries, 260.0, anchor, true);
            }
        }
    }

    fn open_submenu(&mut self, i: usize) -> Task<Message> {
        let window = self.window_size();
        let Some(m) = self.menu.as_mut() else {
            return Task::none();
        };
        if m.sub.map(|s| s.0) == Some(i) {
            m.sub = None;
            return Task::none();
        }
        let Some(Entry::Item(item)) = m.entries.get(i) else {
            return Task::none();
        };
        let Some(sub) = &item.submenu else {
            return Task::none();
        };
        let y = m.at.y
            + 1.0
            + size::MENU_PAD
            + m.entries[..i]
                .iter()
                .map(|e| match e {
                    Entry::Item(_) => size::MENU_ITEM,
                    Entry::Divider => size::MENU_DIVIDER,
                })
                .sum::<f32>()
            - m.scroll;
        let parent = Rectangle::new(m.at, menu::size_in(&m.entries, m.width, window));
        let width = menu::width(sub, SUBMENU_MIN, window.width);
        let sub_size = menu::size_in(sub, width, window);
        m.sub = Some((i, menu::place_submenu(parent, y, sub_size, window), width));
        // From its first entry, wherever the one open before it was scrolled to.
        operation::scroll_to(
            super::SUBMENU_LIST,
            AbsoluteOffset {
                x: None,
                y: Some(0.0),
            },
        )
    }

    fn act(&mut self, a: Act) -> Task<Message> {
        match a {
            Act::Play(songs, i) => self.play(songs, i),
            Act::Shuffle(songs) => self.shuffle(songs),
            Act::PlayNext(songs) => self.send_songs(&songs, Command::PlayNext),
            Act::AddToQueue(songs) => self.send_songs(&songs, Command::AddToQueue),
            Act::Album(key) => return self.go(Page::Album(key)),
            Act::Artist(i) => return self.go(Page::Artist(self.lib.artist_tag(i))),
            Act::QueuePlay(i) => self.send(Command::PlayAt(self.ps.queue_row(i))),
            Act::QueueRemove(i) => self.remove_queue_row(i),
            Act::QueueMove(from, to) => self.move_queue_row(from, to),
            Act::Sleep(r) => self.send(Command::SleepTimer(r)),
            Act::Mode(mode) => self.send(Command::SetShuffleMode(mode)),
            Act::SmartQueueLength(n) => {
                self.settings.smart_queue_length = n;
                self.settings.save(&self.deps.dirs.data);
                // `sync_smart` passes it on.
            }
            Act::SmartFrom(songs, i) => {
                let source = self.source_of(&songs);
                self.smart_from(source, songs, i);
            }
            Act::SortTracks(by) => {
                self.track_sort = if self.track_sort.0 == by {
                    (by, self.track_sort.1.toggled())
                } else {
                    (by, by.default_direction())
                };
                self.settings.track_sort = match by {
                    lj_library::SongSort::Title => "title",
                    lj_library::SongSort::Artist => "artist",
                    lj_library::SongSort::Recent => "recent",
                    lj_library::SongSort::Modified => "modified",
                }
                .to_string();
                self.settings.track_desc = self.track_sort.1 == SongSortDirection::Descending;
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                return self.scroll_top();
            }
            Act::SortAlbums(by) => {
                self.album_sort = if self.album_sort.0 == by {
                    (by, self.album_sort.1.toggled())
                } else {
                    (by, by.default_direction())
                };
                self.settings.album_sort = match by {
                    lj_library::AlbumSort::Title => "title",
                    lj_library::AlbumSort::Artist => "artist",
                    lj_library::AlbumSort::Year => "year",
                    lj_library::AlbumSort::Recent => "recent",
                }
                .to_string();
                self.settings.album_desc = self.album_sort.1 == SongSortDirection::Descending;
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                return self.scroll_top();
            }
            Act::SortArtistAlbums(by) => {
                let (cur, dir) = self.artist_album_sort();
                self.set_artist_album_sort(if cur == by {
                    (by, dir.toggled())
                } else {
                    (by, by.default_direction())
                });
                self.settings.save(&self.deps.dirs.data);
                self.rebuild();
                return self.scroll_top();
            }
            Act::SelectAll => {
                let n = self.list.sections.count();
                self.list.sel.select_all(n);
            }
            Act::X(x) => return self.update_x(x),
            Act::ForYou(m) => return self.update_foryou(m),
            Act::Map(m) => return self.update_map(m),
            Act::M3u(m) => return self.update_m3u(m),
        }
        Task::none()
    }

    // ----- keys -----

    fn key(&mut self, a: Action) -> Task<Message> {
        match a {
            Action::Toggle => self.toggle(),
            Action::Next => self.send(Command::Next),
            Action::Previous => self.send(Command::Previous),
            Action::Seek(s) => {
                if self.seek_by(s) {
                    self.seek_key.spend();
                }
            }
            Action::Volume(d) => {
                let muted = self.settings.muted.then_some(self.settings.unmuted_volume);
                self.change_volume(stepped_volume(self.ps.volume, muted, d));
            }
            Action::Mute => self.mute(),
            Action::Mode => self.send(Command::ToggleShuffle),
            Action::Repeat => self.send(Command::CycleRepeat),
            Action::Queue => return self.update(Message::TogglePanel(Panel::Queue)),
            Action::Lyrics => return self.update(Message::TogglePanel(Panel::Lyrics)),
            Action::BigPlayer => return self.update(Message::BigPlayer(!self.big)),
            Action::Search => {
                if self.frame().mode == crate::ui::layout::Mode::Narrow && self.page != Page::Search
                {
                    let go = self.go(Page::Search);
                    return Task::batch([go, operation::focus(SEARCH_FIELD)]);
                }
                // The field is on the page in a narrow window: it is typed into where it is seen.
                self.uncover();
                return operation::focus(SEARCH_FIELD);
            }
            Action::Tab(i) => {
                if let Some(page) = self.sidebar_pages().get(i).cloned() {
                    // The search field gives the keyboard up: Space plays and pauses there.
                    return super::focus::leave().chain(self.go(page));
                }
            }
            Action::Settings => return super::focus::leave().chain(self.go(Page::Settings)),
            Action::AddFolder => return self.update(Message::AddFolder),
            // On For You: the page built again (the phone's pull to refresh).
            Action::Refresh if self.page == Page::ForYou && !self.page_hidden() => {
                return self.update(Message::ForYou(super::foryou::Fy::Refresh))
            }
            Action::Refresh => return self.update(Message::Refresh),
            Action::Move(step, _) if self.page == Page::ForYou && !self.page_hidden() => {
                return self.foryou_move(step);
            }
            Action::Move(step, extend) => {
                if self.page_hidden() {
                    return Task::none();
                }
                let (cursor, height) = (self.list.sel.cursor(), self.list_height());
                let to = if self.page == Page::Albums {
                    self.grid_step(cursor, step, height)
                } else {
                    let count = self.list.sections.count();
                    let page = ((height / size::ROW) as usize).saturating_sub(1).max(1);
                    selection::step(cursor, step, count, page)
                };
                if let Some(n) = to {
                    self.list.sel.move_to(n, extend);
                    return self.reveal(n);
                }
            }
            Action::Enter => {
                if let Some(i) = self.queue_in_hand() {
                    self.send(Command::PlayAt(self.ps.queue_row(i)));
                } else if self.page_hidden() {
                    // Nothing of it is played.
                } else if self.page == Page::ForYou {
                    return self.foryou_enter();
                } else if self.list.sel.len() > 1 {
                    let songs = self.selected_songs();
                    self.play(songs, 0);
                } else if let Some(n) = self.list.sel.only() {
                    if let Some(page) = self.group_at(n) {
                        return super::focus::leave().chain(self.go(page));
                    }
                    if let Some(at) = self.song_place(n) {
                        let songs = self.page_songs();
                        self.play(songs, at);
                    }
                }
            }
            Action::SelectAll if self.page_hidden() => {}
            Action::SelectAll => {
                let n = self.list.sections.count();
                self.list.sel.select_all(n);
            }
            Action::Delete => {
                if let Some(i) = self.queue_in_hand() {
                    self.remove_queue_row(i);
                } else if !self.page_hidden() {
                    return self.key_delete();
                }
            }
            Action::DeleteFromDevice => {
                if !self.page_hidden() && lj_platform::trash::AVAILABLE {
                    return self.key_delete_from_device();
                }
            }
            Action::Favorite => return self.key_favorite(),
            Action::Info => return self.key_info(),
            Action::EditTags => return self.key_edit(),
            Action::Rename if self.page_hidden() => {}
            Action::Rename => return self.key_rename(),
            Action::Focus(_) => {}
            Action::MoveItem(d) if self.pages_open() && self.queue_in_hand().is_none() => {
                self.key_move_page(d)
            }
            Action::MoveItem(d) => {
                let in_playlist = matches!(self.page, Page::Playlist(super::extra::PlRef::User(_)))
                    && !self.x.pl_positions.is_empty()
                    && self.list.sel.len() == 1
                    && !self.page_hidden();
                if in_playlist {
                    if let Some(n) = self.list.sel.only() {
                        let to = n as i64 + d as i64;
                        if to >= 0 && (to as usize) < self.x.pl_positions.len() {
                            return self.move_playlist_row(n, to as usize);
                        }
                    }
                } else if let Some(i) = self.queue_in_hand() {
                    let to = i as i64 + d as i64;
                    if to >= 0 && (to as usize) < self.ps.queue.len() {
                        self.move_queue_row(i, to as usize);
                    }
                }
            }
            Action::Back => {
                if self.big {
                    self.big = false;
                } else if self.page_hidden() {
                    // What covers the page goes first, as with the big player and Esc: a page
                    // left unseen would be a step lost.
                    self.menu = None;
                    self.panel = None;
                } else {
                    return super::focus::leave().chain(self.go_back());
                }
            }
            Action::Escape => {
                // The memo's chain: menu, selection, search, big player, panel.
                if self.menu.is_some() {
                    self.menu = None;
                } else if let Some(t) = self.dialog_escape() {
                    return t;
                } else if !self.page_hidden() && !self.list.sel.is_empty() {
                    self.list.sel.clear();
                } else if !self.page_hidden()
                    && self.page == Page::Search
                    && !self.search.is_empty()
                {
                    self.search.clear();
                    return self.go_back();
                } else if self.big {
                    self.big = false;
                } else if self.panel.is_some() {
                    self.panel = None;
                }
            }
            Action::Fullscreen => {
                if let Some(id) = self.window {
                    // Asked, not remembered: the green button of macOS changes it too.
                    return window::mode(id).then(move |mode| {
                        window::set_mode(
                            id,
                            match mode {
                                window::Mode::Fullscreen => window::Mode::Windowed,
                                window::Mode::Windowed | window::Mode::Hidden => {
                                    window::Mode::Fullscreen
                                }
                            },
                        )
                    });
                }
            }
        }
        Task::none()
    }
}

/// One thing a request to show the window asks of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RaiseStep {
    Restore,
    Focus,
    Attention,
}

/// What a request to show the window does. On Wayland a program can neither restore nor focus its
/// own window: asking for attention is what the desktop shows there. A window in front already
/// needs none.
fn raise_steps(linux: bool, focused: bool) -> &'static [RaiseStep] {
    use RaiseStep::{Attention, Focus, Restore};
    if linux && !focused {
        &[Restore, Focus, Attention]
    } else {
        &[Restore, Focus]
    }
}

/// The volume rests at a level it keeps this long. A held key and a wheel come many times a
/// second, a drag with every movement of the pointer.
const VOLUME_REST_MS: i64 = 1_000;

/// The level Unmute goes back to: the one before Mute (full if none was kept).
fn unmuted_level(before_mute: f32) -> f32 {
    if before_mute > 0.0 {
        before_mute.min(1.0)
    } else {
        1.0
    }
}

/// Volume Up/Down by `step` from `volume`. While muted (`muted`: the level before Mute) it
/// unmutes to that level and steps from there (from 100 %, Up stays at 100 % rather than
/// restarting at 5 %).
fn stepped_volume(volume: f32, muted: Option<f32>, step: f32) -> f32 {
    let from = match muted {
        Some(before) if volume <= 0.0 => unmuted_level(before),
        _ => volume,
    };
    (from + step).clamp(0.0, 1.0)
}

/// Where the queue list starts so the playing row (`index`) shows with one row above it.
pub(super) fn queue_reveal_offset(index: i32, count: usize) -> f32 {
    if index <= 0 || count == 0 {
        return 0.0;
    }
    let i = (index as usize).min(count - 1);
    (i.saturating_sub(1)) as f32 * size::ROW
}

#[cfg(test)]
mod raise_tests {
    use super::{raise_steps, RaiseStep};

    #[test]
    fn on_linux_a_window_not_in_front_asks_for_attention() {
        let asks = |linux, focused| raise_steps(linux, focused).contains(&RaiseStep::Attention);
        assert!(asks(true, false));
        assert!(!asks(true, true));
        assert!(!asks(false, false));
        // X11, Windows and macOS do restore and focus the window.
        for steps in [raise_steps(true, false), raise_steps(false, true)] {
            assert_eq!(steps[..2], [RaiseStep::Restore, RaiseStep::Focus]);
        }
    }
}

#[cfg(test)]
mod volume_tests {
    use super::{stepped_volume, unmuted_level};

    #[test]
    fn unmute_restores_the_level_before_mute() {
        assert_eq!(unmuted_level(1.0), 1.0);
        assert_eq!(unmuted_level(0.35), 0.35);
        assert_eq!(unmuted_level(0.0), 1.0);
    }

    #[test]
    fn a_volume_step_while_muted_unmutes_to_the_old_level_first() {
        // Muted at 100 %: Up stays at 100 %, Down gives 95 %.
        assert_eq!(stepped_volume(0.0, Some(1.0), 0.05), 1.0);
        assert!((stepped_volume(0.0, Some(1.0), -0.05) - 0.95).abs() < 1e-6);
        // Muted at 40 %.
        assert!((stepped_volume(0.0, Some(0.4), 0.05) - 0.45).abs() < 1e-6);
        assert!((stepped_volume(0.0, Some(0.4), -0.05) - 0.35).abs() < 1e-6);
        // Not muted: a plain step.
        assert!((stepped_volume(0.5, Some(1.0), 0.05) - 0.55).abs() < 1e-6);
        assert_eq!(stepped_volume(0.02, Some(1.0), -0.05), 0.0);
        // At nothing without Mute: up from there.
        assert_eq!(stepped_volume(0.0, None, 0.05), 0.05);
        assert_eq!(stepped_volume(0.0, None, -0.05), 0.0);
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::queue_reveal_offset;
    use crate::theme::size;

    #[test]
    fn the_queue_opens_at_the_playing_row() {
        assert_eq!(queue_reveal_offset(-1, 10), 0.0);
        assert_eq!(queue_reveal_offset(0, 10), 0.0);
        assert_eq!(queue_reveal_offset(1, 10), 0.0);
        assert_eq!(queue_reveal_offset(5, 10), 4.0 * size::ROW);
        assert_eq!(queue_reveal_offset(50, 10), 8.0 * size::ROW);
    }
}
