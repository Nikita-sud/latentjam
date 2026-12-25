// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The graphics device going away while the program runs: a driver that is updated or reset, a
//! card that is taken out, some resumes from sleep.
//!
//! The window toolkit cannot make another device. It either panics, which ends a release build on
//! the spot, or it writes a note and draws again at once, for ever, in a window that stands still.
//! So the program starts itself again: it saves all that Quit saves, starts its own file with
//! [`RESTART_ENV`] and ends. The new process reads there whether music played (it goes on from its
//! place, with the sleep timer) and what is to draw its window: the graphics card once more, or,
//! when the device was lost again within [`SOON`], the processor alone, which has no device to
//! lose. So one trouble costs two restarts at the most.
//!
//! Not on macOS, where the toolkit's drawing (Metal) reports no lost device, and not in a build
//! whose panics unwind (debug builds, tests): a person who works on the program wants to see them.

use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use lj_player::{Command, SleepRequest, SleepTimerState};

/// Set by the program for the process it starts in its own place; not for people.
pub const RESTART_ENV: &str = "LATENTJAM_RESTART";

/// Whether this build starts itself again.
const RESTARTS: bool = cfg!(all(panic = "abort", not(target_os = "macos")));

/// A device lost again this soon after a restart is not tried a third time. A driver's update
/// resets the card more than once within a minute or two, and a card in trouble does it every few
/// minutes: both are well within this. A music player that breaks off more often than once in ten
/// minutes is worse than one drawn by the processor until its next start.
const SOON: Duration = Duration::from_secs(10 * 60);

/// The longest the saving is waited for. The analysis process alone may take five seconds to end;
/// the queue, the history and the settings take moments. A music file that is still being written
/// after this is left as a crash leaves it, and the next start puts it right.
const SAVE_BOUND: Duration = Duration::from_secs(15);

/// The longest a line for the log is waited for: its pipe may be full.
const SAY_BOUND: Duration = Duration::from_millis(500);

/// What draws the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draw {
    /// The graphics card, as in every start.
    Card,
    /// The processor alone.
    Processor,
}

/// What the player was doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Playing {
    pub playing: bool,
    pub sleep: SleepTimerState,
}

/// What a process that starts in the place of another is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Restart {
    pub draw: Draw,
    pub was: Playing,
}

impl Restart {
    /// `graphics-lost draw=card play=yes sleep=12`.
    fn encode(&self) -> String {
        let draw = match self.draw {
            Draw::Card => "card",
            Draw::Processor => "processor",
        };
        let play = if self.was.playing { "yes" } else { "no" };
        let sleep = match self.was.sleep {
            SleepTimerState::Off => "off".to_string(),
            SleepTimerState::EndOfTrack => "track".to_string(),
            SleepTimerState::Countdown { remaining_minutes } => remaining_minutes.to_string(),
        };
        format!("graphics-lost draw={draw} play={play} sleep={sleep}")
    }

    /// `None` for anything [`encode`](Self::encode) does not write: an ordinary start.
    fn parse(text: &str) -> Option<Restart> {
        let mut words = text.split(' ');
        if words.next() != Some("graphics-lost") {
            return None;
        }
        let draw = match words.next()?.strip_prefix("draw=")? {
            "card" => Draw::Card,
            "processor" => Draw::Processor,
            _ => return None,
        };
        let playing = match words.next()?.strip_prefix("play=")? {
            "yes" => true,
            "no" => false,
            _ => return None,
        };
        let sleep = match words.next()?.strip_prefix("sleep=")? {
            "off" => SleepTimerState::Off,
            "track" => SleepTimerState::EndOfTrack,
            minutes => SleepTimerState::Countdown {
                remaining_minutes: minutes.parse::<i32>().ok().filter(|m| *m > 0)?,
            },
        };
        words.next().is_none().then_some(Restart {
            draw,
            was: Playing { playing, sleep },
        })
    }

    /// What the player, which comes back paused at its place, is asked to do.
    pub fn commands(&self) -> Vec<Command> {
        let mut out = Vec::new();
        if self.was.playing {
            out.push(Command::Play);
        }
        match self.was.sleep {
            SleepTimerState::Off => {}
            SleepTimerState::EndOfTrack => out.push(Command::SleepTimer(SleepRequest::EndOfTrack)),
            SleepTimerState::Countdown { remaining_minutes } => out.push(Command::SleepTimer(
                SleepRequest::Minutes(remaining_minutes),
            )),
        }
        out
    }
}

