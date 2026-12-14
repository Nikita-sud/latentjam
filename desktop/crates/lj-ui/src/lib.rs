// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window: a header with "Add folder", the track list, the queue, and the transport bar.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced::futures::channel::mpsc;
use iced::keyboard;
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, slider, space, text, Space,
};
use iced::{Alignment, Background, Color, Element, Length, Size, Subscription, Task, Theme};
use lj_core::library::{Library, ScanEvent, ScanProgress, ScanResult};
use lj_core::model::format_duration;
use lj_core::{AppDirs, TagReader, Track};
use lj_player::{Command, Player, PlayerState, RepeatMode, TrackDescriptor};

/// Height of one list row. Fixed, so the list can draw only the rows on screen.
const ROW_H: f32 = 48.0;
/// Rows drawn above and below the visible ones, so fast scrolling does not show gaps.
const OVERSCAN: usize = 4;
/// Height of one queue row.
const QUEUE_ROW_H: f32 = 28.0;
/// Queue rows shown: a few before the current one, the rest after it.
const QUEUE_BEFORE: usize = 3;
const QUEUE_ROWS: usize = 40;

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
        .subscription(App::subscription)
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
    /// The row picked with one click (Enter plays it).
    selected: Option<usize>,
    /// Where the seek bar is held while it is dragged (ms); the position shown follows it.
    seeking: Option<f32>,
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
    Select(usize),
    /// Plays the list from this row.
    PlayRow(usize),
    PlaySelected,
    Toggle,
    Next,
    Previous,
    Stop,
    Seeking(f32),
    SeekReleased,
    Volume(f32),
    CycleRepeat,
    ToggleShuffle,
    QueueJump(usize),
    QueueRemove(usize),
    Scrolled(scrollable::Viewport),
}

/// Space plays and pauses, Enter plays the picked row. Only keys no widget took (no text field
/// has the focus) arrive here.
fn key_message(event: keyboard::Event) -> Option<Message> {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
        return None;
    };
    if modifiers.command() || modifiers.alt() || modifiers.control() {
        return None;
    }
    match key {
        keyboard::Key::Named(keyboard::key::Named::Space) => Some(Message::Toggle),
        keyboard::Key::Named(keyboard::key::Named::Enter) => Some(Message::PlaySelected),
        _ => None,
    }
}

