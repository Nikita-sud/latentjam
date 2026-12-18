// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The sound devices the player can be told to use: their stable ids, the names shown for them,
//! the kind of output each one is (for the output level kept per output), and the choice the user
//! made, with what happens when the chosen device is not there.
//!
//! The id is cpal's own [`cpal::DeviceId`] written as text, `<host>:<device>`:
//!
//! * macOS: `coreaudio:<UID>`, the device's `kAudioDevicePropertyDeviceUID`. Core Audio keeps it
//!   across restarts and across unplugging and plugging in again (built-in devices, USB devices by
//!   vendor, product and, where the device has one, serial number; Bluetooth by address).
//! * Windows: `wasapi:{0.0.0.00000000}.{GUID}`, the endpoint id of `IMMDevice::GetId`. Windows
//!   keeps it for the same device on the same port; the same USB device on another port can get a
//!   new endpoint, and so a new id.
//! * Linux: `alsa:plughw:CARD=<card id>,DEV=<n>`, the ALSA name of the device through the card's
//!   id string (as `/proc/asound/cards` shows it), not its number, which can change on replug or
//!   at boot. Two cards of the same model get `Device` and `Device_1` in the order they appear.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use cpal::{DeviceType, InterfaceType};
use lj_core::{Error, Result};

/// What [`OutputChoice::to_stored`] writes for the system default; never a device id, which always
/// holds a `:`.
pub const SYSTEM_DEFAULT_STORED: &str = "default";

/// A device's stable id, as text that can be stored and given back.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OutputDeviceId(String);

impl OutputDeviceId {
    /// Reads a stored id: `<host>:<device>`, the host a lowercase word. An id stored on another
    /// system reads, and is then simply never found.
    pub fn parse(text: &str) -> Option<OutputDeviceId> {
        let (host, device) = text.split_once(':')?;
        let host_ok = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        (host_ok && !device.is_empty()).then(|| OutputDeviceId(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The sound system part: `coreaudio`, `wasapi` or `alsa`.
    pub fn host(&self) -> &str {
        self.0.split_once(':').map_or("", |(host, _)| host)
    }

    pub(crate) fn from_cpal(id: &cpal::DeviceId) -> OutputDeviceId {
        OutputDeviceId(id.to_string())
    }

    /// cpal's id, or `None` when the host is not one of this build's (an id from another system).
    pub(crate) fn to_cpal(&self) -> Option<cpal::DeviceId> {
        self.0.parse().ok()
    }
}

impl std::fmt::Display for OutputDeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where the user wants the music to go.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum OutputChoice {
    /// Whatever the system's default output is, also after it changes there.
    #[default]
    SystemDefault,
    /// This device whenever it is there; the system default while it is not.
    Device(OutputDeviceId),
}

impl OutputChoice {
    /// Reads the stored setting. Nothing stored, [`SYSTEM_DEFAULT_STORED`] or text that is no id
    /// all mean the system default.
    pub fn from_stored(stored: Option<&str>) -> OutputChoice {
        match stored.and_then(OutputDeviceId::parse) {
            Some(id) => OutputChoice::Device(id),
            None => OutputChoice::SystemDefault,
        }
    }

    pub fn to_stored(&self) -> String {
        match self {
            OutputChoice::SystemDefault => SYSTEM_DEFAULT_STORED.to_string(),
            OutputChoice::Device(id) => id.as_str().to_string(),
        }
    }

    pub fn device(&self) -> Option<&OutputDeviceId> {
        match self {
            OutputChoice::SystemDefault => None,
            OutputChoice::Device(id) => Some(id),
        }
    }
}

/// The kind of output, for the output level kept per output. The same five kinds as the phone's
/// `EqualizerOutputKind`, with the same names, so the player can build the phone's route key:
/// `EqualizerPreampRoutes::key_for(Some(kind), Some(&device.name))`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputKind {
    /// The computer's own speakers.
    Speaker,
    /// Headphones on the computer's own jack.
    Wired,
    Usb,
    Bluetooth,
    /// Everything else: HDMI, DisplayPort, S/PDIF, network, virtual, aggregate, PCI cards, and
    /// what the system does not say.
    Other,
}

impl OutputKind {
    pub const ALL: [OutputKind; 5] = [
        OutputKind::Speaker,
        OutputKind::Wired,
        OutputKind::Usb,
        OutputKind::Bluetooth,
        OutputKind::Other,
    ];

    /// The name of the phone's `EqualizerOutputKind` constant this kind is.
    pub fn name(self) -> &'static str {
        match self {
            OutputKind::Speaker => "SPEAKER",
            OutputKind::Wired => "WIRED",
            OutputKind::Usb => "USB",
            OutputKind::Bluetooth => "BLUETOOTH",
            OutputKind::Other => "OTHER",
        }
    }
}

/// One output device as the settings show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDevice {
    pub id: OutputDeviceId,
    /// The name the system shows for it. Also the name part of the output-level route key.
    pub name: String,
    pub kind: OutputKind,
    /// The system's default output now. On Linux no listed device is: the default there is the
    /// sound server, not a card.
    pub is_default: bool,
}