/// What this process was told by the one it replaces, if it does replace one. The programs this
/// one starts are not to read it, so it is taken away: call before any thread is started.
pub fn told_at_start() -> Option<Restart> {
    let told = std::env::var_os(RESTART_ENV)?;
    std::env::remove_var(RESTART_ENV);
    Restart::parse(told.to_str()?)
}

/// What draws the window after a loss, in a process that was itself started for one with `told`
/// (`None`: an ordinary start) and has run for `up`. `None`: no further start.
fn next_draw(told: Option<Draw>, up: Duration) -> Option<Draw> {
    match told {
        None => Some(Draw::Card),
        Some(Draw::Card) if up >= SOON => Some(Draw::Card),
        Some(Draw::Card) => Some(Draw::Processor),
        // No device was asked for, so none was lost: whatever this is, a start does not help.
        Some(Draw::Processor) => None,
    }
}

/// Whether a panic with this message is the drawing code giving up. wgpu panics itself when a
/// lost device is seen in one of the calls that report nothing (showing the frame, reaching a
/// buffer, waiting). What was made on a lost device is invalid, and using it counts as an error
/// nobody handles (`wgpu error:`); so does graphics memory that ran out. The toolkit panics when
/// it cannot make the window's surface again. In all of them the window is gone and the rest of
/// the program is well.
fn is_loss(message: &str) -> bool {
    [
        "Error in Surface::",
        "Error in Buffer::",
        "Error in Device::",
        "wgpu error:",
        "Create surface:",
    ]
    .iter()
    .any(|start| message.starts_with(start))
}

/// Whether a note of the toolkit says that the frame could not be begun because the device is
/// lost. Of all errors only that one ends as `Other`: wgpu has a name for each state of the
/// surface and panics at the rest. The toolkit draws again at once after it.
pub fn is_loss_note(target: &str, level: log::Level, text: &str) -> bool {
    level == log::Level::Error
        && target.starts_with("iced_winit")
        && text == "Error Other when presenting surface."
}

/// The end of the program, which may be asked for from several threads: by the window, by the
/// system, by a lost device. Every clone is the same.
#[derive(Clone, Default)]
pub struct Ending(Arc<(Mutex<Progress>, Condvar)>);

#[derive(Default)]
struct Progress {
    begun: bool,
    done: bool,
    asked_again: bool,
    /// Told to end, by a way that only reaches the window.
    leaving: bool,
}

impl Ending {
    /// Runs `save` for the first who asks; whoever asks later waits until it is done.
    pub fn once(&self, save: impl FnOnce()) {
        let (progress, changed) = &*self.0;
        {
            let mut now = progress.lock().unwrap_or_else(PoisonError::into_inner);
            if now.begun {
                now.asked_again = true;
                drop(
                    changed
                        .wait_while(now, |p| !p.done)
                        .unwrap_or_else(PoisonError::into_inner),
                );
                return;
            }
            now.begun = true;
        }
        save();
        progress.lock().unwrap_or_else(PoisonError::into_inner).done = true;
        changed.notify_all();
    }

    /// The program was told to end and the window is about to hear of it, which then saves. A
    /// window without its graphics device never hears it: the program does not start again.
    pub fn leave(&self) {
        self.0
             .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .leaving = true;
    }

    /// Whether anyone but the one who saves wants the program to end.
    fn for_good(&self) -> bool {
        let now = self.0 .0.lock().unwrap_or_else(PoisonError::into_inner);
        now.asked_again || now.leaving
    }
}

/// What is done before the program starts again.
pub struct Work {
    /// What the player is doing.
    pub look: Box<dyn FnOnce() -> Playing + Send>,
    /// What every end of the program saves.
    pub save: Box<dyn FnOnce() + Send>,
}

