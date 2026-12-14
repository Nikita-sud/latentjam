// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The built latentjam.exe is started for real: its window must come up, be drawn, carry the
// program's icon, stay up, and close cleanly when asked the way the title bar's cross asks.
// Once with no library, once with a small one, once in the light theme. One more start is told
// that Windows is ending the session, the way signing out or shutting down tells it.
//
// Each start leaves a picture of the window and what the program wrote in
// `target/tmp/window-shots/<debug|release>/`, for a person to look at. Nothing is played: no file
// is opened, so no sound device is needed.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, SendMessageTimeoutW, SendMessageW, ICON_BIG, SMTO_ABORTIFHUNG,
    WM_CLOSE, WM_ENDSESSION, WM_GETICON, WM_QUERYENDSESSION,
};

const EXE: &str = env!("CARGO_BIN_EXE_latentjam");

/// Asks for what the screen shows of the window, drawn by the graphics card or not; without it
/// such a window comes back black.
const PW_RENDERFULLCONTENT: u32 = 2;

/// A slow machine without a graphics card needs time to start the software drawing.
const WINDOW_WAIT: Duration = Duration::from_secs(90);
const SCAN_WAIT: Duration = Duration::from_secs(60);
const EXIT_WAIT: Duration = Duration::from_secs(30);
/// From "the window is there" (and the library read) to the picture: time for the first frames.
const SETTLE: Duration = Duration::from_secs(3);

/// A window that is drawn has its background, its panels, text and the smoothed edges of
/// letters: dozens of colours. One that is not drawn has one. Anything from a handful up is
/// "drawn"; the picture itself is kept for a person to judge the rest.
const DRAWN_COLOURS: usize = 8;

fn shots_dir() -> PathBuf {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("window-shots")
        .join(profile);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "window-{name}-{}-{}",
        if cfg!(debug_assertions) { "d" } else { "r" },
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One second of silence as a WAV file.
fn silent_wav() -> Vec<u8> {
    const RATE: u32 = 8000;
    let data = vec![0u8; RATE as usize * 2];
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // one channel
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

struct Found {
    pid: u32,
    window: HWND,
}

unsafe extern "system" fn visit(window: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: `lparam` is the `Found` that `window_of` lends for the length of `EnumWindows`.
    let found = unsafe { &mut *(lparam as *mut Found) };
    let mut pid = 0u32;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `window` is the live window Windows is listing; the out-values are valid.
    let wide = unsafe {
        GetWindowThreadProcessId(window, &mut pid);
        IsWindowVisible(window) != 0
            && GetWindowRect(window, &mut rect) != 0
            && rect.right - rect.left >= 200
    };
    if pid == found.pid && wide {
        found.window = window;
        return 0;
    }
    1
}

/// The program's visible window, if it has one yet. Its hidden helper windows are not it.
fn window_of(pid: u32) -> Option<HWND> {
    let mut found = Found {
        pid,
        window: std::ptr::null_mut(),
    };
    // SAFETY: the callback gets a pointer to `found`, which outlives the call.
    unsafe { EnumWindows(Some(visit), &mut found as *mut Found as LPARAM) };
    (!found.window.is_null()).then_some(found.window)
}

fn title_of(window: HWND) -> String {
    let mut text = [0u16; 256];
    // SAFETY: the buffer is as long as said.
    let n = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..n.max(0) as usize])
}

/// The window as the screen shows it: width, height, and rows of blue-green-red-unused bytes,
/// top row first.
fn picture_of(window: HWND) -> (usize, usize, Vec<u8>) {
    // SAFETY: plain drawing calls on a live window; every object made here is let go here, and
    // the pixel buffer is as large as the header says.
    unsafe {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        assert_ne!(GetWindowRect(window, &mut rect), 0);
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        assert!(w > 0 && h > 0, "the window has no size: {w}x{h}");
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let before = SelectObject(memory, bitmap);
        let printed = PrintWindow(window, memory, PW_RENDERFULLCONTENT);
        SelectObject(memory, before);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h; // top row first
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            h as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        assert_ne!(
            printed, 0,
            "Windows would not hand over the window's picture"
        );
        assert_eq!(rows, h, "Windows gave only part of the picture");
        (w as usize, h as usize, pixels)
    }
}

