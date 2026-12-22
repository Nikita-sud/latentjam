// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whether the headphones were pulled out: the music must then stop, not go on aloud through the
//! speakers (the phone pauses for the same reason, `setHandleAudioBecomingNoisy`).
//!
//! A sound device can stop being the one that plays in two ways. The system's default moves
//! elsewhere while the old device is still there (headphones were plugged in, another output was
//! picked): the music goes on. Or the device itself is gone: that is pulling out, for every kind
//! of device but the computer's own speakers.

use std::time::{Duration, Instant};

use crate::output_device::{OutputDevice, OutputDeviceId, OutputKind};

/// How long after the music moved off a device its disappearance still counts. A system may say
/// that the default moved before it takes the device off the list; both come from one pull, so
/// they are a moment apart. Longer would pause for a device switched off some time after the
/// listener moved the music away from it.
const ONE_PULL: Duration = Duration::from_secs(2);

/// The device the music plays through, and the one it just left.
#[derive(Default)]
pub(crate) struct Presence {
    on: Option<OutputDevice>,
    left: Option<(OutputDevice, Instant)>,
}

impl Presence {
    /// The music plays through `device` from now on.
    pub(crate) fn plays_on(&mut self, device: Option<OutputDevice>, now: Instant) {
        let same = match (&self.on, &device) {
            (Some(a), Some(b)) => a.id == b.id,
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.left = self.on.take().map(|d| (d, now));
        }
        self.on = device;
    }

    /// Whether the device was pulled out; answers true once for each pull. `kind_now` looks for
    /// a device among those there are: ask only after the system said something changed.
    pub(crate) fn pulled_out(
        &mut self,
        now: Instant,
        kind_now: impl Fn(&OutputDeviceId) -> Option<OutputKind>,
    ) -> bool {
        let gone = |d: &OutputDevice| {
            d.kind != OutputKind::Speaker
                && match kind_now(&d.id) {
                    None => true,
                    // One device for the jack and the speakers (older Macs): it stays, and says
                    // what it plays through now.
                    Some(kind) => d.kind == OutputKind::Wired && kind == OutputKind::Speaker,
                }
        };
        self.left
            .take_if(|(_, at)| now.duration_since(*at) > ONE_PULL);
        let pulled =
            self.on.as_ref().is_some_and(gone) || self.left.as_ref().is_some_and(|(d, _)| gone(d));
        if pulled {
            *self = Presence::default();
        }
        pulled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, kind: OutputKind) -> OutputDevice {
        OutputDevice {
            id: OutputDeviceId::parse(&format!("test:{id}")).unwrap(),
            name: id.to_string(),
            kind,
            is_default: true,
        }
    }

    /// The devices there are, as `kind_now` reads them.
    fn there<'a>(
        devices: &'a [OutputDevice],
    ) -> impl Fn(&OutputDeviceId) -> Option<OutputKind> + 'a {
        |id| devices.iter().find(|d| &d.id == id).map(|d| d.kind)
    }

    fn speakers() -> OutputDevice {
        device("speakers", OutputKind::Speaker)
    }

    #[test]
    fn a_device_pulled_out_is_told_once() {
        for kind in [
            OutputKind::Wired,
            OutputKind::Usb,
            OutputKind::Bluetooth,
            OutputKind::Other,
        ] {
            let now = Instant::now();
            let mut p = Presence::default();
            p.plays_on(Some(device("out", kind)), now);
            assert!(!p.pulled_out(now, there(&[speakers(), device("out", kind)])));
            assert!(p.pulled_out(now, there(&[speakers()])), "{kind:?}");
            assert!(!p.pulled_out(now, there(&[speakers()])));
            p.plays_on(Some(speakers()), now);
            assert!(!p.pulled_out(now, there(&[speakers()])));
        }
    }

    #[test]
    fn plugging_in_or_picking_another_output_is_no_pull() {
        let now = Instant::now();
        let phones = device("phones", OutputKind::Bluetooth);
        let both = [speakers(), phones.clone()];
        let mut p = Presence::default();
        p.plays_on(Some(speakers()), now);
        p.plays_on(Some(phones.clone()), now);
        assert!(!p.pulled_out(now, there(&both)));
        // Drivers that take the speakers off the list while something is in the jack.
        assert!(!p.pulled_out(now, there(&[phones])));
        p.plays_on(Some(speakers()), now);
        assert!(!p.pulled_out(now, there(&both)));
    }

    #[test]
    fn a_default_that_moves_before_the_device_goes_is_the_same_pull() {
        let now = Instant::now();
        let phones = device("phones", OutputKind::Usb);
        let both = [speakers(), phones.clone()];
        let moved = || {
            let mut p = Presence::default();
            p.plays_on(Some(phones.clone()), now);
            p.plays_on(Some(speakers()), now);
            assert!(!p.pulled_out(now, there(&both)));
            p
        };
        let soon = now + Duration::from_millis(300);
        assert!(moved().pulled_out(soon, there(&[speakers()])));
        // Switched off long after the music was moved off it: not our business.
        let later = now + Duration::from_secs(10);
        assert!(!moved().pulled_out(later, there(&[speakers()])));
    }

    #[test]
    fn a_jack_that_is_one_device_with_the_speakers() {
        let now = Instant::now();
        let mut p = Presence::default();
        p.plays_on(Some(device("built-in", OutputKind::Wired)), now);
        assert!(!p.pulled_out(now, there(&[device("built-in", OutputKind::Wired)])));
        assert!(p.pulled_out(now, there(&[device("built-in", OutputKind::Speaker)])));
    }
}