/// Does `work` on a thread of its own and waits for it, at most `bound`: the thread that calls
/// this may have stopped anywhere, with any lock held. What the player was doing; `None` when the
/// program is ending for another reason too (closed by the person, by a signal, by the end of the
/// session or by an installer), and so must not start again.
fn save_within(bound: Duration, ending: &Ending, work: Work) -> Option<Playing> {
    let by = Instant::now() + bound;
    let (tell, told) = mpsc::channel();
    let theirs = ending.clone();
    // Should no thread start, `tell` is dropped with the closure and nothing is waited for.
    let _ = std::thread::Builder::new()
        .name("graphics-lost".into())
        .spawn(move || {
            theirs.once(|| {
                let _ = tell.send((work.look)());
                (work.save)();
            });
        });
    let playing = told.recv_timeout(bound).unwrap_or_default();
    // Nothing more is sent: this ends when the thread does.
    let _ = told.recv_timeout(by.saturating_duration_since(Instant::now()));
    (!ending.for_good()).then_some(playing)
}

/// Writes a line for the log, waiting only so long for a pipe that no one empties.
fn say(line: String) {
    let (done, wait) = mpsc::channel::<()>();
    let _ = std::thread::Builder::new()
        .name("graphics-lost-note".into())
        .spawn(move || {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{line}");
            drop(done);
        });
    let _ = wait.recv_timeout(SAY_BOUND);
}

struct Watch {
    /// This program's file, asked for at the start: on Linux a file replaced by an update has
    /// another name afterwards.
    program: Option<PathBuf>,
    started: Instant,
    told: Option<Draw>,
    ending: Ending,
    work: Mutex<Option<Work>>,
}

static WATCH: OnceLock<Watch> = OnceLock::new();
static RESTARTING: AtomicBool = AtomicBool::new(false);

/// From now on a lost device starts the program again. `started`: when this process did, and
/// `told` what it was told then. Call after the log is started (its panic hook goes first).
pub fn watch(started: Instant, told: Option<Restart>, ending: Ending, work: Work) {
    if !RESTARTS {
        return;
    }
    let watch = Watch {
        program: std::env::current_exe().ok(),
        started,
        told: told.map(|r| r.draw),
        ending,
        work: Mutex::new(Some(work)),
    };
    if WATCH.set(watch).is_err() {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        if RESTARTING.load(Ordering::SeqCst) {
            // Another thread failed while the program saves: the panic would end it all at once.
            hold();
            return;
        }
        let payload = info.payload();
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        if is_loss(message) {
            restart("it ended the drawing");
        }
    }));
}

/// Keeps a thread from going on for longer than a restart can take.
fn hold() {
    std::thread::sleep(2 * SAVE_BOUND);
}

/// The graphics device is lost (`how` it showed, for the log): saves, starts the program again and
/// ends this process. Comes back only where nothing [`watch`]es.
pub fn restart(how: &str) {
    let Some(watch) = WATCH.get() else {
        return;
    };
    if RESTARTING.swap(true, Ordering::SeqCst) {
        hold();
        return;
    }
    let next = next_draw(watch.told, watch.started.elapsed());
    say(format!(
        "[graphics] the graphics device is lost ({how}): saving; the next start draws with: {next:?}"
    ));
    let work = watch
        .work
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let was = work.and_then(|work| save_within(SAVE_BOUND, &watch.ending, work));
    // Before the next start, not after it: this process then ends at once. The log may take a
    // moment, in which the program can still be told to end.
    lj_platform::log::finish();
    let was = was.filter(|_| !watch.ending.for_good());
    let code = match (next, was) {
        (Some(draw), Some(was)) => match start(watch.program.as_deref(), &Restart { draw, was }) {
            Ok(()) => 0,
            Err(e) => {
                say(format!("[graphics] the program did not start again: {e}"));
                lj_platform::log::finish();
                1
            }
        },
        (None, _) => 1,
        // It was ending anyway.
        (_, None) => 0,
    };
    // At once, without the system's crash report and without the graphics driver's own clean-up,
    // which may wait for the lost device. The data folder's lock goes with the process and not
    // before: nothing of this one may write there once the next has it. The next one waits for it.
    lj_platform::end_now(code)
}