/// The kind from what cpal says about a device (Windows and Linux; macOS reads Core Audio's
/// transport type itself, since cpal does not give it there). `text` is the device's name and
/// description, read only when the system says nothing about the connection.
pub(crate) fn kind_from(device: DeviceType, interface: InterfaceType, text: &str) -> OutputKind {
    let headphones = matches!(device, DeviceType::Headphones | DeviceType::Headset);
    match interface {
        InterfaceType::Usb => OutputKind::Usb,
        InterfaceType::Bluetooth => OutputKind::Bluetooth,
        InterfaceType::BuiltIn if headphones => OutputKind::Wired,
        InterfaceType::BuiltIn if matches!(device, DeviceType::Speaker | DeviceType::Unknown) => {
            OutputKind::Speaker
        }
        InterfaceType::Unknown if headphones => OutputKind::Wired,
        InterfaceType::Unknown => {
            let text = text.to_lowercase();
            if text.contains("usb") {
                OutputKind::Usb
            } else if text.contains("bluetooth") || text.contains("bluez") {
                OutputKind::Bluetooth
            } else {
                OutputKind::Other
            }
        }
        _ => OutputKind::Other,
    }
}

/// Which ALSA names the Linux list shows: one entry per playback device of each card, through
/// `plughw` (it converts rate and format, so any device takes the music). The names that go to the
/// sound server (`default`, `pipewire`, `pulse`) all play to the same place, the system default,
/// which the settings offer on its own; `front`, `surround*`, `dmix`, `hdmi`, `iec958`, `hw` and
/// `sysdefault` are other ways into the same devices. Card numbers (`CARD=0`) change on replug
/// and are left out when the same list names the cards by id; a system whose hints give no
/// names at all keeps them, as the only way to reach its cards.
pub(crate) fn alsa_listed<'a>(pcm_ids: impl IntoIterator<Item = &'a str>) -> HashSet<&'a str> {
    let plughw: Vec<(&str, &str)> = pcm_ids
        .into_iter()
        .filter_map(|id| {
            let rest = id.strip_prefix("plughw:CARD=")?;
            let card = rest.split(',').next().unwrap_or("");
            (!card.is_empty()).then_some((id, card))
        })
        .collect();
    let named = plughw
        .iter()
        .any(|(_, card)| !card.bytes().all(|b| b.is_ascii_digit()));
    plughw
        .into_iter()
        .filter(|(_, card)| !named || !card.bytes().all(|b| b.is_ascii_digit()))
        .map(|(id, _)| id)
        .collect()
}

/// What the output does about the user's choice: which device it opened, whether that is a
/// fallback, and whether a change in the device list is worth an enumeration. Kept apart from cpal
/// so the decisions are tested without devices.
#[derive(Clone, Debug, Default)]
pub(crate) struct Routing {
    choice: OutputChoice,
    /// The chosen device was missing at the last open: the system default plays instead.
    fell_back: bool,
    /// A reopen was asked for because the chosen device is back; not asked again until the next
    /// open.
    return_asked: bool,
    /// The device-list generation last looked at.
    seen_generation: u64,
}

impl Routing {
    pub(crate) fn choice(&self) -> &OutputChoice {
        &self.choice
    }

