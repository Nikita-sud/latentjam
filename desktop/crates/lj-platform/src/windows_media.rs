// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The system's media panel (the one in the volume flyout and on the lock screen) and the media
//! keys of keyboards and headsets: Windows calls it the System Media Transport Controls.
//!
//! A desktop program gets its controls for a window. They are asked for a small hidden window of
//! their own on a thread of their own, so this file needs nothing from the window toolkit and the
//! buttons work whatever the main window is doing. Everything that touches the controls runs on
//! that thread; the rest of the app only sends it what to show.
//!
//! Windows does not run the position on by itself, so while a track plays the position is sent
//! again every few seconds.
//!
//! The cover is handed over as the file's own JPEG or PNG bytes in a stream in memory; Windows
//! decodes and scales it itself. It is given once per track and stays until the next one.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use lj_core::{Artwork, MediaButton, MediaControls, NowPlaying};
use windows::core::{factory, w, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::{
    ISystemMediaTransportControlsInterop, RoInitialize, RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostQuitMessage,
    PostThreadMessageW, RegisterClassW, TranslateMessage, MSG, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WNDCLASSW,
};

/// A seek or a stall shows as a position this far from where the track should be by now.
const POSITION_SLACK_MS: u64 = 1500;

/// While a track plays, its position is sent again after this long: Microsoft's advice for the
/// panel's progress line.
const POSITION_REFRESH_MS: u64 = 5000;

/// The message that tells the controls' thread to read its channel.
const WM_WAKE: u32 = WM_APP + 1;

type Handler = Arc<Mutex<Option<Box<dyn Fn(MediaButton) + Send>>>>;

enum Command {
    Show(Option<NowPlaying>),
    Art(Option<Artwork>),
    #[cfg(test)]
    Read(Sender<Result<Shown, String>>),
    Quit,
}

/// What the panel holds, read back from Windows.
#[cfg(test)]
#[derive(Debug, PartialEq)]
struct Shown {
    enabled: bool,
    playing: bool,
    closed: bool,
    title: String,
    artist: String,
    album: String,
    /// The cover's bytes as Windows hands them back.
    art: Option<Vec<u8>>,
}

/// The media panel and the media keys of this PC. Where Windows has no such panel the value is
/// still made and simply does nothing.
pub struct SystemMediaControls {
    handler: Handler,
    thread: Option<(Sender<Command>, u32, JoinHandle<()>)>,
    published: Option<(NowPlaying, Instant)>,
}

impl SystemMediaControls {
    pub fn new() -> Self {
        // The panel shows the program under the name Windows knows it by.
        super::name_the_process();
        let handler: Handler = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let for_thread = handler.clone();
        let join = std::thread::Builder::new()
            .name("media-controls".into())
            .spawn(move || run(rx, ready_tx, for_thread));
        let thread = match (join, ready_rx.recv()) {
            (Ok(join), Ok(Some(id))) => Some((tx, id, join)),
            (Ok(join), _) => {
                let _ = join.join();
                None
            }
            (Err(_), _) => None,
        };
        Self {
            handler,
            thread,
            published: None,
        }
    }

    /// Whether Windows gave this program a media panel.
    pub fn is_available(&self) -> bool {
        self.thread.is_some()
    }

    fn send(&self, command: Command) {
        if let Some((tx, id, _)) = &self.thread {
            if tx.send(command).is_ok() {
                // SAFETY: posts a message with no pointers in it to a thread id; a thread that
                // has ended makes the call fail, nothing more.
                let _ = unsafe { PostThreadMessageW(*id, WM_WAKE, WPARAM(0), LPARAM(0)) };
            }
        }
    }
}

impl Default for SystemMediaControls {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SystemMediaControls {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some((_, _, join)) = self.thread.take() {
            let _ = join.join();
        }
    }
}

impl MediaControls for SystemMediaControls {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>) {
        let at = Instant::now();
        let previous = self
            .published
            .as_ref()
            .map(|(p, t)| (p, elapsed_ms(*t, at)));
        if !needs_publishing(previous, now) {
            return;
        }
        self.send(Command::Show(now.cloned()));
        self.published = now.map(|n| (n.clone(), at));
    }

    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>) {
        if let Ok(mut slot) = self.handler.lock() {
            *slot = Some(handler);
        }
    }

    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        self.send(Command::Art(artwork));
    }
}

