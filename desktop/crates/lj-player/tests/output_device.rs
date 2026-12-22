// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The choice of sound device through the player, and the output level kept per output as the
//! phone keeps it (`EqualizerPreampRoutes`, `PreampRouteTable`). The devices are the test's own:
//! an output that chooses among a list the test holds, rendering only when the test asks. No
//! sound device of this computer is opened or listed.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use lj_audio::{OutputChoice, OutputDevice, OutputDeviceId, OutputKind, OutputSelection};
use lj_core::{AudioOutput, OutputEvent, PcmFormat, RenderCallback, Result};
use lj_player::{Command, PlayerConfig, PlayerState};

/// The devices connected now, the test's to change.
#[derive(Clone, Default)]
struct Room(Arc<Mutex<Vec<OutputDevice>>>);

impl Room {
    fn set(&self, devices: &[&OutputDevice]) {
        *self.0.lock().unwrap() = devices.iter().map(|d| (*d).clone()).collect();
    }
}

/// The test's device, opened where the selection says, as the sound device's output opens one:
/// the chosen device when it is connected, the default otherwise, and asked to open again
/// ([`OutputEvent::Reopen`]) when the choice changes.
struct ChoosingOutput {
    inner: ManualOutput,
    selection: OutputSelection,
    room: Room,
    opened: bool,
}

impl AudioOutput for ChoosingOutput {
    fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        let format = self.inner.open(preferred)?;
        let devices = self.room.0.lock().unwrap().clone();
        let default = devices.iter().find(|d| d.is_default).cloned();
        self.selection
            .open_with(|id| devices.iter().find(|d| &d.id == id).cloned(), default);
        self.opened = true;
        Ok(format)
    }
    fn start(&mut self, render: RenderCallback) -> Result<()> {
        self.inner.start(render)
    }
    fn set_paused(&mut self, paused: bool) {
        self.inner.set_paused(paused)
    }
    fn stop(&mut self) {
        self.inner.stop()
    }
    fn poll_event(&mut self) -> Option<OutputEvent> {
        if let Some(event) = self.inner.poll_event() {
            return Some(event);
        }
        (self.opened && self.selection.take_choice_change()).then_some(OutputEvent::Reopen)
    }
    fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat> {
        self.inner.device_format(preferred)
    }
}

fn device(id: &str, name: &str, kind: OutputKind, is_default: bool) -> OutputDevice {
    OutputDevice {
        id: OutputDeviceId::parse(id).unwrap(),
        name: name.into(),
        kind,
        is_default,
    }
}

fn speakers() -> OutputDevice {
    device(
        "coreaudio:BuiltInSpeakerDevice",
        "MacBook Pro Speakers",
        OutputKind::Speaker,
        true,
    )
}

fn dac() -> OutputDevice {
    device("coreaudio:DAC-1", "DacMagic", OutputKind::Usb, false)
}

fn second_dac() -> OutputDevice {
    device("coreaudio:DAC-2", "Dongle", OutputKind::Usb, false)
}

fn bluetooth() -> OutputDevice {
    device("coreaudio:BT", "WH-1000XM6", OutputKind::Bluetooth, false)
}

fn choose(d: &OutputDevice) -> Command {
    Command::SetOutputDevice(OutputChoice::Device(d.id.clone()))
}

/// A player over the test's devices; the room starts with the speakers alone.
fn rig(config: PlayerConfig) -> (Rig, Room, OutputSelection) {
    let room = Room::default();
    room.set(&[&speakers()]);
    let selection = OutputSelection::default();
    let (r, s) = (room.clone(), selection.clone());
    let mut rig = Rig::with_output(
        config,
        PcmFormat {
            sample_rate: RATE,
            channels: 2,
        },
        Arc::new(lj_audio::AppDecoders),
        move |device| {
            Box::new(ChoosingOutput {
                inner: ManualOutput(device),
                selection: s,
                room: r,
                opened: false,
            })
        },
    );
    rig.core.set_output_selection(selection.clone());
    (rig, room, selection)
}

