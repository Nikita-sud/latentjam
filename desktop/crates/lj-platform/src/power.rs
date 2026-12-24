// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whether the computer runs on its battery, and how full that is: background work waits on a
//! nearly empty battery and goes slower on any battery. Linux reads `/sys/class/power_supply`,
//! macOS asks IOKit's power sources, Windows `GetSystemPowerStatus`.

/// The power supply as the system reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    /// Running from the battery (unplugged).
    pub on_battery: bool,
    /// The system battery's charge, 0–100, when known.
    pub percent: Option<u8>,
}

/// The power supply now; `None` when the system says nothing (a desktop without a battery says
/// "plugged in, no percent").
pub fn power() -> Option<Power> {
    os_power()
}

#[cfg(target_os = "linux")]
fn os_power() -> Option<Power> {
    linux::read(std::path::Path::new("/sys/class/power_supply"))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) mod linux {
    use std::path::Path;

    use super::Power;

    fn read_trim(path: &Path) -> Option<String> {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
    }

    /// The supplies under `root` (`/sys/class/power_supply`). On battery: a battery of the
    /// computer's own is there, it drains, and no supply is online. A supply that is offline says
    /// nothing by itself: a USB-C port is one too, on a computer without a battery as well. Only
    /// where the battery does not say what it does is an offline mains adapter believed. What has
    /// the `scope` "Device" belongs to a mouse, a headset or a drawing tablet and is left out.
    pub(crate) fn read(root: &Path) -> Option<Power> {
        let entries = std::fs::read_dir(root).ok()?;
        let mut supplies = false;
        let mut online = false;
        let mut mains_offline = false;
        let mut draining = false;
        let mut silent = false;
        let mut capacities: Vec<u32> = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            if read_trim(&dir.join("scope")).as_deref() == Some("Device") {
                continue;
            }
            let kind = read_trim(&dir.join("type")).unwrap_or_default();
            match kind.as_str() {
                "Mains" | "USB" => {
                    if let Some(state) = read_trim(&dir.join("online")) {
                        supplies = true;
                        if state != "0" {
                            online = true;
                        } else if kind == "Mains" {
                            mains_offline = true;
                        }
                    }
                }
                "Battery" => {
                    supplies = true;
                    match read_trim(&dir.join("status")).as_deref() {
                        Some("Discharging") => draining = true,
                        Some("Charging" | "Not charging" | "Full") => {}
                        _ => silent = true,
                    }
                    if let Some(c) = read_trim(&dir.join("capacity")).and_then(|c| c.parse().ok()) {
                        capacities.push(c);
                    }
                }
                _ => {}
            }
        }
        if !supplies {
            return None;
        }
        let on_battery = !online && (draining || (silent && mains_offline));
        let percent = (!capacities.is_empty()).then(|| {
            let sum: u32 = capacities.iter().map(|&c| c.min(100)).sum();
            (sum / capacities.len() as u32) as u8
        });
        Some(Power {
            on_battery,
            percent,
        })
    }
}