/// Starts `program` with `restart` and nothing else: the files of this start's command line are in
/// the queue. Its standard error is not this one's, which is the pipe of a log that ends with
/// this process.
fn start(program: Option<&Path>, restart: &Restart) -> std::io::Result<()> {
    let program = program.ok_or_else(|| std::io::Error::other("its file is not known"))?;
    Program::new(program)
        .env(RESTART_ENV, restart.encode())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTHING: Playing = Playing {
        playing: false,
        sleep: SleepTimerState::Off,
    };
    /// Longer than any machine needs for what is waited for here.
    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn a_lost_device_is_known_by_its_panic() {
        for lost in [
            "Error in Surface::present: Validation Error\n\nCaused by:\n  Parent device is lost\n",
            "Error in Surface::get_current_texture_view: Validation Error\n\nCaused by:\n  \
             Surface is not configured for presentation\n",
            "Error in Buffer::get_mapped_range: Validation Error\n\nCaused by:\n  Buffer is invalid\n",
            "Error in Device::poll: Validation Error\n\nCaused by:\n  Parent device is lost\n",
            "wgpu error: Validation Error\n\nCaused by:\n  In Queue::submit\n",
            "wgpu error: Out of Memory\n",
            "Create surface: CreateSurfaceError { inner: Hal(FailedToCreateSurfaceForAnyBackend({})) }",
        ] {
            assert!(is_loss(lost), "{lost}");
        }
        for other in [
            "",
            "index out of bounds: the len is 3 but the index is 7",
            "called `Option::unwrap()` on a `None` value",
            "the player thread starts: Error in Surface::present",
            "Error in the queue",
        ] {
            assert!(!is_loss(other), "{other}");
        }
    }

    #[test]
    fn a_lost_device_is_known_by_the_toolkits_note() {
        use log::Level::{Error, Warn};
        let note = "Error Other when presenting surface.";
        assert!(is_loss_note("iced_winit", Error, note));
        assert!(!is_loss_note("iced_winit", Warn, note));
        assert!(!is_loss_note("wgpu_core::present", Error, note));
        // A hidden window's frame may just not come in time.
        let late = "Error Timeout when presenting surface.";
        assert!(!is_loss_note("iced_winit", Error, late));
    }

    #[test]
    fn the_card_is_tried_once_more_and_then_the_processor_draws() {
        let moment = Duration::from_secs(5);
        assert_eq!(next_draw(None, moment), Some(Draw::Card));
        assert_eq!(next_draw(None, 10 * SOON), Some(Draw::Card));
        assert_eq!(next_draw(Some(Draw::Card), moment), Some(Draw::Processor));
        // Long after the last one it is a new trouble.
        assert_eq!(next_draw(Some(Draw::Card), SOON), Some(Draw::Card));
    }

    #[test]
    fn restarts_that_follow_each_other_end() {
        let mut told = None;
        let mut starts = 0;
        while let Some(draw) = next_draw(told, SOON - Duration::from_millis(1)) {
            told = Some(draw);
            starts += 1;
            assert!(starts < 10, "a chain of restarts");
        }
        assert_eq!((starts, told), (2, Some(Draw::Processor)));
    }

    #[test]
    fn the_next_process_reads_what_it_is_told() {
        for draw in [Draw::Card, Draw::Processor] {
            for playing in [true, false] {
                for sleep in [
                    SleepTimerState::Off,
                    SleepTimerState::EndOfTrack,
                    SleepTimerState::Countdown {
                        remaining_minutes: 12,
                    },
                ] {
                    let was = Playing { playing, sleep };
                    let told = Restart { draw, was };
                    assert_eq!(Restart::parse(&told.encode()), Some(told));
                }
            }
        }
    }

    #[test]
    fn anything_else_is_an_ordinary_start() {
        for text in [
            "",
            "1",
            "graphics-lost",
            "graphics-lost draw=card",
            "graphics-lost draw=card play=yes",
            "graphics-lost draw=paper play=yes sleep=off",
            "graphics-lost draw=card play=maybe sleep=off",
            "graphics-lost draw=card play=yes sleep=-3",
            "graphics-lost draw=card play=yes sleep=off more",
            "sleep draw=card play=yes sleep=off",
        ] {
            assert_eq!(Restart::parse(text), None, "{text}");
        }
    }

    #[test]
    fn music_goes_on_only_if_it_played() {
        let after = |playing, sleep| {
            let was = Playing { playing, sleep };
            let draw = Draw::Card;
            format!("{:?}", Restart { draw, was }.commands())
        };
        assert_eq!(after(false, SleepTimerState::Off), "[]");
        assert_eq!(after(true, SleepTimerState::Off), "[Play]");
        assert_eq!(
            after(true, SleepTimerState::EndOfTrack),
            "[Play, SleepTimer(EndOfTrack)]"
        );
        let half_an_hour = SleepTimerState::Countdown {
            remaining_minutes: 30,
        };
        assert_eq!(after(true, half_an_hour), "[Play, SleepTimer(Minutes(30))]");
    }

    fn work(playing: Playing, save: impl FnOnce() + Send + 'static) -> Work {
        Work {
            look: Box::new(move || playing),
            save: Box::new(save),
        }
    }

    #[test]
    fn the_saving_is_done_before_the_next_start() {
        let saved = Arc::new(AtomicBool::new(false));
        let theirs = saved.clone();
        let played = Playing {
            playing: true,
            ..NOTHING
        };
        let was = save_within(
            LONG,
            &Ending::default(),
            work(played, move || {
                std::thread::sleep(Duration::from_millis(50));
                theirs.store(true, Ordering::SeqCst);
            }),
        );
        assert_eq!(was, Some(played));
        assert!(saved.load(Ordering::SeqCst));
    }

    /// The thread that lost the device may hold a lock the saving needs.
    #[test]
    fn a_saving_that_cannot_end_is_not_waited_for_for_ever() {
        let lock = Arc::new(Mutex::new(()));
        let held = lock.lock().unwrap();
        let theirs = lock.clone();
        let was = save_within(
            Duration::from_millis(100),
            &Ending::default(),
            work(NOTHING, move || {
                drop(theirs.lock().unwrap_or_else(PoisonError::into_inner));
            }),
        );
        assert_eq!(was, Some(NOTHING));
        drop(held);
    }

    #[test]
    fn a_program_that_is_ending_does_not_start_again() {
        // The end is done already.
        let ending = Ending::default();
        ending.once(|| {});
        let never = || work(NOTHING, || panic!("saved a second time"));
        assert_eq!(save_within(LONG, &ending, never()), None);

        // It is under way on another thread.
        let ending = Ending::default();
        let theirs = ending.clone();
        let (begun, has_begun) = mpsc::channel();
        let other = std::thread::spawn(move || {
            theirs.once(|| {
                begun.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(50));
            });
        });
        has_begun.recv().unwrap();
        assert_eq!(save_within(LONG, &ending, never()), None);
        other.join().unwrap();
    }

    /// A signal or the desktop's Quit only reaches the window, which hears nothing any more.
    #[test]
    fn a_program_told_to_end_saves_and_does_not_start_again() {
        for before in [true, false] {
            let ending = Ending::default();
            let saved = Arc::new(AtomicBool::new(false));
            let (theirs, sets) = (ending.clone(), saved.clone());
            if before {
                ending.leave();
            }
            let was = save_within(
                LONG,
                &ending,
                work(NOTHING, move || {
                    if !before {
                        theirs.leave();
                    }
                    sets.store(true, Ordering::SeqCst);
                }),
            );
            assert_eq!(was, None, "told before the saving: {before}");
            assert!(saved.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn a_window_that_hears_the_quit_still_saves() {
        let ending = Ending::default();
        ending.leave();
        let mut saved = 0;
        ending.once(|| saved += 1);
        ending.once(|| saved += 1);
        assert_eq!(saved, 1);
    }

    /// Windows waits for the end of the session until the saving another thread began is done.
    #[test]
    fn a_second_end_waits_for_the_first() {
        let ending = Ending::default();
        let theirs = ending.clone();
        let done = Arc::new(AtomicBool::new(false));
        let sets = done.clone();
        let (begun, has_begun) = mpsc::channel();
        let first = std::thread::spawn(move || {
            theirs.once(|| {
                begun.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(50));
                sets.store(true, Ordering::SeqCst);
            });
        });
        has_begun.recv().unwrap();
        assert!(!ending.for_good());
        ending.once(|| panic!("saved a second time"));
        assert!(done.load(Ordering::SeqCst));
        assert!(ending.for_good());
        first.join().unwrap();
    }
}
