// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window: a header with "Add folder", the track list, and the transport bar.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced::futures::channel::mpsc;
use iced::widget::{button, column, container, row, scrollable, space, text, Space};
use iced::{Alignment, Color, Element, Length, Size, Task, Theme};
use lj_core::library::{Library, ScanEvent, ScanProgress, ScanResult};
use lj_core::model::format_duration;
use lj_core::player::{Command, Player, PlayerState, Status};
use lj_core::{AppDirs, TagReader, Track};

/// Height of one list row. Fixed, so the list can draw only the rows on screen.
const ROW_H: f32 = 48.0;
/// Rows drawn above and below the visible ones, so fast scrolling does not show gaps.
const OVERSCAN: usize = 4;

/// What the window needs from the rest of the app.
#[derive(Clone)]
pub struct Deps {
    pub dirs: AppDirs,
    pub tag_reader: Arc<dyn TagReader>,
    pub player: Arc<Player>,
}

/// Opens the window and runs until it is closed.
pub fn run(deps: Deps) -> iced::Result {
    iced::application(move || App::boot(deps.clone()), App::update, App::view)
        .title("LatentJam")
        .window_size(Size::new(480.0, 900.0))
        .resizable(true)
        .theme(|_: &App| Theme::Dark)
        .run()
}

struct App {
    deps: Deps,
    library: Library,
    tracks: Arc<[Track]>,
    scanning: Option<ScanProgress>,
    scan_started: Option<Instant>,
    /// Bumped by every scan; results of an older scan (a folder added mid-scan) are dropped.
    scan_generation: u64,
    player: PlayerState,
    scroll_y: f32,
    viewport_h: f32,
    notice: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    AddFolder,
    FolderPicked(Option<PathBuf>),
    ScanProgress(u64, ScanProgress),
    ScanFinished(u64, Arc<ScanResult>),
    Player(Box<PlayerState>),
    Play(usize),
    Toggle,
    Next,
    Previous,
    Scrolled(scrollable::Viewport),
}

impl App {
    fn boot(deps: Deps) -> (App, Task<Message>) {
        let library = Library::open(&deps.dirs);
        let (tx, rx) = mpsc::unbounded();
        deps.player.subscribe(move |s| {
            let _ = tx.unbounded_send(s.clone());
        });
        let mut app = App {
            deps,
            library,
            tracks: Arc::from(Vec::new()),
            scanning: None,
            scan_started: None,
            scan_generation: 0,
            player: PlayerState::default(),
            scroll_y: 0.0,
            viewport_h: 900.0,
            notice: None,
        };
        let player_updates = Task::run(rx, |s| Message::Player(Box::new(s)));
        #[cfg(target_os = "macos")]
        let menu = {
            let (tx, rx) = mpsc::unbounded();
            lj_platform::install_app_menu(move |c| {
                let _ = tx.unbounded_send(match c {
                    lj_platform::MenuCommand::AddFolder => Message::AddFolder,
                    lj_platform::MenuCommand::TogglePlay => Message::Toggle,
                    lj_platform::MenuCommand::Next => Message::Next,
                    lj_platform::MenuCommand::Previous => Message::Previous,
                });
            });
            Task::run(rx, |m| m)
        };
        #[cfg(not(target_os = "macos"))]
        let menu = Task::none();
        let scan = if app.library.folders().is_empty() {
            Task::none()
        } else {
            app.start_scan()
        };
        (app, Task::batch([player_updates, scan, menu]))
    }

