// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the whole process costs while the player plays a real file, is paused, or has nothing to
//! do: the player's own thread, the app's decoders, the session and its renderer, in real time
//! into the output without a device. Nothing is audible, and it refuses to start unless
//! `LATENTJAM_AUDIO_OUTPUT` is `null`.
//!
//! ```text
//! LATENTJAM_AUDIO_OUTPUT=null cargo run --release -p lj-player --example player_cpu -- \
//!     <play|library|equalizer|crossfade|paused|stopped|ended|empty> <seconds> <file> [mac]
//! ```
//!
//! `library` plays the file as the first of a queue of 10,000 rows, the longest that is saved.
//!
//! The output takes any rate, so a file plays at its own, in blocks of 1024 frames. With `mac` it
//! behaves as a Mac's sound device mostly does: 48 kHz whatever the file, 512 frames at a time.
//! The file must be longer than the seconds measured and those before them.
//!
//! To compare two commits, build each into a target directory of its own: cargo names the
//! workspace's crates by their path inside it, so in a shared one a checkout with older files is
//! taken for up to date and gets the other's crates.

#[cfg(unix)]
fn main() {
    unix::main()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("player_cpu reads getrusage: Unix only");
}

#[cfg(unix)]
mod unix {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use lj_audio::{AppDecoders, NullOutput, OUTPUT_ENV};
    use lj_core::{AudioOutput, OutputEvent, PcmFormat, RenderCallback, Result};
    use lj_dsp::EqSettings;
    use lj_player::{Command, Player, PlayerConfig, PlayerCore, TrackDescriptor, TrackId};

    /// Playing, before the measured time begins: the file is open and its two seconds ahead full.
    const SETTLE: Duration = Duration::from_secs(3);
    const CROSSFADE_S: i32 = 12;
    const LIBRARY_ROWS: usize = 10_000;

    /// Frames played and whether any of them sounded.
    #[derive(Default)]
    struct Heard {
        frames: AtomicU64,
        sound: AtomicBool,
    }

    /// The null output, counted, as itself or in the manner of a Mac's device.
    struct Output {
        null: NullOutput,
        mac: bool,
        channels: usize,
        heard: Arc<Heard>,
    }