    /// Sets the choice; true when it differs, so the stream must be opened again.
    pub(crate) fn set_choice(&mut self, choice: OutputChoice) -> bool {
        if self.choice == choice {
            return false;
        }
        self.choice = choice;
        self.fell_back = false;
        self.return_asked = false;
        true
    }

    pub(crate) fn fell_back(&self) -> bool {
        self.fell_back
    }

    /// Decides at open: the chosen device when `present` finds it, else the system default
    /// (`None`), remembered as a fallback so the device is taken back when it returns.
    pub(crate) fn on_open<T>(
        &mut self,
        generation: u64,
        present: impl FnOnce(&OutputDeviceId) -> Option<T>,
    ) -> Option<T> {
        self.seen_generation = generation;
        self.return_asked = false;
        let found = self.choice.device().and_then(present);
        self.fell_back = self.choice.device().is_some() && found.is_none();
        found
    }

    /// Whether to open again because the chosen device is back. Looks for it (`present`, an
    /// enumeration) only after the device list changed since the last look, and only while
    /// playing on the fallback: at rest and in the normal case this is one atomic read.
    pub(crate) fn should_return(
        &mut self,
        generation: u64,
        present: impl FnOnce(&OutputDeviceId) -> bool,
    ) -> bool {
        if !self.fell_back || self.return_asked || generation == self.seen_generation {
            return false;
        }
        self.seen_generation = generation;
        let back = self.choice.device().is_some_and(present);
        self.return_asked = back;
        back
    }
}

/// The user's output choice, shared between the output (which reads it when it opens a device)
/// and whoever changes it (the player's command, the settings). Cheap to clone. Never touched by
/// the audio callback.
#[derive(Clone, Debug, Default)]
pub struct OutputSelection {
    inner: Arc<Mutex<Selection>>,
}

#[derive(Debug, Default)]
pub(crate) struct Selection {
    pub(crate) routing: Routing,
    /// The device open now, as last opened.
    pub(crate) playing: Option<OutputDevice>,
    /// The choice changed since the last open.
    pub(crate) changed: bool,
    /// Moves on whenever what [`OutputSelection::playing`] or [`OutputSelection::fell_back`]
    /// answers may have changed.
    pub(crate) version: u64,
}

