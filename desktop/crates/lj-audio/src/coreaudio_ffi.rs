// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The two things about Core Audio devices that cpal does not give: a notice when the device list
//! or the default output changes, and how each device is connected (its transport type), which
//! the output level per output needs. A few calls of Apple's C API, from the CoreAudio and
//! CoreFoundation frameworks cpal already links; nothing here touches a stream.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};

use crate::output_device::OutputKind;

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

type Listener = unsafe extern "C" fn(u32, u32, *const PropertyAddress, *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectAddPropertyListener(
        object: u32,
        address: *const PropertyAddress,
        listener: Listener,
        client_data: *mut c_void,
    ) -> i32;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        data_size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        data_size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(object: *const c_void);
}

const fn code(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}

const SYSTEM_OBJECT: u32 = 1;
const SCOPE_GLOBAL: u32 = code(b"glob");
const SCOPE_OUTPUT: u32 = code(b"outp");
const ELEMENT_MAIN: u32 = 0;
const HARDWARE_DEVICES: u32 = code(b"dev#");
const HARDWARE_DEFAULT_OUTPUT: u32 = code(b"dOut");
const DEVICE_UID: u32 = code(b"uid ");
const DEVICE_TRANSPORT: u32 = code(b"tran");
const DEVICE_DATA_SOURCE: u32 = code(b"ssrc");
const DEVICE_NOMINAL_RATE: u32 = code(b"nsrt");
const DEVICE_STREAM_FORMAT: u32 = code(b"sfmt");
const CF_STRING_UTF8: u32 = 0x0800_0100;

fn address(selector: u32, scope: u32) -> PropertyAddress {
    PropertyAddress {
        selector,
        scope,
        element: ELEMENT_MAIN,
    }
}

/// The function the notice calls. Set once, by the first `watch_devices`.
static ON_CHANGE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

unsafe extern "C" fn on_property(
    _object: u32,
    _count: u32,
    _addresses: *const PropertyAddress,
    _client: *mut c_void,
) -> i32 {
    if let Some(f) = ON_CHANGE.get() {
        f();
    }
    0
}

fn listen(object: u32, selector: u32, scope: u32) -> bool {
    let a = address(selector, scope);
    // SAFETY: a valid address and a listener with the signature Core Audio expects, which reads
    // no client data.
    unsafe { AudioObjectAddPropertyListener(object, &a, on_property, std::ptr::null_mut()) == 0 }
}

/// Listens to the rate and the channels of the device `uid` too, once for each device and as
/// [`watch_devices`] does: cpal follows them only for a device opened by its id. A headset whose
/// microphone is in use runs at a low rate, in mono, and goes back after the call.
pub(crate) fn watch_format(uid: &str) {
    static WATCHED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    if ON_CHANGE.get().is_none() {
        return;
    }
    let of = |object: &u32| device_uid(*object).as_deref() == Some(uid);
    let (Some(object), Ok(mut watched)) = (device_ids().into_iter().find(of), WATCHED.lock())
    else {
        return;
    };
    if !watched.contains(&object) {
        watched.push(object);
        listen(object, DEVICE_NOMINAL_RATE, SCOPE_GLOBAL);
        listen(object, DEVICE_STREAM_FORMAT, SCOPE_OUTPUT);
    }
}

/// Listens to the device list, the default output and the built-in output's data source for the life of the process (registered
/// once and never removed, so no notice can arrive after its target is gone). Core Audio calls
/// `on_change` on a thread of its own, and only when something changed.
pub(crate) fn watch_devices(on_change: fn()) -> bool {
    if ON_CHANGE.set(on_change).is_err() {
        return true;
    }
    // Where the jack and the speakers are one device (older Macs), headphones pulled out change
    // neither the list nor the default, only what that device plays through.
    for object in device_ids() {
        if read_u32(object, DEVICE_TRANSPORT, SCOPE_GLOBAL) == Some(code(b"bltn"))
            && read_u32(object, DEVICE_DATA_SOURCE, SCOPE_OUTPUT).is_some()
        {
            listen(object, DEVICE_DATA_SOURCE, SCOPE_OUTPUT);
        }
    }
    [HARDWARE_DEVICES, HARDWARE_DEFAULT_OUTPUT]
        .into_iter()
        .all(|selector| listen(SYSTEM_OBJECT, selector, SCOPE_GLOBAL))
}

fn read_u32(object: u32, selector: u32, scope: u32) -> Option<u32> {
    let a = address(selector, scope);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the property is a UInt32 and `size` says how much room there is.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &a,
            0,
            std::ptr::null(),
            &mut size,
            (&mut value as *mut u32).cast(),
        )
    };
    (status == 0 && size as usize == std::mem::size_of::<u32>()).then_some(value)
}