    impl AudioOutput for Output {
        fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
            let mut format = preferred;
            if self.mac {
                // Its blocks are 1024 frames: of one channel at twice the rate they last as long
                // as 512 frames of two channels, and hold as many samples.
                format.sample_rate = 48_000;
                format.channels = 2;
                self.null.open(PcmFormat {
                    sample_rate: format.sample_rate * 2,
                    channels: 1,
                })?;
            } else {
                format = self.null.open(preferred)?;
            }
            self.channels = usize::from(format.channels);
            Ok(format)
        }
        fn start(&mut self, mut render: RenderCallback) -> Result<()> {
            let (heard, channels) = (self.heard.clone(), self.channels);
            self.null.start(Box::new(move |out: &mut [f32]| {
                render(out);
                let frames = (out.len() / channels) as u64;
                heard.frames.fetch_add(frames, Ordering::Relaxed);
                if out[0] != 0.0 {
                    heard.sound.store(true, Ordering::Relaxed);
                }
            }))
        }
        fn set_paused(&mut self, paused: bool) {
            self.null.set_paused(paused)
        }
        fn stop(&mut self) {
            self.null.stop()
        }
        fn poll_event(&mut self) -> Option<OutputEvent> {
            None
        }
        fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
            Ok(preferred)
        }
    }

    /// What the process has used so far.
    #[derive(Clone, Copy)]
    struct Usage {
        user_us: f64,
        system_us: f64,
        /// Context switches. macOS counts nearly all of them as involuntary, sleeps too.
        voluntary: libc::c_long,
        involuntary: libc::c_long,
        /// Instructions and cycles (macOS; 0 elsewhere): unlike time, the first do not depend on
        /// the core and its clock.
        instructions: u64,
        cycles: u64,
        /// Bytes written to files (macOS; 0 elsewhere).
        written: u64,
    }

    fn usage() -> Usage {
        // SAFETY: getrusage fills the struct it is given; all zeroes is a valid one.
        let used = unsafe {
            let mut used: libc::rusage = std::mem::zeroed();
            assert_eq!(libc::getrusage(libc::RUSAGE_SELF, &mut used), 0);
            used
        };
        let us = |t: libc::timeval| t.tv_sec as f64 * 1e6 + t.tv_usec as f64;
        let (instructions, cycles, written) = counters();
        Usage {
            user_us: us(used.ru_utime),
            system_us: us(used.ru_stime),
            voluntary: used.ru_nvcsw,
            involuntary: used.ru_nivcsw,
            instructions,
            cycles,
            written,
        }
    }

    #[cfg(target_os = "macos")]
    fn counters() -> (u64, u64, u64) {
        // SAFETY: the buffer is the struct of the flavour asked for; all zeroes is a valid one.
        unsafe {
            let mut info: libc::rusage_info_v4 = std::mem::zeroed();
            let to = std::ptr::from_mut(&mut info).cast();
            let pid = std::process::id() as libc::c_int;
            assert_eq!(libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, to), 0);
            (info.ri_instructions, info.ri_cycles, info.ri_logical_writes)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn counters() -> (u64, u64, u64) {
        (0, 0, 0)
    }

    fn track(path: &str, id: &str) -> TrackDescriptor {
        TrackDescriptor {
            title: Some(id.into()),
            audio_uri: Some(path.into()),
            ..TrackDescriptor::new(TrackId(id.into()))
        }
    }

    fn fail(why: &str) -> ! {
        eprintln!("player_cpu: {why}");
        std::process::exit(2)
    }

    pub fn main() {
        if std::env::var_os(OUTPUT_ENV).is_none_or(|v| v != "null") {
            fail(&format!("set {OUTPUT_ENV}=null: it must not be heard"));
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (what, seconds, file, mac) = match &args[..] {
            [what, seconds, file] => (what.as_str(), seconds, file, false),
            [what, seconds, file, mac] if mac == "mac" => (what.as_str(), seconds, file, true),
            _ => fail("<what> <seconds> <file> [mac]"),
        };
        let seconds: u64 = seconds
            .parse()
            .unwrap_or_else(|_| fail("seconds: a number"));

        let data_dir = std::env::temp_dir().join(format!("lj-player-cpu-{}", std::process::id()));
        std::fs::create_dir_all(&data_dir).expect("a folder for the history");
        let heard = Arc::new(Heard::default());
        let output = Output {
            null: NullOutput::new(None),
            mac,
            channels: 2,
            heard: heard.clone(),
        };
        let config = PlayerConfig {
            data_dir: Some(data_dir.clone()),
            ..PlayerConfig::default()
        };
        let player = Player::start(PlayerCore::new(
            config,
            Arc::new(AppDecoders),
            Box::new(output),
        ));

        if what == "equalizer" {
            player.send(Command::SetEqualizer(EqSettings {
                enabled: true,
                levels: [700, 600, 450, 250, -150, 500, -350, 450, 600, 700],
                bass: 730,
                preamp: -600,
            }));
        }
        if what == "crossfade" {
            player.send(Command::SetCrossfadeSeconds(CROSSFADE_S));
        }
        if what != "empty" {
            let mut tracks = vec![track(file, "first")];
            if what == "crossfade" {
                tracks.push(track(file, "second"));
            }
            if what == "library" {
                tracks.extend((1..LIBRARY_ROWS).map(|i| track(file, &format!("track number {i}"))));
            }
            player.send(Command::PlayTracks { tracks, index: 0 });
        }
        std::thread::sleep(SETTLE);
        let duration_ms = player.state().duration_ms;
        match what {
            "play" | "library" | "equalizer" | "empty" => {}
            "crossfade" => {
                if seconds + 1 > CROSSFADE_S as u64 {
                    fail("the crossfade is shorter than that");
                }
                player.send(Command::SeekTo(
                    duration_ms - i64::from(CROSSFADE_S) * 1000 - 2_000,
                ));
                std::thread::sleep(Duration::from_millis(2_500));
            }
            "paused" => player.send(Command::Pause),
            "stopped" => player.send(Command::Stop),
            "ended" => player.send(Command::SeekTo(duration_ms - 1_000)),
            _ => fail("play, library, equalizer, crossfade, paused, stopped, ended or empty"),
        }
        if matches!(what, "paused" | "stopped" | "ended") {
            // The fade out, the half second of quiet before the output sleeps, and a pause
            // settling in the history.
            std::thread::sleep(SETTLE);
        }

        heard.sound.store(false, Ordering::Relaxed);
        let frames = heard.frames.load(Ordering::Relaxed);
        let (from, started) = (usage(), Instant::now());
        std::thread::sleep(Duration::from_secs(seconds));
        let (to, wall) = (usage(), started.elapsed().as_secs_f64());
        let frames = heard.frames.load(Ordering::Relaxed) - frames;
        let state = player.state();

        let user = (to.user_us - from.user_us) / 1e6;
        let system = (to.system_us - from.system_us) / 1e6;
        println!(
            "{what} cpu={:.3}% user_ms={:.2} system_ms={:.2} voluntary={} involuntary={} \
             minstr_per_s={:.3} mcycles_per_s={:.3} written_kb={:.1} frames_per_s={:.0} sound={} playing={} \
             at_ms={} error={:?}",
            (user + system) / wall * 100.0,
            user * 1000.0,
            system * 1000.0,
            to.voluntary - from.voluntary,
            to.involuntary - from.involuntary,
            (to.instructions - from.instructions) as f64 / wall / 1e6,
            (to.cycles - from.cycles) as f64 / wall / 1e6,
            (to.written - from.written) as f64 / 1e3,
            frames as f64 / wall,
            heard.sound.load(Ordering::Relaxed),
            state.playing,
            state.position_ms,
            state.last_error,
        );
        player.shutdown();
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