/// The hidden window and the controls Windows gave for it. Lives on the controls' thread only.
struct Panel {
    window: HWND,
    controls: SystemMediaTransportControls,
    /// The playing track's cover, ready for Windows.
    art: Option<RandomAccessStreamReference>,
    /// Whether the panel already holds `art`. Clearing the panel drops the picture too.
    art_shown: bool,
}

impl Panel {
    fn open(handler: Handler) -> windows::core::Result<Panel> {
        // SAFETY: plain window calls with a class name and a window procedure that live for the
        // whole program. Registering the class a second time (a second panel in one process)
        // fails harmlessly: the class is already there.
        let window = unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("LatentJamMediaControls");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("LatentJam"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let controls = match Self::controls_for(window, handler) {
            Ok(controls) => controls,
            Err(e) => {
                // SAFETY: the window was made above on this thread and nothing else holds it.
                let _ = unsafe { DestroyWindow(window) };
                return Err(e);
            }
        };
        Ok(Panel {
            window,
            controls,
            art: None,
            art_shown: false,
        })
    }

    fn controls_for(
        window: HWND,
        handler: Handler,
    ) -> windows::core::Result<SystemMediaTransportControls> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: `window` is a live window of this thread.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;

        let pressed = handler.clone();
        controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            if let Some(button) = button(args.ok()?.Button()?) {
                press(&pressed, button);
            }
            Ok(())
        }))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(move |_, args| {
            let ticks = args.ok()?.RequestedPlaybackPosition()?.Duration;
            if let Some(ms) = ticks_to_ms(ticks) {
                press(&handler, MediaButton::SeekTo(ms));
            }
            Ok(())
        }))?;
        Ok(controls)
    }

    fn show(&mut self, now: Option<&NowPlaying>) -> windows::core::Result<()> {
        let updater = self.controls.DisplayUpdater()?;
        let Some(now) = now else {
            self.art_shown = false;
            updater.ClearAll()?;
            updater.Update()?;
            self.controls
                .SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            return self.controls.SetIsEnabled(false);
        };
        self.controls.SetIsEnabled(true)?;
        updater.SetType(MediaPlaybackType::Music)?;
        let music = updater.MusicProperties()?;
        music.SetTitle(&HSTRING::from(now.title.as_str()))?;
        music.SetArtist(&HSTRING::from(now.artist.as_str()))?;
        music.SetAlbumTitle(&HSTRING::from(now.album.as_str()))?;
        if !self.art_shown {
            updater.SetThumbnail(self.art.as_ref())?;
            self.art_shown = true;
        }
        updater.Update()?;
        self.controls.SetPlaybackStatus(if now.playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })?;

        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        let end = ms_to_span(now.duration_ms);
        timeline.SetStartTime(ms_to_span(0))?;
        timeline.SetMinSeekTime(ms_to_span(0))?;
        timeline.SetEndTime(end)?;
        timeline.SetMaxSeekTime(end)?;
        timeline.SetPosition(ms_to_span(now.position_ms.min(now.duration_ms)))?;
        self.controls.UpdateTimelineProperties(&timeline)
    }

    /// Takes the playing track's cover. A panel that shows a track gets the picture at once; an
    /// empty one gets it with the track. A picture Windows cannot take is shown as no picture.
    fn set_art(&mut self, artwork: Option<&Artwork>) -> windows::core::Result<()> {
        let made = artwork
            .filter(|a| !a.bytes.is_empty())
            .map(|a| stream_of(&a.bytes));
        let (art, refused) = match made {
            Some(Ok(art)) => (Some(art), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        self.art = art;
        self.art_shown = false;
        let updater = self.controls.DisplayUpdater()?;
        if updater.Type()? == MediaPlaybackType::Music {
            updater.SetThumbnail(self.art.as_ref())?;
            self.art_shown = true;
            updater.Update()?;
        }
        refused.map_or(Ok(()), Err)
    }

    #[cfg(test)]
    fn read(&self) -> windows::core::Result<Shown> {
        let updater = self.controls.DisplayUpdater()?;
        let status = self.controls.PlaybackStatus()?;
        // A cleared panel is of no kind, and Windows refuses to hand out the music fields then.
        let text = |field: fn(
            &windows::Media::MusicDisplayProperties,
        ) -> windows::core::Result<HSTRING>| {
            if updater.Type()? != MediaPlaybackType::Music {
                return Ok(String::new());
            }
            field(&updater.MusicProperties()?).map(|t| t.to_string())
        };
        Ok(Shown {
            enabled: self.controls.IsEnabled()?,
            playing: status == MediaPlaybackStatus::Playing,
            closed: status == MediaPlaybackStatus::Closed,
            title: text(|m| m.Title())?,
            artist: text(|m| m.Artist())?,
            album: text(|m| m.AlbumTitle())?,
            // No picture comes back as an error with no code in it.
            art: match updater.Thumbnail() {
                Ok(art) => Some(bytes_of(&art)?),
                Err(_) => None,
            },
        })
    }
}

/// The picture's bytes as a stream in memory, the form the panel takes a cover in.
fn stream_of(bytes: &[u8]) -> windows::core::Result<RandomAccessStreamReference> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    let stream = InMemoryRandomAccessStream::new()?;
    // Memory only, so the wait is short; the controls' thread may block.
    stream.WriteAsync(&writer.DetachBuffer()?)?.join()?;
    stream.Seek(0)?;
    RandomAccessStreamReference::CreateFromStream(&stream)
}