/// A 24-bit BMP: every picture viewer opens it and it needs no library to write.
fn save_bmp(path: &Path, w: usize, h: usize, pixels: &[u8]) {
    let row = (w * 3).div_ceil(4) * 4;
    let mut out = Vec::with_capacity(54 + row * h);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + row * h) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes()); // bottom row first
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let p = (y * w + x) * 4;
            out.extend_from_slice(&pixels[p..p + 3]);
        }
        out.resize(out.len() + row - w * 3, 0);
    }
    std::fs::write(path, out).unwrap();
}

fn colours(pixels: &[u8]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for p in pixels.as_chunks::<4>().0 {
        seen.insert([p[0], p[1], p[2]]);
    }
    seen.len()
}

/// The running program; stopped by force if a check fails before it was closed.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts the program on `home`, waits for the window (and, with `tracks`, for the library to
/// have been read), takes the picture, closes the window and checks the program ended well.
/// Returns the picture.
fn start_look_close(name: &str, home: &Path, theme: &str, tracks: &[&str]) -> Vec<u8> {
    let shots = shots_dir();
    let log_path = shots.join(format!("{name}.log"));
    let log = std::fs::File::create(&log_path).unwrap();
    let child = Command::new(EXE)
        .env("LATENTJAM_HOME", home)
        .env("LATENTJAM_WINDOW", "1100x720")
        .env("LATENTJAM_THEME", theme)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("latentjam.exe starts");
    let mut running = Running(child);
    let said = || std::fs::read_to_string(&log_path).unwrap_or_default();

    let started = Instant::now();
    let window = loop {
        if let Some(window) = window_of(running.0.id()) {
            break window;
        }
        if let Some(status) = running.0.try_wait().unwrap() {
            panic!(
                "{name}: the program ended ({status}) before a window came up:\n{}",
                said()
            );
        }
        assert!(
            started.elapsed() < WINDOW_WAIT,
            "{name}: no window after {WINDOW_WAIT:?}:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    if !tracks.is_empty() {
        // The scan writes what it found when it is done.
        let cache = home.join("cache").join("scan-cache-v1.json");
        let started = Instant::now();
        loop {
            let found = std::fs::read_to_string(&cache).unwrap_or_default();
            if tracks.iter().all(|t| found.contains(t)) {
                break;
            }
            assert!(
                started.elapsed() < SCAN_WAIT,
                "{name}: the library was not read in {SCAN_WAIT:?}; found: {found}\n{}",
                said()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    std::thread::sleep(SETTLE);
    assert!(
        running.0.try_wait().unwrap().is_none(),
        "{name}: the program ended by itself:\n{}",
        said()
    );

    assert_eq!(title_of(window), "LatentJam", "{name}: the window's title");
    // SAFETY: a message with no pointers to a live window.
    let icon = unsafe { SendMessageW(window, WM_GETICON, ICON_BIG as usize, 0) };
    assert_ne!(icon, 0, "{name}: the window has no icon of its own");

    let (w, h, pixels) = picture_of(window);
    save_bmp(&shots.join(format!("{name}.bmp")), w, h, &pixels);
    let seen = colours(&pixels);
    assert!(
        seen >= DRAWN_COLOURS,
        "{name}: the window is not drawn ({seen} colours in {w}x{h}):\n{}",
        said()
    );

    // SAFETY: as above. This is what the cross in the title bar sends.
    assert_ne!(unsafe { PostMessageW(window, WM_CLOSE, 0, 0) }, 0);
    let asked = Instant::now();
    let status = loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            asked.elapsed() < EXIT_WAIT,
            "{name}: still running {EXIT_WAIT:?} after its window was closed:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "{name}: ended with {status}:\n{}", said());
    pixels
}

#[test]
fn the_window_comes_up_is_drawn_and_closes() {
    // No library at all: the first start of a new install.
    let empty_home = scratch("empty");
    let empty = start_look_close("empty-dark", &empty_home, "dark", &[]);

    // A small library, one name not in Latin letters.
    let home = scratch("library");
    let music = home.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let names = ["First song", "Second song", "Песня"];
    for name in names {
        std::fs::write(music.join(format!("{name}.wav")), silent_wav()).unwrap();
    }
    let dirs = lj_core::AppDirs {
        data: home.join("data"),
        cache: home.join("cache"),
    };
    std::fs::create_dir_all(&dirs.data).unwrap();
    assert!(lj_core::library::Library::open(&dirs)
        .add_folder(music)
        .unwrap());
    let dark = start_look_close("library-dark", &home, "dark", &names[..2]);
    let light = start_look_close("library-light", &home, "light", &names[..2]);

    // Three songs listed are not an empty page, and the light theme is not the dark one: the
    // pictures must differ in far more than a blinking cursor would explain (one line of text
    // alone is over a thousand points).
    let differ = |a: &[u8], b: &[u8]| {
        let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
        a.len() != b.len() || a.iter().zip(b).filter(|(x, y)| x[..3] != y[..3]).count() > 1000
    };
    assert!(
        differ(&empty, &dark),
        "the library changed nothing in the window"
    );
    assert!(
        differ(&dark, &light),
        "the light theme looks like the dark one"
    );

    let _ = std::fs::remove_dir_all(&empty_home);
    let _ = std::fs::remove_dir_all(&home);
}

/// The program's hidden window of the given class, if it has made one yet.
fn hidden_window_of(pid: u32, class: &str) -> Option<HWND> {
    let class: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
    let mut window: HWND = std::ptr::null_mut();
    loop {
        // SAFETY: the class name is NUL-terminated; the out-value is valid.
        unsafe {
            window = FindWindowExW(
                std::ptr::null_mut(),
                window,
                class.as_ptr(),
                std::ptr::null(),
            );
            if window.is_null() {
                return None;
            }
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, &mut owner);
            if owner == pid {
                return Some(window);
            }
        }
    }
}

/// Sends what Windows sends and waits for the answer as Windows does: a few seconds, no more.
fn ask(window: HWND, message: u32, wparam: usize) -> Option<usize> {
    /// Windows gives a program about five seconds for each of the two messages.
    const PATIENCE_MS: u32 = 5000;
    let mut answer = 0usize;
    // SAFETY: a message with no pointers in it; `answer` is a valid place for the reply.
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            wparam,
            0,
            SMTO_ABORTIFHUNG,
            PATIENCE_MS,
            &mut answer,
        )
    };
    (sent != 0).then_some(answer)
}

#[test]
fn the_program_saves_when_windows_ends_the_session() {
    let home = scratch("session");
    let log_path = shots_dir().join("session-end.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let child = Command::new(EXE)
        .env("LATENTJAM_HOME", &home)
        .env("LATENTJAM_WINDOW", "1100x720")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("latentjam.exe starts");
    let mut running = Running(child);
    let said = || std::fs::read_to_string(&log_path).unwrap_or_default();
    let pid = running.0.id();

    let started = Instant::now();
    let (window, listener) = loop {
        let both = window_of(pid).zip(hidden_window_of(pid, lj_platform::SESSION_END_WINDOW_CLASS));
        if let Some(both) = both {
            break both;
        }
        assert!(
            running.0.try_wait().unwrap().is_none() && started.elapsed() < WINDOW_WAIT,
            "no window, or nothing listening for the end of the session:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    // "May the session end?" Yes. "It is ending": answered in the time Windows allows, with the
    // save done by then. The program is still there: Windows itself would stop it now.
    assert_eq!(ask(listener, WM_QUERYENDSESSION, 0), Some(1), "{}", said());
    assert!(
        ask(listener, WM_ENDSESSION, 1).is_some(),
        "the save at the end of the session took too long:\n{}",
        said()
    );
    assert!(
        said().contains("Windows is ending the session"),
        "the end of the session went unseen:\n{}",
        said()
    );
    assert!(running.0.try_wait().unwrap().is_none(), "{}", said());

    // A session that goes on after all (this one): the window still closes and the second save
    // on the way out harms nothing.
    // SAFETY: a message with no pointers to a live window.
    assert_ne!(unsafe { PostMessageW(window, WM_CLOSE, 0, 0) }, 0);
    let asked = Instant::now();
    let status = loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            break status;
        }
        assert!(asked.elapsed() < EXIT_WAIT, "still running:\n{}", said());
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "ended with {status}:\n{}", said());
    let _ = std::fs::remove_dir_all(&home);
}