impl App {
    fn boot(deps: Deps) -> (App, Task<Message>) {
        let library = Library::open(&deps.dirs);
        let (tx, rx) = mpsc::unbounded();
        deps.player.subscribe(Box::new(move |s: &PlayerState| {
            let _ = tx.unbounded_send(s.clone());
        }));
        let mut app = App {
            player: deps.player.state(),
            deps,
            library,
            tracks: Arc::from(Vec::new()),
            scanning: None,
            scan_started: None,
            scan_generation: 0,
            selected: None,
            seeking: None,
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

    fn subscription(&self) -> Subscription<Message> {
        keyboard::listen().filter_map(key_message)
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

    fn send(&self, command: Command) {
        self.deps.player.send(command);
    }

    /// The list as shown, from row `index`.
    fn play_list_from(&self, index: usize) {
        if index >= self.tracks.len() {
            return;
        }
        let tracks: Vec<TrackDescriptor> = self.tracks.iter().map(TrackDescriptor::from).collect();
        self.send(Command::PlayTracks { tracks, index });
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
                self.selected = None;
                self.scanning = None;
                self.send(Command::SetLibrary(self.tracks.clone()));
            }
            Message::Player(s) => self.player = *s,
            Message::Select(i) => self.selected = Some(i),
            Message::PlayRow(i) => {
                self.selected = Some(i);
                self.play_list_from(i);
            }
            Message::PlaySelected => {
                if let Some(i) = self.selected {
                    self.play_list_from(i);
                }
            }
            Message::Toggle => {
                if self.player.track.is_none() && self.player.queue.is_empty() {
                    self.play_list_from(self.selected.unwrap_or(0));
                } else {
                    self.send(Command::Toggle);
                }
            }
            Message::Next => self.send(Command::Next),
            Message::Previous => self.send(Command::Previous),
            Message::Stop => self.send(Command::Stop),
            Message::Seeking(ms) => self.seeking = Some(ms),
            Message::SeekReleased => {
                if let Some(ms) = self.seeking.take() {
                    self.send(Command::SeekTo(ms as i64));
                    // Shown at once; the player's own word follows.
                    self.player.position_ms = ms as i64;
                }
            }
            Message::Volume(v) => {
                self.player.volume = v;
                self.send(Command::SetVolume(v));
            }
            Message::CycleRepeat => self.send(Command::CycleRepeat),
            Message::ToggleShuffle => self.send(Command::ToggleShuffle),
            Message::QueueJump(i) => self.send(Command::PlayAt(i)),
            Message::QueueRemove(i) => self.send(Command::RemoveQueueItem(i)),
            Message::Scrolled(v) => {
                self.scroll_y = v.absolute_offset().y;
                self.viewport_h = v.bounds().height;
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        column![self.header(), self.list(), self.queue(), self.transport()]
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
            let index = first + i;
            col = col.push(track_row(
                index,
                t,
                current == Some(&t.id),
                self.selected == Some(index),
            ));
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

    /// The queue around the playing row: click a row to play it, × takes it out.
    fn queue(&self) -> Element<'_, Message> {
        let queue = &self.player.queue;
        let current = self.player.queue_index;
        let first = (current.max(0) as usize).saturating_sub(QUEUE_BEFORE);
        let last = (first + QUEUE_ROWS).min(queue.len());
        let mut col = column![text(format!("Queue ({})", queue.len())).size(13)].spacing(0);
        for (i, t) in queue[first.min(last)..last].iter().enumerate() {
            let index = first + i;
            let is_current = index as i32 == current;
            let title = t.title.clone().unwrap_or_else(|| t.id.0.clone());
            let label = match &t.artist {
                Some(a) if !a.is_empty() => format!("{title} · {a}"),
                _ => title,
            };
            let entry = button(text(label).size(13).wrapping(text::Wrapping::None))
                .on_press(Message::QueueJump(index))
                .width(Length::Fill)
                .padding([2, 6])
                .style(move |theme: &Theme, status| {
                    if is_current {
                        button::primary(theme, status)
                    } else {
                        button::text(theme, status)
                    }
                });
            let remove = button(text("×").size(13))
                .on_press(Message::QueueRemove(index))
                .padding([2, 8])
                .style(button::text);
            col = col.push(
                row![entry, remove]
                    .height(QUEUE_ROW_H)
                    .align_y(Alignment::Center),
            );
        }
        container(scrollable(col.width(Length::Fill)).height(Length::Fill))
            .padding([4, 10])
            .height(200)
            .width(Length::Fill)
            .into()
    }

    fn transport(&self) -> Element<'_, Message> {
        let s = &self.player;
        let (title, artist) = match &s.track {
            Some(t) => (
                t.title.clone().unwrap_or_else(|| t.id.0.clone()),
                t.artist.clone().unwrap_or_default(),
            ),
            None => ("Nothing playing".to_string(), String::new()),
        };
        let play_label = if s.playing { "Pause" } else { "Play" };
        let duration = s.duration_ms.max(0) as f32;
        let position = self
            .seeking
            .unwrap_or(s.position_ms.max(0) as f32)
            .min(duration);
        let time = format!(
            "{} / {}",
            format_duration(position as u64),
            format_duration(duration as u64)
        );
        let seek = slider(0.0..=duration.max(1.0), position, Message::Seeking)
            .on_release(Message::SeekReleased)
            .step(250.0_f32);
        let repeat_label = match s.repeat {
            RepeatMode::Off => "Repeat off",
            RepeatMode::All => "Repeat all",
            RepeatMode::One => "Repeat one",
        };
        let shuffle_label = if s.shuffle {
            "Shuffle on"
        } else {
            "Shuffle off"
        };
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
            row![seek, text(time).size(13)]
                .spacing(8)
                .align_y(Alignment::Center),
            row![
                button(text("Prev")).on_press(Message::Previous),
                button(text(play_label).center())
                    .on_press(Message::Toggle)
                    .width(72),
                button(text("Next")).on_press(Message::Next),
                button(text("Stop")).on_press(Message::Stop),
                space::horizontal(),
                text("Vol").size(13),
                slider(0.0..=1.0, s.volume, Message::Volume)
                    .step(0.01_f32)
                    .width(90),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                button(text(repeat_label).size(13)).on_press(Message::CycleRepeat),
                button(text(shuffle_label).size(13)).on_press(Message::ToggleShuffle),
            ]
            .spacing(8),
        ]
        .spacing(4);
        container(col).padding(10).width(Length::Fill).into()
    }
}

fn track_row(index: usize, t: &Track, is_current: bool, selected: bool) -> Element<'_, Message> {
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
    let body = container(content)
        .width(Length::Fill)
        .height(ROW_H)
        .padding([4, 10])
        .align_y(Alignment::Center)
        .style(move |theme: &Theme| {
            let palette = theme.extended_palette();
            let background = if is_current {
                Some(palette.primary.weak.color)
            } else if selected {
                Some(palette.background.strong.color)
            } else {
                None
            };
            container::Style {
                background: background.map(Background::Color),
                text_color: is_current.then_some(palette.primary.weak.text),
                ..container::Style::default()
            }
        });
    mouse_area(body)
        .on_press(Message::Select(index))
        .on_double_click(Message::PlayRow(index))
        .into()
}