impl OutputSelection {
    pub fn new(choice: OutputChoice) -> OutputSelection {
        let selection = OutputSelection::default();
        selection.lock().routing.set_choice(choice);
        selection
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Selection> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn choice(&self) -> OutputChoice {
        self.lock().routing.choice().clone()
    }

    /// Changes the choice. An output playing on another device asks the player to open it again
    /// (at its next tick, through [`lj_core::OutputEvent::Reopen`]); the place in the track is
    /// kept.
    pub fn set_choice(&self, choice: OutputChoice) {
        let mut s = self.lock();
        if s.routing.set_choice(choice) {
            s.changed = true;
            s.version += 1;
        }
    }

    /// A number that moves on whenever [`playing`](Self::playing) or
    /// [`fell_back`](Self::fell_back) may answer differently: one lock and a read, so the player
    /// can look at every tick without copying anything.
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// Records the device that plays now (at an open, or when the system moved the stream).
    pub(crate) fn set_playing(&self, device: Option<OutputDevice>) {
        let mut s = self.lock();
        s.playing = device;
        s.version += 1;
    }

    /// For an output other than the sound device's (a stand-in, a test's): does at open what
    /// [`CpalOutput`](crate::CpalOutput) does. `find` looks for the chosen device among the
    /// output's own; `default` is what plays when nothing is chosen or the chosen one is missing.
    /// Returns the device that plays.
    pub fn open_with(
        &self,
        find: impl FnOnce(&OutputDeviceId) -> Option<OutputDevice>,
        default: Option<OutputDevice>,
    ) -> Option<OutputDevice> {
        let generation = crate::device_watch::generation();
        let playing = {
            let mut s = self.lock();
            s.changed = false;
            s.routing.on_open(generation, find).or(default)
        };
        self.set_playing(playing.clone());
        playing
    }

    /// For an output other than the sound device's: whether the choice changed since its last
    /// open, so it should ask to be opened again ([`lj_core::OutputEvent::Reopen`]). Answers
    /// true once per change.
    pub fn take_choice_change(&self) -> bool {
        std::mem::take(&mut self.lock().changed)
    }

    /// The device the music goes to now (the system default's own device when that is the
    /// choice): its name and kind make the output-level route key. `None` before the first open.
    pub fn playing(&self) -> Option<OutputDevice> {
        self.lock().playing.clone()
    }

    /// The chosen device was not there at the last open, so the system default plays instead.
    pub fn fell_back(&self) -> bool {
        self.lock().routing.fell_back()
    }
}

/// The output devices there are now, in the system's order. Opens no stream: macOS and Windows
/// read properties, Linux reads ALSA's hints and card list.
pub fn list_output_devices() -> Result<Vec<OutputDevice>> {
    use cpal::traits::{DeviceTrait, HostTrait};
    crate::device_watch::ensure_watch();
    let host = cpal::default_host();
    let default_id = host.default_output_device().and_then(|d| d.id().ok());
    let found: Vec<(cpal::DeviceId, cpal::DeviceDescription)> = host
        .output_devices()
        .map_err(|e| Error::Device(e.to_string()))?
        .filter_map(|d| Some((d.id().ok()?, d.description().ok()?)))
        .collect();
    let alsa = alsa_listed(
        found
            .iter()
            .filter(|(id, _)| id.host().to_string() == "alsa")
            .map(|(id, _)| id.id()),
    );
    #[cfg(target_os = "macos")]
    let kinds = crate::coreaudio_ffi::kinds_by_uid();
    let mut devices = Vec::new();
    for (id, description) in &found {
        if id.host().to_string() == "alsa" && !alsa.contains(id.id()) {
            continue;
        }
        #[cfg(target_os = "macos")]
        let own_kind = kinds.get(id.id()).copied();
        #[cfg(not(target_os = "macos"))]
        let own_kind = None;
        let is_default = default_id.as_ref() == Some(id);
        devices.push(build(id, description, own_kind, is_default));
    }
    Ok(devices)
}

/// Says the device list may have changed (where the system does not say so itself, Linux) and
/// lists the devices again. A chosen device that came back is taken again at the player's next
/// tick. Costs one enumeration: call it when the settings open or the user asks, never on a timer.
pub fn refresh_output_devices() -> Result<Vec<OutputDevice>> {
    crate::device_watch::bump();
    list_output_devices()
}

/// The device with this id, if it is there now.
pub(crate) fn find_device(id: &OutputDeviceId) -> Option<cpal::Device> {
    use cpal::traits::HostTrait;
    cpal::default_host().device_by_id(&id.to_cpal()?)
}

/// What the settings and the output level need about a device that is open.
pub(crate) fn describe(device: &cpal::Device, is_default: bool) -> Option<OutputDevice> {
    use cpal::traits::DeviceTrait;
    let id = device.id().ok()?;
    let description = device.description().ok()?;
    #[cfg(target_os = "macos")]
    let own_kind = crate::coreaudio_ffi::kinds_by_uid().get(id.id()).copied();
    #[cfg(not(target_os = "macos"))]
    let own_kind = None;
    Some(build(&id, &description, own_kind, is_default))
}

/// `own_kind`: the kind the system gave by other means (macOS), else read from cpal's description.
fn build(
    id: &cpal::DeviceId,
    description: &cpal::DeviceDescription,
    own_kind: Option<OutputKind>,
    is_default: bool,
) -> OutputDevice {
    let kind = own_kind.unwrap_or_else(|| {
        let text: Vec<&str> = std::iter::once(description.name())
            .chain(description.extended())
            .collect();
        kind_from(
            description.device_type(),
            description.interface_type(),
            &text.join(" "),
        )
    });
    OutputDevice {
        id: OutputDeviceId::from_cpal(id),
        name: description.name().to_string(),
        kind,
        is_default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> OutputDeviceId {
        OutputDeviceId::parse(s).unwrap()
    }

    #[test]
    fn ids_read_back_as_written() {
        for s in [
            "coreaudio:AppleUSBAudioEngine:Cambridge Audio :DacMagic:1A2B:1",
            "wasapi:{0.0.0.00000000}.{8d0f0a5e-0a1b-4c2d-9e3f-0123456789ab}",
            "alsa:plughw:CARD=PCH,DEV=0",
        ] {
            let parsed = id(s);
            assert_eq!(parsed.as_str(), s);
            assert_eq!(parsed.to_string(), s);
            assert_eq!(OutputDeviceId::parse(parsed.as_str()), Some(parsed));
        }
        assert_eq!(id("alsa:plughw:CARD=PCH,DEV=0").host(), "alsa");
        assert_eq!(id("coreaudio:BuiltInSpeakerDevice").host(), "coreaudio");
    }

    #[test]
    fn text_that_is_no_id_is_refused() {
        for s in [
            "",
            "default",
            ":x",
            "alsa:",
            "Alsa:hw:0",
            "wa sapi:x",
            "no colon at all",
        ] {
            assert_eq!(OutputDeviceId::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn the_host_of_this_build_parses_into_cpal_and_others_do_not() {
        let own = if cfg!(target_os = "macos") {
            "coreaudio:X"
        } else if cfg!(windows) {
            "wasapi:X"
        } else {
            "alsa:X"
        };
        let cpal_id = id(own).to_cpal().expect("own host");
        assert_eq!(OutputDeviceId::from_cpal(&cpal_id), id(own));
        assert_eq!(id("nosuchhost:X").to_cpal(), None);
    }

    #[test]
    fn the_stored_choice_round_trips_and_defaults_to_the_system() {
        assert_eq!(OutputChoice::from_stored(None), OutputChoice::SystemDefault);
        assert_eq!(
            OutputChoice::from_stored(Some("")),
            OutputChoice::SystemDefault
        );
        assert_eq!(
            OutputChoice::from_stored(Some("garbage")),
            OutputChoice::SystemDefault
        );
        assert_eq!(OutputChoice::default(), OutputChoice::SystemDefault);
        let s = OutputChoice::SystemDefault.to_stored();
        assert_eq!(s, SYSTEM_DEFAULT_STORED);
        assert_eq!(
            OutputChoice::from_stored(Some(&s)),
            OutputChoice::SystemDefault
        );
        let dev = OutputChoice::Device(id("wasapi:{0.0.0.00000000}.{abc}"));
        assert_eq!(OutputChoice::from_stored(Some(&dev.to_stored())), dev);
    }

    #[test]
    fn kinds_follow_the_connection_first() {
        use DeviceType as D;
        use InterfaceType as I;
        assert_eq!(kind_from(D::Speaker, I::Usb, ""), OutputKind::Usb);
        assert_eq!(kind_from(D::Headphones, I::Usb, ""), OutputKind::Usb);
        assert_eq!(
            kind_from(D::Headset, I::Bluetooth, ""),
            OutputKind::Bluetooth
        );
        assert_eq!(kind_from(D::Speaker, I::BuiltIn, ""), OutputKind::Speaker);
        assert_eq!(kind_from(D::Unknown, I::BuiltIn, ""), OutputKind::Speaker);
        assert_eq!(kind_from(D::Headphones, I::BuiltIn, ""), OutputKind::Wired);
        assert_eq!(kind_from(D::Unknown, I::Hdmi, "usb"), OutputKind::Other);
        assert_eq!(kind_from(D::Speaker, I::DisplayPort, ""), OutputKind::Other);
        assert_eq!(kind_from(D::Unknown, I::Line, ""), OutputKind::Other);
        assert_eq!(kind_from(D::Unknown, I::Virtual, ""), OutputKind::Other);
        assert_eq!(kind_from(D::Headphones, I::Unknown, ""), OutputKind::Wired);
        // Linux says nothing: the card's own description is all there is.
        assert_eq!(
            kind_from(D::Unknown, I::Unknown, "USB Audio DAC, USB Audio"),
            OutputKind::Usb
        );
        assert_eq!(
            kind_from(D::Unknown, I::Unknown, "HDA Intel PCH, ALC892 Analog"),
            OutputKind::Other
        );
    }

    #[test]
    fn kinds_carry_the_phone_names() {
        use lj_playback::equalizer::EqualizerOutputKind;
        let names: Vec<_> = OutputKind::ALL.iter().map(|k| k.name()).collect();
        let phone: Vec<_> = EqualizerOutputKind::ENTRIES
            .iter()
            .map(|k| k.name())
            .collect();
        assert_eq!(names, phone);
    }

    /// The player's mapping from a device to the phone's route key, as it is to be written there.
    fn route_key(device: &OutputDevice) -> String {
        use lj_playback::equalizer::EqualizerOutputKind;
        use lj_playback::preamp_routes::EqualizerPreampRoutes;
        let kind = EqualizerOutputKind::ENTRIES
            .into_iter()
            .find(|k| k.name() == device.kind.name());
        EqualizerPreampRoutes::key_for(kind, Some(&device.name))
    }

    #[test]
    fn a_device_makes_the_phone_route_key() {
        let device = |name: &str, kind| OutputDevice {
            id: id("coreaudio:X"),
            name: name.into(),
            kind,
            is_default: false,
        };
        assert_eq!(
            route_key(&device("MacBook Pro Speakers", OutputKind::Speaker)),
            "speaker"
        );
        assert_eq!(
            route_key(&device("  Cambridge   DacMagic ", OutputKind::Usb)),
            "usb:cambridge dacmagic"
        );
        assert_eq!(
            route_key(&device("WH-1000XM6", OutputKind::Bluetooth)),
            "bluetooth:wh-1000xm6"
        );
        assert_eq!(
            route_key(&device("External Headphones", OutputKind::Wired)),
            "wired:external headphones"
        );
        assert_eq!(
            route_key(&device("LG HDR 4K", OutputKind::Other)),
            "other:lg hdr 4k"
        );
    }

    /// Lists this computer's outputs without opening any: the list holds whatever is there (a
    /// machine may have none), every id reads back, and at most one is the default.
    #[test]
    fn the_host_list_is_well_formed() {
        let Ok(devices) = list_output_devices() else {
            return;
        };
        assert!(devices.iter().filter(|d| d.is_default).count() <= 1);
        for d in &devices {
            assert_eq!(OutputDeviceId::parse(d.id.as_str()).as_ref(), Some(&d.id));
            assert!(!d.name.is_empty());
            assert!(!route_key(d).is_empty());
        }
    }

    #[test]
    fn alsa_lists_one_named_plughw_per_device() {
        let hints = [
            "null",
            "default",
            "pipewire",
            "pulse",
            "sysdefault:CARD=PCH",
            "front:CARD=PCH,DEV=0",
            "surround51:CARD=PCH,DEV=0",
            "hdmi:CARD=HDMI,DEV=0",
            "hw:CARD=PCH,DEV=0",
            "plughw:CARD=PCH,DEV=0",
            "plughw:CARD=HDMI,DEV=3",
            "plughw:CARD=Device,DEV=0",
            "dmix:CARD=PCH,DEV=0",
            // cpal adds the numbered names of every card after the hints.
            "hw:CARD=0,DEV=0",
            "plughw:CARD=0,DEV=0",
            "plughw:CARD=1,DEV=3",
        ];
        let mut listed: Vec<_> = alsa_listed(hints).into_iter().collect();
        listed.sort();
        assert_eq!(
            listed,
            [
                "plughw:CARD=Device,DEV=0",
                "plughw:CARD=HDMI,DEV=3",
                "plughw:CARD=PCH,DEV=0"
            ]
        );
    }

    #[test]
    fn alsa_keeps_card_numbers_when_nothing_has_a_name() {
        let hints = ["default", "hw:CARD=0,DEV=0", "plughw:CARD=0,DEV=0"];
        let listed: Vec<_> = alsa_listed(hints).into_iter().collect();
        assert_eq!(listed, ["plughw:CARD=0,DEV=0"]);
        assert!(alsa_listed(["default", "pulse", "plughw:CARD=,DEV=0"]).is_empty());
    }

    #[test]
    fn the_system_default_never_falls_back() {
        let mut r = Routing::default();
        let used: Option<()> = r.on_open(0, |_| panic!("nothing to look for"));
        assert!(used.is_none());
        assert!(!r.fell_back());
        assert!(!r.should_return(5, |_| panic!("nothing to look for")));
    }

    #[test]
    fn a_present_device_is_used_and_nothing_is_watched() {
        let mut r = Routing::default();
        assert!(r.set_choice(OutputChoice::Device(id("alsa:plughw:CARD=D,DEV=0"))));
        assert!(!r.set_choice(OutputChoice::Device(id("alsa:plughw:CARD=D,DEV=0"))));
        assert_eq!(r.on_open(3, |_| Some(7)), Some(7));
        assert!(!r.fell_back());
        assert!(!r.should_return(4, |_| panic!("not on the fallback")));
    }

    #[test]
    fn a_missing_device_falls_back_and_is_taken_back_once_it_returns() {
        let chosen = id("coreaudio:DAC");
        let mut r = Routing::default();
        r.set_choice(OutputChoice::Device(chosen.clone()));
        assert_eq!(r.on_open::<()>(10, |_| None), None);
        assert!(r.fell_back());
        assert_eq!(r.choice(), &OutputChoice::Device(chosen.clone()));
        // Nothing changed in the device list: nothing is enumerated.
        assert!(!r.should_return(10, |_| panic!("no change, no look")));
        // A change, but another device: looked once for this change.
        assert!(!r.should_return(11, |id| {
            assert_eq!(id, &chosen);
            false
        }));
        assert!(!r.should_return(11, |_| panic!("the same change is looked at once")));
        // It is back: one reopen is asked for, and not again before it happens.
        assert!(r.should_return(12, |_| true));
        assert!(!r.should_return(13, |_| panic!("already asked")));
        // The reopen finds it.
        assert_eq!(r.on_open(13, |_| Some(())), Some(()));
        assert!(!r.fell_back());
    }

    #[test]
    fn a_reopen_that_misses_the_device_again_keeps_watching() {
        let mut r = Routing::default();
        r.set_choice(OutputChoice::Device(id("wasapi:X")));
        r.on_open::<()>(1, |_| None);
        assert!(r.should_return(2, |_| true));
        // Gone again between the notice and the reopen.
        assert_eq!(r.on_open::<()>(2, |_| None), None);
        assert!(r.fell_back());
        assert!(r.should_return(3, |_| true));
    }

    #[test]
    fn choosing_the_system_default_ends_a_fallback() {
        let mut r = Routing::default();
        r.set_choice(OutputChoice::Device(id("wasapi:X")));
        r.on_open::<()>(1, |_| None);
        assert!(r.set_choice(OutputChoice::SystemDefault));
        assert!(!r.fell_back());
        assert!(!r.should_return(9, |_| panic!("nothing chosen")));
    }

    fn device(id_text: &str, name: &str, kind: OutputKind, is_default: bool) -> OutputDevice {
        OutputDevice {
            id: id(id_text),
            name: name.into(),
            kind,
            is_default,
        }
    }

    #[test]
    fn a_stand_in_output_records_what_plays_and_the_fallback() {
        let speakers = device("coreaudio:Built-in", "Speakers", OutputKind::Speaker, true);
        let dac = device("coreaudio:DAC", "DacMagic", OutputKind::Usb, false);
        let selection = OutputSelection::default();
        assert_eq!(selection.playing(), None);
        let v0 = selection.version();
        // The system default: nothing to look for.
        let playing = selection.open_with(|_| panic!("nothing chosen"), Some(speakers.clone()));
        assert_eq!(playing, Some(speakers.clone()));
        assert_eq!(selection.playing(), Some(speakers.clone()));
        assert!(!selection.fell_back());
        let v1 = selection.version();
        assert!(v1 > v0);
        // The DAC is chosen: one change to answer, then none.
        selection.set_choice(OutputChoice::Device(dac.id.clone()));
        assert!(selection.version() > v1);
        assert!(selection.take_choice_change());
        assert!(!selection.take_choice_change());
        // Not there: the default plays, as a fallback.
        selection.open_with(|_| None, Some(speakers.clone()));
        assert!(selection.fell_back());
        assert_eq!(selection.playing(), Some(speakers.clone()));
        // There: it plays.
        let found = dac.clone();
        selection.open_with(move |_| Some(found), Some(speakers));
        assert!(!selection.fell_back());
        assert_eq!(selection.playing(), Some(dac));
        // The same choice again changes nothing.
        let v = selection.version();
        selection.set_choice(selection.choice());
        assert_eq!(selection.version(), v);
        assert!(!selection.take_choice_change());
    }
}