fn device_ids() -> Vec<u32> {
    let a = address(HARDWARE_DEVICES, SCOPE_GLOBAL);
    let mut size = 0u32;
    // SAFETY: asks only for the size of the list.
    if unsafe { AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &a, 0, std::ptr::null(), &mut size) }
        != 0
    {
        return Vec::new();
    }
    let mut ids = vec![0u32; size as usize / std::mem::size_of::<u32>()];
    let mut size = (ids.len() * std::mem::size_of::<u32>()) as u32;
    // SAFETY: `ids` holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &a,
            0,
            std::ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(size as usize / std::mem::size_of::<u32>());
    ids
}

fn device_uid(object: u32) -> Option<String> {
    let a = address(DEVICE_UID, SCOPE_GLOBAL);
    let mut string: *const c_void = std::ptr::null();
    let mut size = std::mem::size_of::<*const c_void>() as u32;
    // SAFETY: the UID is a CFStringRef returned with a reference we own (released below).
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &a,
            0,
            std::ptr::null(),
            &mut size,
            (&mut string as *mut *const c_void).cast(),
        )
    };
    if status != 0 || string.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 1024];
    // SAFETY: `string` is a valid CFString; the buffer's length is passed.
    let ok = unsafe {
        let ok = CFStringGetCString(
            string,
            buffer.as_mut_ptr(),
            buffer.len() as isize,
            CF_STRING_UTF8,
        );
        CFRelease(string);
        ok
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString wrote a NUL-terminated string into the buffer.
    let text = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    text.to_str().ok().map(str::to_string)
}

/// The kind from Core Audio's transport type and, for the built-in output, its data source.
pub(crate) fn kind_of(transport: Option<u32>, data_source: Option<u32>) -> OutputKind {
    match transport {
        Some(t) if t == code(b"bltn") => {
            if data_source == Some(code(b"hdpn")) {
                OutputKind::Wired
            } else {
                OutputKind::Speaker
            }
        }
        Some(t) if t == code(b"usb ") => OutputKind::Usb,
        Some(t) if t == code(b"blue") || t == code(b"blea") => OutputKind::Bluetooth,
        _ => OutputKind::Other,
    }
}

/// The kind of every device, by UID (the device part of its [`OutputDeviceId`]).
///
/// [`OutputDeviceId`]: crate::OutputDeviceId
pub(crate) fn kinds_by_uid() -> HashMap<String, OutputKind> {
    device_ids()
        .into_iter()
        .filter_map(|object| {
            let uid = device_uid(object)?;
            let transport = read_u32(object, DEVICE_TRANSPORT, SCOPE_GLOBAL);
            let source = read_u32(object, DEVICE_DATA_SOURCE, SCOPE_OUTPUT);
            Some((uid, kind_of(transport, source)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_types_map_to_kinds() {
        let c = |s: &[u8; 4]| Some(code(s));
        assert_eq!(kind_of(c(b"bltn"), c(b"ispk")), OutputKind::Speaker);
        assert_eq!(kind_of(c(b"bltn"), None), OutputKind::Speaker);
        assert_eq!(kind_of(c(b"bltn"), c(b"hdpn")), OutputKind::Wired);
        assert_eq!(kind_of(c(b"usb "), None), OutputKind::Usb);
        assert_eq!(kind_of(c(b"blue"), None), OutputKind::Bluetooth);
        assert_eq!(kind_of(c(b"blea"), None), OutputKind::Bluetooth);
        for other in [
            b"hdmi", b"dprt", b"airp", b"virt", b"grup", b"thun", b"pci ",
        ] {
            assert_eq!(kind_of(c(other), None), OutputKind::Other);
        }
        assert_eq!(kind_of(None, None), OutputKind::Other);
    }

    /// Reads this Mac's devices (no stream is opened): every UID read is one cpal lists too.
    #[test]
    fn every_kind_read_belongs_to_a_device_cpal_lists() {
        use cpal::traits::{DeviceTrait, HostTrait};
        let kinds = kinds_by_uid();
        let host = cpal::default_host();
        let uids: Vec<String> = host
            .devices()
            .map(|d| {
                d.filter_map(|d| d.id().ok())
                    .map(|id| id.id().to_string())
                    .collect()
            })
            .unwrap_or_default();
        for uid in kinds.keys() {
            assert!(uids.contains(uid), "{uid} is not listed by cpal");
        }
    }
}