    fn start_scan(&mut self) -> Task<Message> {
        let (tx, rx) = mpsc::unbounded();
        self.scanning = Some(ScanProgress::default());
        self.scan_started = Some(Instant::now());
        self.scan_generation += 1;
        let generation = self.scan_generation;
        self.library
            .start_scan(self.deps.tag_reader.clone(), move |ev| {
                let msg = match ev {
                    ScanEvent::Progress(p) => Message::ScanProgress(generation, p),
                    ScanEvent::Finished(r) => Message::ScanFinished(generation, Arc::new(r)),
                };
                let _ = tx.unbounded_send(msg);
            });
        Task::run(rx, |m| m)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AddFolder => {
                return Task::perform(
                    lj_platform::pick_folder("Add music folder"),
                    Message::FolderPicked,
                )
            }
            Message::FolderPicked(None) => {}
            Message::FolderPicked(Some(folder)) => {
                eprintln!("[ui] folder picked: {}", folder.display());
                match self.library.add_folder(folder) {
                    Ok(true) => return self.start_scan(),
                    Ok(false) => self.notice = Some("That folder is already in the library".into()),
                    Err(e) => self.notice = Some(format!("Cannot save the folder list: {e}")),
                }
            }
            Message::ScanProgress(g, _) | Message::ScanFinished(g, _)
                if g != self.scan_generation => {}
            Message::ScanProgress(_, p) => self.scanning = Some(p),
            Message::ScanFinished(_, result) => {
                let result = Arc::try_unwrap(result).unwrap_or_else(|a| (*a).clone());
                let s = &result.stats;
                let ui_ms = self
                    .scan_started
                    .map(|t| t.elapsed().as_millis())
                    .unwrap_or(0);
                eprintln!(
                    "[library] scan done: {} files, {} from cache, {} tags read, {} failed; walk {} ms, scan {} ms, until list {} ms",
                    s.files, s.from_cache, s.tags_read, s.failed, s.walk_ms, s.total_ms, ui_ms
                );
                self.tracks = result.tracks.into();
                self.scanning = None;
            }
            Message::Player(s) => self.player = *s,
            Message::Play(i) => self
                .deps
                .player
                .send(Command::PlayQueue(self.tracks.clone(), i)),
            Message::Toggle => {
                if self.player.track.is_none() && !self.tracks.is_empty() {
                    self.deps
                        .player
                        .send(Command::PlayQueue(self.tracks.clone(), 0));
                } else {
                    self.deps.player.send(Command::Toggle);
                }
            }
            Message::Next => self.deps.player.send(Command::Next),
            Message::Previous => self.deps.player.send(Command::Previous),
            Message::Scrolled(v) => {
                self.scroll_y = v.absolute_offset().y;
                self.viewport_h = v.bounds().height;
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        column![self.header(), self.list(), self.transport()]
            .height(Length::Fill)
            .into()
    }

    fn header(&self) -> Element<'_, Message> {
        let status = match self.scanning {
            Some(p) if p.found > 0 => format!("Scanning… {} / {}", p.done, p.found),
            Some(_) => "Scanning…".to_string(),
            None if self.library.folders().is_empty() => "No music folder yet".to_string(),
            None => format!("{} tracks", self.tracks.len()),
        };
        let mut col = column![row![
            text(status).size(15),
            space::horizontal(),
            button(text("Add folder")).on_press(Message::AddFolder),
        ]
        .align_y(Alignment::Center)
        .spacing(8)];
        if let Some(n) = &self.notice {
            col = col.push(text(n.clone()).size(12));
        }
        container(col).padding(10).width(Length::Fill).into()
    }

    /// Only the rows on screen are built; empty space above and below keeps the scroll bar right.
    /// A plain column of 10,000 rows would lay out and shape every title on every frame.
    fn list(&self) -> Element<'_, Message> {
        let n = self.tracks.len();
        let first = ((self.scroll_y / ROW_H) as usize)
            .saturating_sub(OVERSCAN)
            .min(n);
        let visible = (self.viewport_h / ROW_H).ceil() as usize + 2 * OVERSCAN;
        let last = (first + visible).min(n);
        let current = self.player.track.as_ref().map(|t| &t.id);

        let mut col = column![Space::new().height(first as f32 * ROW_H)];
        for (i, t) in self.tracks[first..last].iter().enumerate() {
            col = col.push(track_row(first + i, t, current == Some(&t.id)));
        }
        col = col.push(Space::new().height((n - last) as f32 * ROW_H));

        scrollable(col.width(Length::Fill))
            .on_scroll(Message::Scrolled)
            // An embedded bar takes its own space instead of covering the durations.
            .spacing(2)
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
    }

    fn transport(&self) -> Element<'_, Message> {
        let s = &self.player;
        let (title, artist) = match &s.track {
            Some(t) => (t.title.clone(), t.artist_line()),
            None => ("Nothing playing".to_string(), String::new()),
        };
        let play_label = if s.status == Status::Playing {
            "Pause"
        } else {
            "Play"
        };
        let time = format!(
            "{} / {}",
            format_duration(s.position_ms),
            format_duration(s.duration_ms)
        );
        // The error line always takes its space, so the buttons never move under the pointer.
        let error = text(s.last_error.clone().unwrap_or_default())
            .size(12)
            .height(16)
            .wrapping(text::Wrapping::None)
            .color(Color::from_rgb(1.0, 0.45, 0.45));
        let col = column![
            text(title).size(16).wrapping(text::Wrapping::None),
            text(artist).size(13).wrapping(text::Wrapping::None),
            error,
            row![
                button(text("Prev")).on_press(Message::Previous),
                button(text(play_label).center())
                    .on_press(Message::Toggle)
                    .width(72),
                button(text("Next")).on_press(Message::Next),
                space::horizontal(),
                text(time).size(13),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(4);
        container(col).padding(10).width(Length::Fill).into()
    }
}

fn track_row(index: usize, t: &Track, is_current: bool) -> Element<'_, Message> {
    let wrap = text::Wrapping::None;
    let content = row![
        column![
            text(&t.title).size(15).wrapping(wrap),
            text(t.artist_line()).size(12).wrapping(wrap),
        ]
        .width(Length::Fill),
        text(format_duration(t.duration_ms)).size(13),
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    button(content)
        .on_press(Message::Play(index))
        .width(Length::Fill)
        .height(ROW_H)
        .padding([4, 10])
        .style(move |theme: &Theme, status| {
            if is_current {
                button::primary(theme, status)
            } else {
                button::text(theme, status)
            }
        })
        .into()
}