/// The equalizer on (the output level is applied by it), as the app plays.
fn with_level(data: Option<std::path::PathBuf>) -> PlayerConfig {
    PlayerConfig {
        equalizer: true,
        ..config(data)
    }
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

/// One track of a steady level, long enough for every test here.
fn steady_track(dir: &std::path::Path) -> lj_player::TrackDescriptor {
    let path = dir.join("steady.wav");
    write_wav(&path, RATE, &level(16_384, 30.0, RATE));
    track(&path, "steady", 30_000)
}

fn level_now(rig: &mut Rig) -> f32 {
    rig.out.clear();
    rig.run_ms(400);
    *levels(&rig.out, 1024).last().unwrap()
}

#[test]
fn the_choice_starts_at_the_system_default_and_is_kept_across_a_restart() {
    let dir = temp_dir("output-choice");
    let (mut r, _, selection) = rig(config(Some(dir.clone())));
    let s = state(&mut r);
    assert_eq!(s.output_choice, OutputChoice::SystemDefault);
    assert!(!s.output_fell_back);
    assert_eq!(s.output_device, None, "nothing opened yet");
    r.send(choose(&dac()));
    assert_eq!(state(&mut r).output_choice, OutputChoice::Device(dac().id));
    assert_eq!(selection.choice(), OutputChoice::Device(dac().id));
    drop(r);

    // A new start gives the saved choice to the output before it opens.
    let (mut r, _, selection) = rig(config(Some(dir.clone())));
    assert_eq!(state(&mut r).output_choice, OutputChoice::Device(dac().id));
    assert_eq!(selection.choice(), OutputChoice::Device(dac().id));
    r.send(Command::SetOutputDevice(OutputChoice::SystemDefault));
    drop(r);
    let (mut r, _, _) = rig(config(Some(dir.clone())));
    assert_eq!(state(&mut r).output_choice, OutputChoice::SystemDefault);
    drop(r);

    // A file from before the choice existed, or one holding no id: the system default.
    let saved = dir.join(lj_player::persist::FILE_NAME);
    for text in [
        r#"{"version":1,"crossfade_seconds":4}"#,
        r#"{"version":1,"output_device":"not an id"}"#,
    ] {
        std::fs::write(&saved, text).unwrap();
        let (mut r, _, selection) = rig(config(Some(dir.clone())));
        assert_eq!(state(&mut r).output_choice, OutputChoice::SystemDefault);
        assert_eq!(selection.choice(), OutputChoice::SystemDefault);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Reopen` opens the device again where the music was, playing on, and is no error.
#[test]
fn a_reopen_keeps_the_place_and_shows_no_error() {
    let dir = temp_dir("output-reopen");
    let (mut r, room, _) = rig(config(None));
    r.send(Command::PlayTracks {
        tracks: vec![steady_track(&dir)],
        index: 0,
    });
    r.run_ms(1_500);
    let before = state(&mut r);
    assert!(before.playing);
    assert_eq!(before.output_device, Some(speakers()));
    let opened = r.device.opened.lock().unwrap().len();

    r.device
        .events
        .lock()
        .unwrap()
        .push_back(OutputEvent::Reopen);
    r.core.tick();
    let after = state(&mut r);
    assert_eq!(r.device.opened.lock().unwrap().len(), opened + 1);
    assert!(after.playing);
    assert_eq!(after.last_error, None);
    assert!(
        (after.position_ms - before.position_ms).abs() <= 80,
        "{} → {}",
        before.position_ms,
        after.position_ms
    );
    assert_eq!(level_now(&mut r), 0.5);

    // Choosing a device that is connected: opened there, the place kept, no error.
    room.set(&[&speakers(), &dac()]);
    let place = state(&mut r).position_ms;
    r.send(choose(&dac()));
    let s = state(&mut r);
    assert_eq!(r.device.opened.lock().unwrap().len(), opened + 2);
    assert_eq!(s.output_device, Some(dac()));
    assert!(!s.output_fell_back && s.playing && s.last_error.is_none());
    assert!((s.position_ms - place).abs() <= 80);

    // Choosing one that is not connected: the default plays and says so, still no error.
    r.send(choose(&bluetooth()));
    let s = state(&mut r);
    assert_eq!(s.output_choice, OutputChoice::Device(bluetooth().id));
    assert_eq!(s.output_device, Some(speakers()));
    assert!(s.output_fell_back && s.playing && s.last_error.is_none());
    assert_eq!(level_now(&mut r), 0.5);

    // Back to the system default: no fallback any more.
    r.send(Command::SetOutputDevice(OutputChoice::SystemDefault));
    let s = state(&mut r);
    assert!(!s.output_fell_back);
    assert_eq!(s.output_device, Some(speakers()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The slider's level belongs to the output that plays, as on the phone: each output keeps its
/// own, a level set while one output plays never lands on the next, a USB DAC met for the first
/// time starts at the lowest level set by hand for headphones, and every level comes back after a
/// restart.
#[test]
fn the_output_level_follows_the_device_that_plays() {
    let dir = temp_dir("output-level");
    let data = dir.join("data");
    let tracks = vec![steady_track(&dir)];
    {
        let (mut r, room, _) = rig(with_level(Some(data.clone())));
        room.set(&[&speakers(), &dac(), &second_dac()]);
        r.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: 0,
        });
        r.run_ms(300);
        let s = state(&mut r);
        assert_eq!(s.output_route, "speaker");
        assert_eq!(s.equalizer.preamp, 0);

        // −6 dB on the speakers.
        r.send(Command::SetOutputLevel {
            millibels: -600,
            route: Some("speaker".into()),
        });
        assert_eq!(state(&mut r).equalizer.preamp, -600);
        assert_eq!(level_now(&mut r), 0.25);

        // The DAC, met for the first time: no headphone level set by hand yet, so 0 dB.
        r.send(choose(&dac()));
        let s = state(&mut r);
        assert_eq!(s.output_route, "usb:dacmagic");
        assert_eq!(s.equalizer.preamp, 0);
        assert_eq!(level_now(&mut r), 0.5);
        // A level asked for the speakers arrives after the switch: dropped.
        r.send(Command::SetOutputLevel {
            millibels: -300,
            route: Some("speaker".into()),
        });
        assert_eq!(state(&mut r).equalizer.preamp, 0);
        r.send(Command::SetOutputLevel {
            millibels: -1200,
            route: Some("usb:dacmagic".into()),
        });
        assert_eq!(state(&mut r).equalizer.preamp, -1200);
        // The curve changes without touching the level.
        let mut curve = state(&mut r).equalizer;
        curve.levels[0] = 300;
        curve.preamp = 0;
        r.send(Command::SetEqualizerCurve(curve));
        let s = state(&mut r);
        assert_eq!(s.equalizer.levels[0], 300);
        assert_eq!(s.equalizer.preamp, -1200);

        // Back on the speakers: their own level.
        r.send(Command::SetOutputDevice(OutputChoice::SystemDefault));
        let s = state(&mut r);
        assert_eq!(s.output_route, "speaker");
        assert_eq!(s.equalizer.preamp, -600);

        // A second USB DAC, never met: starts at the lowest level set by hand for a USB DAC or
        // wired headphones (the same IEMs on another dongle must not start 12 dB louder).
        r.send(choose(&second_dac()));
        let s = state(&mut r);
        assert_eq!(s.output_route, "usb:dongle");
        assert_eq!(s.equalizer.preamp, -1200);

        // Bluetooth starts at its own level, 0 dB.
        room.set(&[&speakers(), &bluetooth()]);
        r.send(choose(&bluetooth()));
        let s = state(&mut r);
        assert_eq!(s.output_route, "bluetooth:wh-1000xm6");
        assert_eq!(s.equalizer.preamp, 0);
        r.send(Command::Pause);
        r.run_ms(600);
        r.send(Command::Shutdown);
    }
    // After a restart: the level of the output that plays is back when it opens again.
    let (mut r, room, _) = rig(with_level(Some(data.clone())));
    room.set(&[&speakers(), &dac(), &bluetooth()]);
    r.send(choose(&dac()));
    r.send(Command::Play);
    r.run_ms(200);
    let s = state(&mut r);
    assert_eq!(s.output_route, "usb:dacmagic");
    assert_eq!(s.equalizer.preamp, -1200);
    r.send(Command::SetOutputDevice(OutputChoice::SystemDefault));
    assert_eq!(state(&mut r).equalizer.preamp, -600);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file from before the level was kept per output holds one level. It is taken as the phone
/// takes a level set before any output could be named: it stays until a device opens, the
/// speakers start at 0 dB, and the first other output met takes it as its own.
#[test]
fn the_one_level_of_an_older_file_goes_to_the_first_output_that_is_not_the_speakers() {
    let dir = temp_dir("output-level-old");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let path = dir.join("steady.wav");
    write_wav(&path, RATE, &level(16_384, 30.0, RATE));
    let saved = format!(
        r#"{{"version":1,"queue":[{{"id":"id:steady","path":{:?},"title":"steady","duration_ms":30000}}],
        "index":0,"equalizer":{{"enabled":false,"levels":[0,0,0,0,0,0,0,0,0,0],"bass":0,"preamp":-900}}}}"#,
        path.to_string_lossy()
    );
    std::fs::write(data.join(lj_player::persist::FILE_NAME), saved).unwrap();

    let (mut r, room, _) = rig(with_level(Some(data.clone())));
    room.set(&[&speakers(), &dac()]);
    let s = state(&mut r);
    assert_eq!(s.output_route, "default");
    assert_eq!(s.equalizer.preamp, -900, "unchanged until a device opens");
    // The speakers: 0 dB, as the phone starts the speaker.
    r.send(Command::Play);
    r.run_ms(200);
    let s = state(&mut r);
    assert_eq!(s.output_route, "speaker");
    assert_eq!(s.equalizer.preamp, 0);
    // The DAC: the old level, as its own.
    r.send(choose(&dac()));
    assert_eq!(state(&mut r).equalizer.preamp, -900);
    r.send(Command::SetOutputDevice(OutputChoice::SystemDefault));
    assert_eq!(state(&mut r).equalizer.preamp, 0);
    r.send(choose(&dac()));
    assert_eq!(state(&mut r).equalizer.preamp, -900);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A backup's levels: each output takes the lower of the two, the one in use at once, and none is
/// ever raised.
#[test]
fn a_restored_backup_only_lowers_the_output_levels() {
    let dir = temp_dir("output-restore");
    let (mut r, room, _) = rig(with_level(Some(dir.clone())));
    r.send(Command::PlayTracks {
        tracks: vec![steady_track(&dir)],
        index: 0,
    });
    r.run_ms(500);
    r.send(Command::SetOutputLevel {
        millibels: -600,
        route: None,
    });
    let levels = |r: &mut Rig| {
        let s = state(r);
        lj_player::levels::for_backup(s.output_levels.as_deref())
    };
    let speaker = "737065616b6572";
    assert_eq!(levels(&mut r), Some(format!("{speaker}:-600")));

    // "usb:dacmagic", which this computer has not met, and a louder speaker.
    let dac_key = "7573623a6461636d61676963";
    let backup = format!("{dac_key}:-1800,{speaker}:-100");
    let before = state(&mut r).output_levels;
    assert!(!lj_player::levels::holds(before.as_deref(), &backup));
    r.send(Command::RestoreOutputLevels(backup.clone()));
    let s = state(&mut r);
    assert_eq!(s.equalizer.preamp, -600, "never louder");
    assert!(lj_player::levels::holds(
        s.output_levels.as_deref(),
        &backup
    ));
    assert_eq!(
        levels(&mut r),
        Some(format!("{dac_key}:-1800,{speaker}:-600"))
    );

    // A lower one is taken by the output in use at once.
    r.send(Command::RestoreOutputLevels(format!("{speaker}:-1200")));
    assert_eq!(state(&mut r).equalizer.preamp, -1200);

    // The other output plays at the backup's level the first time it is met.
    room.set(&[&speakers(), &dac()]);
    r.send(choose(&dac()));
    let s = state(&mut r);
    assert_eq!(s.output_device, Some(dac()));
    assert_eq!(s.equalizer.preamp, -1800);
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}