#[cfg(test)]
fn bytes_of(art: &RandomAccessStreamReference) -> windows::core::Result<Vec<u8>> {
    use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
    let stream = art.OpenReadAsync()?.join()?;
    let size = u32::try_from(stream.Size()?).unwrap_or(u32::MAX);
    let read = stream
        .GetInputStreamAt(0)?
        .ReadAsync(&Buffer::Create(size)?, size, InputStreamOptions::None)?
        .join()?;
    let mut bytes = vec![0u8; read.Length()? as usize];
    DataReader::FromBuffer(&read)?.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

impl Drop for Panel {
    fn drop(&mut self) {
        let _ = self.controls.SetIsEnabled(false);
        // SAFETY: the window belongs to this thread, which is the only one that drops the panel.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

/// The hidden window answers every message the default way.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: passes on exactly what Windows handed in.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// The controls' thread: opens the panel, says whether that worked, then serves messages until it
/// is told to stop.
fn run(commands: Receiver<Command>, ready: Sender<Option<u32>>, handler: Handler) {
    // SAFETY: joins this new thread to the Windows Runtime; it is never left, the thread ends.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let mut panel = match Panel::open(handler) {
        Ok(panel) => panel,
        Err(e) => {
            eprintln!("[media] no system media panel: {e}");
            let _ = ready.send(None);
            return;
        }
    };
    // The window above gave this thread its message queue, so wake-ups can be posted from now on.
    // SAFETY: no arguments, no failure.
    let _ = ready.send(Some(unsafe { GetCurrentThreadId() }));

    let mut message = MSG::default();
    // SAFETY: `message` is a valid place for each message; 0 means "quit" and -1 an error.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.hwnd.0.is_null() && message.message == WM_WAKE {
            while let Ok(command) = commands.try_recv() {
                match command {
                    Command::Show(now) => {
                        if let Err(e) = panel.show(now.as_ref()) {
                            eprintln!("[media] the system media panel refused an update: {e}");
                        }
                    }
                    Command::Art(art) => {
                        if let Err(e) = panel.set_art(art.as_ref()) {
                            eprintln!("[media] the system media panel refused a cover: {e}");
                        }
                    }
                    #[cfg(test)]
                    Command::Read(answer) => {
                        let _ = answer.send(panel.read().map_err(|e| e.to_string()));
                    }
                    // SAFETY: asks this thread's own loop to end.
                    Command::Quit => unsafe { PostQuitMessage(0) },
                }
            }
        } else {
            // SAFETY: hands a message this thread just received back to Windows.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

fn press(handler: &Handler, button: MediaButton) {
    if let Ok(slot) = handler.lock() {
        if let Some(handler) = slot.as_ref() {
            handler(button);
        }
    }
}

/// The panel's buttons this player answers. Fast-forward, rewind, record and the channel buttons
/// are never switched on.
fn button(pressed: SystemMediaTransportControlsButton) -> Option<MediaButton> {
    match pressed {
        SystemMediaTransportControlsButton::Play => Some(MediaButton::Play),
        SystemMediaTransportControlsButton::Pause => Some(MediaButton::Pause),
        SystemMediaTransportControlsButton::Stop => Some(MediaButton::Stop),
        SystemMediaTransportControlsButton::Next => Some(MediaButton::Next),
        SystemMediaTransportControlsButton::Previous => Some(MediaButton::Previous),
        _ => None,
    }
}

/// Windows counts time in steps of 100 nanoseconds.
const TICKS_PER_MS: i64 = 10_000;

fn ms_to_span(ms: u64) -> TimeSpan {
    TimeSpan {
        Duration: i64::try_from(ms)
            .unwrap_or(i64::MAX)
            .saturating_mul(TICKS_PER_MS),
    }
}

/// A position from the panel's progress line; `None` for a negative one.
fn ticks_to_ms(ticks: i64) -> Option<u64> {
    u64::try_from(ticks / TICKS_PER_MS).ok()
}

fn elapsed_ms(from: Instant, to: Instant) -> u64 {
    u64::try_from(to.saturating_duration_since(from).as_millis()).unwrap_or(u64::MAX)
}

/// Whether `now` must be sent to the panel. `previous` is what was sent last, with the time that
/// has passed since.
fn needs_publishing(previous: Option<(&NowPlaying, u64)>, now: Option<&NowPlaying>) -> bool {
    let (Some((old, since_ms)), Some(now)) = (previous, now) else {
        return previous.is_some() || now.is_some();
    };
    if old.title != now.title
        || old.artist != now.artist
        || old.album != now.album
        || old.duration_ms != now.duration_ms
        || old.playing != now.playing
    {
        return true;
    }
    if !old.playing {
        // At rest only a seek moves the position, however short.
        return old.position_ms != now.position_ms;
    }
    since_ms >= POSITION_REFRESH_MS
        || old
            .position_ms
            .saturating_add(since_ms)
            .abs_diff(now.position_ms)
            > POSITION_SLACK_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(position_ms: u64, playing: bool) -> NowPlaying {
        NowPlaying {
            title: "Песня".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 200_000,
            position_ms,
            playing,
        }
    }

    fn read(controls: &SystemMediaControls) -> Shown {
        let (tx, rx) = mpsc::channel();
        controls.send(Command::Read(tx));
        rx.recv()
            .expect("the controls' thread answers")
            .unwrap_or_else(|e| panic!("the panel cannot be read: {e}"))
    }

    #[test]
    fn windows_gives_the_program_a_media_panel() {
        assert!(SystemMediaControls::new().is_available());
    }

    #[test]
    fn a_track_is_shown_then_paused_then_cleared() {
        let mut controls = SystemMediaControls::new();
        if !controls.is_available() {
            // Reported by the test above; nothing to read here.
            return;
        }
        controls.set_now_playing(Some(&track(1_000, true)));
        let shown = read(&controls);
        assert_eq!(
            shown,
            Shown {
                enabled: true,
                playing: true,
                closed: false,
                title: "Песня".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                art: None,
            }
        );

        controls.set_now_playing(Some(&track(1_000, false)));
        let shown = read(&controls);
        assert!(shown.enabled && !shown.playing && !shown.closed);

        controls.set_now_playing(None);
        let shown = read(&controls);
        assert!(!shown.enabled && shown.closed);
        assert_eq!(shown.title, "");
    }

    fn cover(bytes: &[u8]) -> Option<Artwork> {
        Some(Artwork {
            bytes: bytes.into(),
            mime: "image/png".into(),
        })
    }

    #[test]
    fn a_cover_comes_and_goes_with_its_track() {
        let mut controls = SystemMediaControls::new();
        if !controls.is_available() {
            return;
        }
        // Windows keeps the bytes as they are; whether they are a picture is the panel's matter.
        let first: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
        let second = b"\x89PNG\r\n\x1a\nsecond".to_vec();

        // The cover arrives before the track: nothing is shown yet, then both together.
        controls.set_artwork(cover(&first));
        assert_eq!(read(&controls).art, None);
        controls.set_now_playing(Some(&track(0, true)));
        assert_eq!(read(&controls).art.as_deref(), Some(&first[..]));

        // The position running on leaves the cover alone.
        controls.set_now_playing(Some(&track(60_000, true)));
        assert_eq!(read(&controls).art.as_deref(), Some(&first[..]));

        // The next track's cover arrives after the track itself (its file is read on the side).
        let mut next = track(0, true);
        next.title = "Other".into();
        controls.set_now_playing(Some(&next));
        controls.set_artwork(cover(&second));
        let shown = read(&controls);
        assert_eq!(shown.title, "Other");
        assert_eq!(shown.art.as_deref(), Some(&second[..]));

        // A track without a cover, and an empty picture, show none.
        controls.set_artwork(None);
        assert_eq!(read(&controls).art, None);
        controls.set_artwork(cover(&second));
        controls.set_artwork(cover(&[]));
        assert_eq!(read(&controls).art, None);
        assert_eq!(read(&controls).title, "Other");

        // Nothing playing clears the picture, and the cover kept for the track comes back with it.
        controls.set_artwork(cover(&first));
        controls.set_now_playing(None);
        assert_eq!(read(&controls).art, None);
        controls.set_now_playing(Some(&track(0, false)));
        assert_eq!(read(&controls).art.as_deref(), Some(&first[..]));
    }

    #[test]
    fn two_panels_in_one_process_do_not_disturb_each_other() {
        let mut first = SystemMediaControls::new();
        let mut second = SystemMediaControls::new();
        if !first.is_available() || !second.is_available() {
            return;
        }
        first.set_now_playing(Some(&track(0, true)));
        let mut other = track(0, false);
        other.title = "Other".into();
        second.set_now_playing(Some(&other));
        assert_eq!(read(&first).title, "Песня");
        assert_eq!(read(&second).title, "Other");
        drop(first);
        assert_eq!(read(&second).title, "Other");
    }

    #[test]
    fn a_pressed_button_reaches_the_handler() {
        let handler: Handler = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        *handler.lock().unwrap() = Some(Box::new(move |b| {
            let _ = tx.send(b);
        }));
        press(&handler, MediaButton::Next);
        assert_eq!(rx.try_recv(), Ok(MediaButton::Next));
    }

    #[test]
    fn only_the_buttons_the_player_has_are_answered() {
        use SystemMediaTransportControlsButton as B;
        assert_eq!(button(B::Play), Some(MediaButton::Play));
        assert_eq!(button(B::Pause), Some(MediaButton::Pause));
        assert_eq!(button(B::Stop), Some(MediaButton::Stop));
        assert_eq!(button(B::Next), Some(MediaButton::Next));
        assert_eq!(button(B::Previous), Some(MediaButton::Previous));
        assert_eq!(button(B::FastForward), None);
        assert_eq!(button(B::Record), None);
    }

    #[test]
    fn times_cross_to_windows_steps_and_back() {
        assert_eq!(ms_to_span(1_500).Duration, 15_000_000);
        assert_eq!(ms_to_span(u64::MAX).Duration, i64::MAX);
        assert_eq!(ticks_to_ms(15_000_000), Some(1_500));
        assert_eq!(ticks_to_ms(9_999), Some(0));
        assert_eq!(ticks_to_ms(-10_000), None);
    }

    #[test]
    fn first_track_and_clearing_are_published() {
        assert!(needs_publishing(None, Some(&track(0, true))));
        assert!(needs_publishing(Some((&track(0, true), 10)), None));
        assert!(!needs_publishing(None, None));
    }

    #[test]
    fn a_playing_position_is_sent_again_only_every_few_seconds() {
        let old = track(10_000, true);
        assert!(!needs_publishing(
            Some((&old, 2_000)),
            Some(&track(12_000, true))
        ));
        assert!(needs_publishing(
            Some((&old, 5_000)),
            Some(&track(15_000, true))
        ));
    }

    #[test]
    fn a_seek_pause_and_a_new_track_are_published() {
        let old = track(10_000, true);
        assert!(needs_publishing(
            Some((&old, 1_000)),
            Some(&track(60_000, true))
        ));
        assert!(needs_publishing(
            Some((&old, 0)),
            Some(&track(10_000, false))
        ));
        let mut next = track(10_000, true);
        next.title = "Other".into();
        assert!(needs_publishing(Some((&old, 0)), Some(&next)));
    }

    #[test]
    fn a_paused_track_does_not_run_on() {
        let old = track(10_000, false);
        assert!(!needs_publishing(
            Some((&old, 60_000)),
            Some(&track(10_000, false))
        ));
        assert!(needs_publishing(
            Some((&old, 60_000)),
            Some(&track(70_000, false))
        ));
    }
}