#[cfg(target_os = "macos")]
fn os_power() -> Option<Power> {
    use std::ffi::{c_char, c_void};

    type CFTypeRef = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFTypeRef;
        fn IOPSGetPowerSourceDescription(blob: CFTypeRef, source: CFTypeRef) -> CFTypeRef;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            text: *const c_char,
            encoding: u32,
        ) -> CFTypeRef;
        fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
        fn CFGetTypeID(value: CFTypeRef) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFRelease(value: CFTypeRef);
    }
    const UTF8: u32 = 0x0800_0100;
    const SINT32: isize = 3;

    /// A CFString of `text` (NUL-terminated), owned by the caller.
    unsafe fn cf(text: &[u8]) -> CFTypeRef {
        // SAFETY: `text` ends with a NUL byte; a null allocator is the default one.
        unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr().cast(), UTF8) }
    }
    unsafe fn number(dict: CFTypeRef, key: CFTypeRef) -> Option<i32> {
        // SAFETY: `dict` is a live dictionary and `key` a live string (the caller's).
        unsafe {
            let value = CFDictionaryGetValue(dict, key);
            if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
                return None;
            }
            let mut out: i32 = 0;
            (CFNumberGetValue(value, SINT32, (&mut out as *mut i32).cast()) != 0).then_some(out)
        }
    }

    // SAFETY: IOKit's documented power-source calls; every object created or copied here is
    // released before returning, and values read from a dictionary are not released (Get rule).
    unsafe {
        let blob = IOPSCopyPowerSourcesInfo();
        if blob.is_null() {
            return None;
        }
        let list = IOPSCopyPowerSourcesList(blob);
        if list.is_null() {
            CFRelease(blob);
            return None;
        }
        let state_key = cf(b"Power Source State\0");
        let battery_power = cf(b"Battery Power\0");
        let current_key = cf(b"Current Capacity\0");
        let max_key = cf(b"Max Capacity\0");
        let type_key = cf(b"Type\0");
        let internal = cf(b"InternalBattery\0");
        let mut result = None;
        for i in 0..CFArrayGetCount(list) {
            let source = CFArrayGetValueAtIndex(list, i);
            let desc = IOPSGetPowerSourceDescription(blob, source);
            if desc.is_null() {
                continue;
            }
            let kind = CFDictionaryGetValue(desc, type_key);
            if kind.is_null() || CFEqual(kind, internal) == 0 {
                continue;
            }
            let state = CFDictionaryGetValue(desc, state_key);
            let on_battery = !state.is_null() && CFEqual(state, battery_power) != 0;
            let percent = match (number(desc, current_key), number(desc, max_key)) {
                (Some(c), Some(m)) if m > 0 => Some((c.clamp(0, m) * 100 / m) as u8),
                _ => None,
            };
            result = Some(Power {
                on_battery,
                percent,
            });
            break;
        }
        for v in [
            state_key,
            battery_power,
            current_key,
            max_key,
            type_key,
            internal,
            list,
            blob,
        ] {
            if !v.is_null() {
                CFRelease(v);
            }
        }
        // No internal battery: a desktop Mac, always on mains.
        Some(result.unwrap_or(Power {
            on_battery: false,
            percent: None,
        }))
    }
}

