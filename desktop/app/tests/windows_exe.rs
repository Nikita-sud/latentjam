// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// What Windows itself finds in the built latentjam.exe: the icon, the manifest, and whether a
// console window opens with it.

#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP};
use windows_sys::Win32::System::LibraryLoader::{
    FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetIconInfo, GetSystemMetrics, SendMessageW, HICON, ICONINFO,
    ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, WM_GETICON, WS_OVERLAPPED,
};

const EXE: &str = env!("CARGO_BIN_EXE_latentjam");

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;

/// The bytes of one resource of the program, asked for the way Explorer asks, or `None`.
fn resource(kind: u16, id: u16) -> Option<Vec<u8>> {
    let path: Vec<u16> = Path::new(EXE)
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: `path` is NUL-terminated and outlives the call; the file is opened for its
    // resources only, no code of it runs. A number in place of a name pointer is how Windows
    // takes numbered types and ids. The bytes are copied before the file is let go.
    unsafe {
        let module = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        assert!(!module.is_null(), "{EXE} cannot be opened");
        let found = FindResourceW(
            module,
            id as usize as *const u16,
            kind as usize as *const u16,
        );
        let bytes = if found.is_null() {
            None
        } else {
            let len = SizeofResource(module, found) as usize;
            let data = LockResource(LoadResource(module, found)) as *const u8;
            assert!(!data.is_null());
            Some(std::slice::from_raw_parts(data, len).to_vec())
        };
        FreeLibrary(module);
        bytes
    }
}

#[test]
fn the_program_carries_its_icon() {
    let group = resource(RT_GROUP_ICON, 1).expect("the icon is in the program");
    // The header says how many pictures follow; each has a 14-byte line.
    let count = u16::from_le_bytes([group[4], group[5]]) as usize;
    assert!(count >= 6, "{count} sizes");
    assert_eq!(group.len(), 6 + 14 * count);
    let mut sides = Vec::new();
    for line in group[6..].chunks(14) {
        // A side of 0 stands for 256.
        sides.push(if line[0] == 0 { 256 } else { line[0] as u32 });
        let len = u32::from_le_bytes([line[8], line[9], line[10], line[11]]) as usize;
        let id = u16::from_le_bytes([line[12], line[13]]);
        let picture = resource(RT_ICON, id).expect("each size has its picture");
        assert_eq!(picture.len(), len);
    }
    for side in [16, 32, 48, 256] {
        assert!(
            sides.contains(&side),
            "no {side}-pixel picture in {sides:?}"
        );
    }
}

#[test]
fn the_program_carries_its_manifest() {
    let manifest = resource(RT_MANIFEST, 1).expect("the manifest is in the program");
    let text = String::from_utf8(manifest).expect("the manifest is UTF-8");
    for needed in [
        "longPathAware",
        "PerMonitorV2",
        "asInvoker",
        "8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a",
    ] {
        assert!(text.contains(needed), "{needed} is missing");
    }
}

/// A release build is a window program: no black console opens beside it. A debug build keeps the
/// console, where its messages go.
#[test]
fn only_a_debug_build_opens_a_console() {
    let exe = std::fs::read(EXE).unwrap();
    let header = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&exe[header..header + 4], b"PE\0\0");
    // The "subsystem" field of the optional header: 2 is a window program, 3 a console one.
    let at = header + 24 + 68;
    let subsystem = u16::from_le_bytes([exe[at], exe[at + 1]]);
    assert_eq!(subsystem, if cfg!(debug_assertions) { 3 } else { 2 });
}

/// A window that is handed the program's icon then answers with it when Windows asks, in the
/// size of the taskbar and in the size of the title bar.
#[test]
fn a_window_takes_the_programs_icon() {
    let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
    // SAFETY: `class` is NUL-terminated and names a window class Windows always has; the window
    // is never shown and is destroyed below. The structs are plain data Windows fills in, and the
    // two bitmaps it hands out are deleted.
    unsafe {
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_OVERLAPPED,
            0,
            0,
            100,
            100,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        assert!(!window.is_null(), "no window");
        assert!(lj_platform::set_window_icons_of(
            Path::new(EXE),
            window as usize as u64
        ));
        for (kind, side) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let icon = SendMessageW(window, WM_GETICON, kind as usize, 0) as HICON;
            assert!(!icon.is_null(), "no icon of kind {kind}");
            let mut info: ICONINFO = std::mem::zeroed();
            assert_ne!(GetIconInfo(icon, &mut info), 0);
            let mut picture: BITMAP = std::mem::zeroed();
            let read = GetObjectW(
                info.hbmColor,
                std::mem::size_of::<BITMAP>() as i32,
                (&mut picture as *mut BITMAP).cast(),
            );
            assert_ne!(read, 0, "the icon of kind {kind} has no colour picture");
            assert_eq!(picture.bmWidth, GetSystemMetrics(side), "kind {kind}");
            assert_eq!(picture.bmBitsPixel, 32, "kind {kind}");
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
        }
        DestroyWindow(window);
    }
}