#[cfg(windows)]
fn os_power() -> Option<Power> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS {
        ACLineStatus: 0,
        BatteryFlag: 0,
        BatteryLifePercent: 0,
        SystemStatusFlag: 0,
        BatteryLifeTime: 0,
        BatteryFullLifeTime: 0,
    };
    // SAFETY: the structure is ours and of the size the call expects.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    // 128: no system battery; 255: unknown.
    let has_battery = status.BatteryFlag != 128 && status.BatteryFlag != 255;
    Some(Power {
        on_battery: status.ACLineStatus == 0,
        percent: (has_battery && status.BatteryLifePercent <= 100)
            .then_some(status.BatteryLifePercent),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn os_power() -> Option<Power> {
    None
}

#[cfg(test)]
mod tests {
    use super::Power;

    #[test]
    fn the_system_answers_without_failing() {
        // Whatever this machine is; the values only have to be sane.
        if let Some(p) = super::power() {
            assert!(p.percent.is_none_or(|v| v <= 100), "{p:?}");
        }
    }

    /// What Linux's reading makes of these supplies: a folder each, with its files.
    fn read(name: &str, supplies: &[(&str, &[(&str, &str)])]) -> Option<Power> {
        use std::fs;
        let root = std::env::temp_dir().join(format!("lj-power-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (supply, files) in supplies {
            fs::create_dir_all(root.join(supply)).unwrap();
            for (file, value) in *files {
                fs::write(root.join(supply).join(file), format!("{value}\n")).unwrap();
            }
        }
        let power = super::linux::read(&root);
        fs::remove_dir_all(&root).unwrap();
        power
    }

    fn on_battery(name: &str, supplies: &[(&str, &[(&str, &str)])]) -> bool {
        read(name, supplies).expect("a power supply").on_battery
    }

    const MOUSE: (&str, &[(&str, &str)]) = (
        "hid-mouse",
        &[
            ("type", "Battery"),
            ("scope", "Device"),
            ("status", "Discharging"),
            ("capacity", "90"),
        ],
    );
    const AC_OFF: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "0")]);
    const AC_ON: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "1")]);
    const PORT_OFF: (&str, &[(&str, &str)]) = (
        "ucsi-source-psy-USBC000:001",
        &[("type", "USB"), ("scope", "System"), ("online", "0")],
    );
    const PORT_ON: (&str, &[(&str, &str)]) = (
        "ucsi-source-psy-USBC000:002",
        &[("type", "USB"), ("scope", "System"), ("online", "1")],
    );
    const DRAINING: (&str, &[(&str, &str)]) = (
        "BAT0",
        &[
            ("type", "Battery"),
            ("status", "Discharging"),
            ("capacity", "12"),
        ],
    );

    #[test]
    fn linux_reads_mains_and_the_system_battery() {
        assert_eq!(
            read("unplugged", &[AC_OFF, DRAINING, MOUSE]),
            Some(Power {
                on_battery: true,
                percent: Some(12)
            })
        );
        assert!(!on_battery("plugged", &[AC_ON, DRAINING, MOUSE]));
        assert_eq!(read("nothing", &[]), None);
        assert_eq!(read("mouse", &[MOUSE]), None);
    }

    /// Its USB-C ports are supplies too, with nothing that feeds the computer in them; so is the
    /// charger of a drawing tablet.
    #[test]
    fn a_linux_computer_without_a_battery_is_never_on_battery() {
        let tablet = (
            "wacom_ac",
            &[("type", "Mains"), ("scope", "Device"), ("online", "0")][..],
        );
        for (name, supplies) in [
            ("pc", &[PORT_OFF][..]),
            ("pc-mouse", &[PORT_OFF, MOUSE]),
            ("pc-tablet", &[tablet, PORT_OFF]),
            ("pc-ac", &[AC_OFF]),
        ] {
            assert_eq!(
                read(name, supplies),
                Some(Power {
                    on_battery: false,
                    percent: None
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn a_linux_laptop_is_on_battery_when_that_drains_and_nothing_feeds_it() {
        fn battery(status: &'static str) -> [(&'static str, &'static str); 3] {
            [("type", "Battery"), ("status", status), ("capacity", "80")]
        }
        // On a USB-C charger, in one port of two.
        for status in ["Charging", "Not charging", "Full", "Unknown", "Discharging"] {
            let files = battery(status);
            let name = format!("usbc-{status}");
            assert!(
                !on_battery(&name, &[AC_OFF, PORT_OFF, PORT_ON, ("BAT0", &files)]),
                "{status}"
            );
        }
        assert!(on_battery("ports-empty", &[PORT_OFF, DRAINING]));
        // A charger that no supply tells of: the battery's own word.
        for status in ["Charging", "Not charging", "Full"] {
            let files = battery(status);
            let name = format!("untold-{status}");
            assert!(
                !on_battery(&name, &[AC_OFF, PORT_OFF, ("BAT0", &files)]),
                "{status}"
            );
        }
        // A battery that does not say: the mains adapter's word, not an empty port's.
        let files = battery("Unknown");
        assert!(on_battery("unknown-ac", &[AC_OFF, ("BAT0", &files)]));
        assert!(!on_battery("unknown-port", &[PORT_OFF, ("BAT0", &files)]));
        // Two batteries, used one after the other.
        let files = battery("Not charging");
        assert!(on_battery("two", &[AC_OFF, ("BAT1", &files), DRAINING]));
    }
}
