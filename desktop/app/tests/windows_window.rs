// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The built latentjam.exe is started for real: its window must come up, be drawn, carry the
// program's icon, stay up, and close cleanly when asked the way the title bar's cross asks.
// Once with no library, once with a small one, once in the light theme. One more start is told
// that Windows is ending the session, the way signing out or shutting down tells it.
//
// The window is also started narrow, middling and wide, and once on a screen scaled to 150 %.
// A runner's screen is 1024x768 at 100 %, too small for that, so on GitHub's runners (and only
// there: a person's own screen is left alone) the test asks Windows for a larger screen and for
// the scale, and puts both back. What it got is written to `screen.log` beside the pictures; a
// size or scale the machine would not give is noted there and that one picture is not taken.
//
// Last, what drawing costs is measured for both ways the window can be drawn, through the
// graphics card's interface and by the processor alone: memory, processor time and the time to
// the first drawn frame, at rest and while a song plays. The numbers go to `drawing.log` beside
// the pictures. A runner has no graphics card, so "the card's way" is Windows' software
// stand-in there: the numbers say what a machine without a card gets, not what a card costs.
//
// Each start leaves a picture of the window and what the program wrote in
// `target/tmp/window-shots/<debug|release>/`, for a person to look at. Nothing is heard: the one song played is silence, into nothing; else no file
// is opened, so no sound device is needed.

#![cfg(windows)]

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use lj_app_analysis::backend::{Backend, ChildBackend, Sink, WorkerEvent, WorkerHandle};
use lj_app_analysis::protocol::FromWorker;
use lj_app_analysis::{Analysis, Config};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsW, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplaySettingsW, GetDC, GetDIBits, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, DEVMODEW, DIB_RGB_COLORS, DISP_CHANGE_SUCCESSFUL, DM_PELSHEIGHT,
    DM_PELSWIDTH, MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmShutdown, RmStartSession, CCH_RM_SESSION_KEY,
    RM_PROCESS_INFO, RM_UNIQUE_PROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClientRect, GetForegroundWindow, GetSystemMetrics,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SendMessageTimeoutW, SendMessageW, ShowWindow, SystemParametersInfoW, ICON_BIG,
    SMTO_ABORTIFHUNG, SM_CXSCREEN, SM_CYSCREEN, SW_MAXIMIZE, SW_MINIMIZE, WM_CLOSE, WM_ENDSESSION,
    WM_GETICON, WM_QUERYENDSESSION,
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

/// The window's size in most starts, in the program's own units (points at 100 %): it fits a
/// runner's 1024x768 screen with its title bar.
const USUAL: (u32, u32) = (1000, 720);
/// The other widths looked at: the narrow layout and a wide one.
const NARROW: u32 = 700;
const WIDE: u32 = 1440;
/// The size at 150 %: half as large again on the screen, so it starts lower.
const SCALED: (u32, u32) = (1000, 640);
/// Dots per inch at 100 % and at 150 %.
const DPI_100: u32 = 96;
const DPI_150: u32 = 144;
/// Room for the title bar above the window's own area, in points; a title bar is about 31.
const TITLE_BAR: u32 = 40;

/// The program is started by one test at a time: the tests share the screen, and one of them
/// changes it.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes Windows give this test true sizes in screen dots; without it, on a scaled screen, it
/// gets sizes and pictures shrunk to 100 %.
fn see_real_dots() {
    static ONCE: Once = Once::new();
    // SAFETY: a plain call; it fails harmlessly when the choice was already made.
    ONCE.call_once(|| unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

/// A line for `screen.log` beside the pictures, and for the test's own output.
fn note(text: &str) {
    use std::io::Write;
    eprintln!("[screen] {text}");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(shots_dir().join("screen.log"));
    if let Ok(mut log) = log {
        let _ = writeln!(log, "{text}");
    }
}

fn screen_size() -> (u32, u32) {
    // SAFETY: plain calls.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (w.max(0) as u32, h.max(0) as u32)
}

/// The scale of the main screen right now, in dots per inch.
fn screen_dpi() -> u32 {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: the main screen always exists; the out-values are valid.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    x
}

/// Whether a window whose own area is `size` points at `dpi` fits the screen. Windows makes a
/// new window no larger than the screen, so one that does not fit cannot be checked for size.
fn fits(size: (u32, u32), dpi: u32) -> bool {
    let (w, h) = screen_size();
    size.0 * dpi / DPI_100 <= w && (size.1 + TITLE_BAR) * dpi / DPI_100 <= h
}

/// "Set the screen's scale, counted in steps from the one Windows recommends." The Settings app
/// does it with this; Windows documents no other way that works without signing out.
const SPI_SETLOGICALDPIOVERRIDE: u32 = 0x009F;
/// The steps go 100, 125, 150, 175, 200 % and on; from wherever the recommended one is, 150 %
/// is within this many.
const SCALE_STEPS: std::ops::RangeInclusive<i32> = -4..=4;

/// The screen as the test changed it; put back when dropped.
struct Screen {
    enlarged: bool,
    scaled: bool,
}

impl Screen {
    /// On a GitHub runner: a screen large enough for the wide window, if the machine has one.
    fn prepared() -> Screen {
        let _ = std::fs::remove_file(shots_dir().join("screen.log"));
        let mut screen = Screen {
            enlarged: false,
            scaled: false,
        };
        let (w, h) = screen_size();
        note(&format!("screen {w}x{h}, scale {} dpi", screen_dpi()));
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            note("not a GitHub runner: the screen is left as it is");
            return screen;
        }
        // The smallest size that holds the wide window at 100 % and the scaled one at 150 %.
        let need = (
            WIDE.max(SCALED.0 * DPI_150 / DPI_100),
            (USUAL.1 + TITLE_BAR).max((SCALED.1 + TITLE_BAR) * DPI_150 / DPI_100),
        );
        if w >= need.0 && h >= need.1 {
            return screen;
        }
        let mut best: Option<DEVMODEW> = None;
        for index in 0.. {
            // SAFETY: an all-zero mode with its size set is what the call takes to fill in.
            let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
            mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            // SAFETY: a null name is the main screen; `mode` is valid.
            if unsafe { EnumDisplaySettingsW(std::ptr::null(), index, &mut mode) } == 0 {
                break;
            }
            let enough = mode.dmPelsWidth >= need.0 && mode.dmPelsHeight >= need.1;
            let area = mode.dmPelsWidth * mode.dmPelsHeight;
            if enough
                && mode.dmBitsPerPel == 32
                && best.is_none_or(|b| area < b.dmPelsWidth * b.dmPelsHeight)
            {
                best = Some(mode);
            }
        }
        let Some(mut mode) = best else {
            note(&format!(
                "this machine offers no screen of {}x{} or more",
                need.0, need.1
            ));
            return screen;
        };
        mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
        // SAFETY: a mode Windows itself listed; 0 changes it for now, without saving it.
        let answer = unsafe { ChangeDisplaySettingsW(&mode, 0) };
        screen.enlarged = answer == DISP_CHANGE_SUCCESSFUL;
        std::thread::sleep(Duration::from_secs(1));
        let (w, h) = screen_size();
        note(&format!(
            "asked for {}x{}: answer {answer}, screen now {w}x{h}",
            mode.dmPelsWidth, mode.dmPelsHeight
        ));
        screen
    }

    /// On a GitHub runner: the screen scaled to 150 %. `false` when it could not be had.
    fn scale_to_150(&mut self) -> bool {
        if screen_dpi() == DPI_150 {
            return true;
        }
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            note("not a GitHub runner: the scale is left as it is, no picture at 150 %");
            return false;
        }
        for step in SCALE_STEPS {
            self.scaled = true;
            // SAFETY: a call with numbers only. 1 keeps the scale for the programs started next.
            unsafe {
                SystemParametersInfoW(
                    SPI_SETLOGICALDPIOVERRIDE,
                    step as u32,
                    std::ptr::null_mut(),
                    1,
                )
            };
            std::thread::sleep(Duration::from_millis(500));
            if screen_dpi() == DPI_150 {
                note(&format!(
                    "scale 150 % at step {step} from the recommended one"
                ));
                return true;
            }
        }
        note(&format!(
            "Windows would not scale the screen to 150 %: it is at {} dpi",
            screen_dpi()
        ));
        false
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: calls with numbers only; a null mode is "the saved one".
        unsafe {
            if self.scaled {
                SystemParametersInfoW(SPI_SETLOGICALDPIOVERRIDE, 0, std::ptr::null_mut(), 1);
            }
            if self.enlarged {
                ChangeDisplaySettingsW(std::ptr::null(), 0);
            }
        }
    }
}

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
    silence(1)
}

/// So many seconds of silence as a WAV file.
fn silence(seconds: u32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let data = vec![0u8; (RATE * seconds) as usize * 2];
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
/// top row first. A window's rectangle is wider than what is seen: at the left, right and bottom
/// it has an unseen edge (about 8 dots) for the mouse to catch when resizing, which comes out
/// black in the picture. It is cut off.
fn picture_of(window: HWND) -> (usize, usize, Vec<u8>) {
    picture_if_any(window).expect("Windows would not hand over the window's picture")
}

/// The same; none while Windows has no picture of the window to give.
fn picture_if_any(window: HWND) -> Option<(usize, usize, Vec<u8>)> {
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
        if printed == 0 || rows != h {
            return None;
        }

        let mut seen = rect;
        let known = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut seen as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        ) == 0;
        if !known {
            seen = rect;
        }
        let left = (seen.left - rect.left).clamp(0, w - 1);
        let top = (seen.top - rect.top).clamp(0, h - 1);
        let right = (seen.right - rect.left).clamp(left + 1, w);
        let bottom = (seen.bottom - rect.top).clamp(top + 1, h);
        let mut cut = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
        for y in top..bottom {
            let row = (y * w) as usize * 4;
            cut.extend_from_slice(&pixels[row + left as usize * 4..row + right as usize * 4]);
        }
        Some(((right - left) as usize, (bottom - top) as usize, cut))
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

/// A picture of the window and its width in screen dots.
struct Shot {
    width: usize,
    pixels: Vec<u8>,
}

/// Starts the program on `home` with a window of `size` points, waits for the window (and, with
/// `tracks`, for the library to have been read), takes the picture, closes the window and checks
/// the program ended well. Returns the picture; none, with a note, when the screen cannot hold
/// that size or is not at the scale `dpi`. `open` goes on the command line, as "Open with" in
/// the file manager puts files there.
fn start_look_close(
    name: &str,
    home: &Path,
    theme: &str,
    size: (u32, u32),
    dpi: u32,
    tracks: &[&str],
    open: &[PathBuf],
) -> Option<Shot> {
    if screen_dpi() != dpi {
        note(&format!(
            "{name}: not taken, the screen is not at {dpi} dpi"
        ));
        return None;
    }
    if !fits(size, dpi) {
        let (w, h) = screen_size();
        note(&format!(
            "{name}: not taken, {}x{} points at {dpi} dpi do not fit the {w}x{h} screen",
            size.0, size.1
        ));
        return None;
    }
    let shots = shots_dir();
    let log_path = shots.join(format!("{name}.log"));
    let log = std::fs::File::create(&log_path).unwrap();
    let child = Command::new(EXE)
        .env("LATENTJAM_HOME", home)
        .env("LATENTJAM_WINDOW", format!("{}x{}", size.0, size.1))
        .env("LATENTJAM_THEME", theme)
        .args(open)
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

    // The window is the size it was asked to be, at the screen's scale: its own area, in
    // screen dots, give or take the rounding of a fraction.
    let mut area = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: a live window and a valid out-value.
    let window_dpi = unsafe {
        GetClientRect(window, &mut area);
        GetDpiForWindow(window)
    };
    assert_eq!(window_dpi, dpi, "{name}: the scale the window works at");
    let want = (size.0 * dpi / DPI_100, size.1 * dpi / DPI_100);
    assert!(
        area.right.abs_diff(want.0 as i32) <= 2 && area.bottom.abs_diff(want.1 as i32) <= 2,
        "{name}: asked for {}x{} points at {dpi} dpi ({}x{} dots), the window is {}x{}",
        size.0,
        size.1,
        want.0,
        want.1,
        area.right,
        area.bottom
    );

    let (w, h, pixels) = picture_of(window);
    note(&format!(
        "{name}: {}x{} points at {dpi} dpi, picture {w}x{h}",
        size.0, size.1
    ));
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
    Some(Shot { width: w, pixels })
}

#[test]
fn the_window_comes_up_is_drawn_and_closes() {
    let _one = one_at_a_time();
    see_real_dots();
    let mut screen = Screen::prepared();
    let look = |name: &str, home: &Path, theme: &str, size, dpi, tracks: &[&str]| {
        start_look_close(name, home, theme, size, dpi, tracks, &[])
    };
    let at_start = screen_dpi();

    // No library at all: the first start of a new install.
    let empty_home = scratch("empty");
    let empty = look("empty-dark", &empty_home, "dark", USUAL, at_start, &[]);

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
    let read = &names[..2];
    let dark = look("library-dark", &home, "dark", USUAL, at_start, read);
    let light = look("library-light", &home, "light", USUAL, at_start, read);

    // Three songs listed are not an empty page, and the light theme is not the dark one: the
    // pictures must differ in far more than a blinking cursor would explain (one line of text
    // alone is over a thousand points).
    let differ = |a: &Shot, b: &Shot| {
        let (a, b) = (a.pixels.as_chunks::<4>().0, b.pixels.as_chunks::<4>().0);
        a.len() != b.len() || a.iter().zip(b).filter(|(x, y)| x[..3] != y[..3]).count() > 1000
    };
    // The usual size fits the smallest screen a runner has; a smaller one is noted, not checked.
    if let (Some(empty), Some(dark), Some(light)) = (&empty, &dark, &light) {
        assert!(
            differ(empty, dark),
            "the library changed nothing in the window"
        );
        assert!(
            differ(dark, light),
            "the light theme looks like the dark one"
        );
    }

    // Two playlists opened with the program, written the ways Windows programs write them: the
    // report of what was found in them is over the list. One is UTF-8 with a full path in
    // backslashes, a row relative to the playlist, a `file:` address and a song that is not
    // there; the other, with a Cyrillic name of its own, is in the Cyrillic code page of older
    // programs (Windows-1251).
    let lists = home.join("Lists");
    std::fs::create_dir_all(&lists).unwrap();
    let full = |name: &str| home.join("music").join(format!("{name}.wav"));
    let address: String = full("Песня")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let road = lists.join("Road.m3u8");
    std::fs::write(
        &road,
        format!(
            "#EXTM3U\r\n{}\r\n..\\music\\Second song.wav\r\nfile:///{address}\r\n\
             D:\\Gone\\Missing.mp3\r\n",
            full("First song").display()
        ),
    )
    .unwrap();
    let old = lists.join("Старое.m3u");
    // "..\music\Песня.wav" in Windows-1251.
    let mut row = b"..\\music\\".to_vec();
    row.extend([0xCF, 0xE5, 0xF1, 0xED, 0xFF]);
    row.extend(b".wav\r\n");
    std::fs::write(&old, row).unwrap();
    let import = start_look_close(
        "import-dark",
        &home,
        "dark",
        USUAL,
        at_start,
        read,
        &[road, old],
    );
    if let (Some(import), Some(dark)) = (&import, &dark) {
        assert!(
            differ(import, dark),
            "two playlists opened with the program changed nothing in the window"
        );
        let said = std::fs::read_to_string(shots_dir().join("import-dark.log")).unwrap();
        assert!(
            !said.contains("not read"),
            "a playlist was not read:\n{said}"
        );
    }

    // Narrow and wide, both themes: the layout at its other widths.
    for theme in ["dark", "light"] {
        let usual = if theme == "dark" { &dark } else { &light };
        for width in [NARROW, WIDE] {
            let name = format!("library-{theme}-{width}");
            let shot = look(&name, &home, theme, (width, USUAL.1), at_start, read);
            if let (Some(shot), Some(usual)) = (&shot, usual) {
                assert_eq!(
                    shot.width.cmp(&usual.width),
                    width.cmp(&USUAL.0),
                    "{name}: {} dots wide beside {} at the usual size",
                    shot.width,
                    usual.width
                );
            }
        }
    }

    // The same program on a screen at 150 %: everything half as large again, and sharp.
    if at_start == DPI_100 && screen.scale_to_150() {
        for theme in ["dark", "light"] {
            let name = format!("library-{theme}-150");
            look(&name, &home, theme, SCALED, DPI_150, read);
        }
    }
    drop(screen);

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
    let _one = one_at_a_time();
    let home = scratch("session");
    let log_path = shots_dir().join("session-end.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let child = Command::new(EXE)
        .env("LATENTJAM_HOME", &home)
        .env("LATENTJAM_WINDOW", format!("{}x{}", USUAL.0, USUAL.1))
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

/// The system's Restart Manager, which the installer (Inno Setup) uses to find the programs that
/// hold a file it is to replace and to ask them to close.
struct RestartManager(u32);

impl RestartManager {
    fn session() -> RestartManager {
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: valid places for the session's number and key.
        let status = unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) };
        assert_eq!(status, 0, "RmStartSession");
        RestartManager(session)
    }

    fn for_file(path: &str) -> RestartManager {
        let manager = RestartManager::session();
        let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let files = [path.as_ptr()];
        // SAFETY: one NUL-terminated path, alive for the call; no processes and no services.
        let status = unsafe {
            RmRegisterResources(
                manager.0,
                1,
                files.as_ptr(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            )
        };
        assert_eq!(status, 0, "RmRegisterResources");
        manager
    }

    /// Has the system ask these processes to close, as an installer has it ask, without force: the
    /// system's answer. These alone, by their numbers, and not whoever holds the file: a program
    /// that only looks at it for a moment would be closed with them. On GitHub's machines that was
    /// now and then the one they are run by (`provjobd.exe`), and the machine was lost.
    fn ask_to_close(holders: &[Holder]) -> u32 {
        let manager = RestartManager::session();
        let processes: Vec<_> = holders.iter().map(|h| h.process).collect();
        // SAFETY: as many processes as said, alive for the call; no files and no services.
        let status = unsafe {
            RmRegisterResources(
                manager.0,
                0,
                std::ptr::null(),
                processes.len() as u32,
                processes.as_ptr(),
                0,
                std::ptr::null(),
            )
        };
        assert_eq!(status, 0, "RmRegisterResources");
        // SAFETY: a session of ours; no flags (nothing by force) and no progress callback.
        unsafe { RmShutdown(manager.0, 0, None) }
    }

    /// The processes that hold the file, or held it when this session closed them.
    fn holders(&self) -> Vec<Holder> {
        let mut list = [RM_PROCESS_INFO::default(); 16];
        let (mut needed, mut count, mut reasons) = (0u32, list.len() as u32, 0u32);
        // SAFETY: the list is as long as said; the other places are valid.
        let status = unsafe {
            RmGetList(
                self.0,
                &mut needed,
                &mut count,
                list.as_mut_ptr(),
                &mut reasons,
            )
        };
        assert_eq!(status, 0, "RmGetList");
        list[..count as usize].iter().map(Holder::of).collect()
    }

    /// The program's own processes among the holders. Another program that only looks at the
    /// file (an antivirus, the system's own services) gets a few seconds to let it go; whether
    /// it did or not is written down, with its name.
    fn own_holders(&self, when: &str) -> Vec<Holder> {
        let started = Instant::now();
        let mut told = false;
        loop {
            let (own, others): (Vec<_>, Vec<_>) =
                self.holders().into_iter().partition(Holder::is_ours);
            if !others.is_empty() && !told {
                note(&format!("{when}: held by another program too: {others:?}"));
                told = true;
            }
            if others.is_empty() || started.elapsed() > Duration::from_secs(5) {
                if told {
                    note(&format!(
                        "{when}: after {} ms the others are {others:?}",
                        started.elapsed().as_millis()
                    ));
                }
                return own;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A process that holds a file, with what tells who it is.
struct Holder {
    /// The process as the system tells it from a later one with the same number.
    process: RM_UNIQUE_PROCESS,
    pid: u32,
    /// 1 has a main window, 2 another window, 3 is a service, 4 the Explorer, 5 a console
    /// program (as a debug build is), 0 is one that can only be ended by force.
    kind: i32,
    /// What the system calls it.
    name: String,
    /// The program it runs; none when the system does not tell (it has ended, or is protected).
    image: Option<String>,
    /// The process that started it (this test is one of them).
    parent: Option<u32>,
    /// How long ago it started.
    age_ms: Option<u128>,
}

impl PartialEq for Holder {
    fn eq(&self, other: &Holder) -> bool {
        let id = |h: &Holder| {
            let started = h.process.ProcessStartTime;
            (h.pid, started.dwHighDateTime, started.dwLowDateTime)
        };
        id(self) == id(other)
    }
}

impl std::fmt::Debug for Holder {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Holder")
            .field("pid", &self.pid)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("image", &self.image)
            .field("parent", &self.parent)
            .field("age_ms", &self.age_ms)
            .finish()
    }
}

impl Holder {
    fn of(info: &RM_PROCESS_INFO) -> Holder {
        let text = |w: &[u16]| {
            let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
            String::from_utf16_lossy(&w[..end])
        };
        let pid = info.Process.dwProcessId;
        let started = info.Process.ProcessStartTime;
        // In hundreds of nanoseconds since 1601; the clock here counts from 1970.
        let started = (u64::from(started.dwHighDateTime) << 32) | u64::from(started.dwLowDateTime);
        let started = Duration::from_micros(started / 10)
            .checked_sub(Duration::from_secs(11_644_473_600))
            .map(|d| std::time::UNIX_EPOCH + d);
        Holder {
            process: info.Process,
            pid,
            kind: info.ApplicationType,
            name: text(&info.strAppName),
            image: image_of(pid),
            parent: parent_of(pid),
            age_ms: started
                .and_then(|s| s.elapsed().ok())
                .map(|age| age.as_millis()),
        }
    }

    /// Runs the program under test. One whose program is not told counts as ours: it is to be
    /// explained, not passed over.
    fn is_ours(&self) -> bool {
        self.image
            .as_deref()
            .is_none_or(|image| image.eq_ignore_ascii_case(EXE))
    }
}

/// The path of the program a process runs.
fn image_of(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: plain numbers in, a handle out that is closed once; the buffer is as long as said.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let told = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        told.then(|| String::from_utf16_lossy(&path[..len as usize]))
    }
}

/// The process that started `pid`, while the system lists it.
fn parent_of(pid: u32) -> Option<u32> {
    // SAFETY: an all-zero entry is a valid value of that plain struct, its size is set as the
    // calls want it, and the list's handle is closed once.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(list, &mut entry) != 0;
        let mut parent = None;
        while more && parent.is_none() {
            if entry.th32ProcessID == pid {
                parent = Some(entry.th32ParentProcessID);
            }
            more = Process32NextW(list, &mut entry) != 0;
        }
        CloseHandle(list);
        parent
    }
}

impl Drop for RestartManager {
    fn drop(&mut self) {
        // SAFETY: a session of ours, ended once.
        unsafe { RmEndSession(self.0) };
    }
}

/// A newer version installed over the running one: the installer has the system ask the program
/// and its analysis process to close, without force. Both save and end, so the file is free.
#[test]
fn the_program_makes_way_for_an_installer() {
    let _one = one_at_a_time();
    let home = scratch("update");
    let log = shots_dir().join("update.log");
    let mut running = start_on(&home, &log, &[], false);
    window_within(&mut running, "the program to be updated", &log);
    let build = lj_app_analysis::protocol::build_identity(Some(Path::new(EXE)));
    let mut worker = Running(
        Command::new(EXE)
            .arg(lj_app_analysis::WORKER_ARG)
            .env(lj_app_analysis::protocol::APP_BUILD_ENV, build)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the analysis process starts"),
    );
    // Held open: the process is to end because it is asked, not because its input closed.
    let input = worker.0.stdin.take();
    let class = lj_platform::SESSION_END_WINDOW_CLASS;
    let started = Instant::now();
    while hidden_window_of(running.0.id(), class).is_none()
        || hidden_window_of(worker.0.id(), class).is_none()
    {
        assert!(
            running.0.try_wait().unwrap().is_none()
                && worker.0.try_wait().unwrap().is_none()
                && started.elapsed() < WINDOW_WAIT,
            "one of the two is gone, or does not listen:\n{}",
            said_in(&log)
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let manager = RestartManager::for_file(EXE);
    let holders = manager.own_holders("an installer finds");
    for pid in [running.0.id(), worker.0.id()] {
        assert!(
            holders.iter().any(|h| h.pid == pid && h.is_ours()),
            "{pid}: {holders:?}"
        );
    }
    let asked = Instant::now();
    let status = RestartManager::ask_to_close(&holders);
    let took = asked.elapsed();
    note(&format!(
        "an installer asks: {holders:?} answered {status} after {} ms",
        took.as_millis()
    ));
    assert_eq!(
        status,
        0,
        "not all closed after {took:?}: {holders:?}\n{}",
        said_in(&log)
    );
    for (process, what) in [(&mut running, "the program"), (&mut worker, "the worker")] {
        let ended = process.0.try_wait().unwrap();
        assert!(
            ended.is_some_and(|s| s.success()),
            "{what}: {ended:?}\n{}",
            said_in(&log)
        );
    }
    assert!(
        said_in(&log).contains("an installer asks the program to close"),
        "{}",
        said_in(&log)
    );
    // Asked anew: a session goes on listing the programs it closed itself (it could start them
    // again), as this one does.
    drop(manager);
    assert_eq!(
        RestartManager::for_file(EXE).own_holders("the program has ended"),
        [],
        "the program's file is free"
    );
    drop(input);
    let _ = std::fs::remove_dir_all(&home);
}

/// What the analysis process said, as the app's scheduler heard it.
#[derive(Default)]
struct Heard {
    /// How many processes were started.
    started: usize,
    said: Vec<WorkerEvent>,
}

impl Heard {
    /// The songs started, in order.
    fn songs(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.said.iter().filter_map(|e| match e {
            WorkerEvent::Message(FromWorker::Started { id }) => Some(id.as_str()),
            _ => None,
        })
    }

    /// The song under way: the last one started, if its end was not heard yet.
    fn under_way(&self) -> Option<&str> {
        self.songs().next_back().filter(|s| !self.finished(s))
    }

    /// Also said of a song that is given up in the middle because the process is to end.
    fn finished(&self, song: &str) -> bool {
        self.said
            .iter()
            .any(|e| matches!(e, WorkerEvent::Message(FromWorker::Finished { id }) if id == song))
    }

    fn finished_count(&self) -> usize {
        self.said
            .iter()
            .filter(|e| matches!(e, WorkerEvent::Message(FromWorker::Finished { .. })))
            .count()
    }

    /// Analysed before this process, still to do, remembered as failed.
    fn planned(&self) -> Option<(usize, usize, Vec<String>)> {
        self.said.iter().find_map(|e| match e {
            WorkerEvent::Message(FromWorker::Planned {
                analysed,
                to_do,
                failed,
                ..
            }) => Some((*analysed, *to_do, failed.clone())),
            _ => None,
        })
    }

    fn ended(&self) -> Option<bool> {
        self.said.iter().find_map(|e| match e {
            WorkerEvent::Exited { clean } => Some(*clean),
            _ => None,
        })
    }
}

/// The app's own way of starting the analysis process, listened to.
struct Listening {
    program: ChildBackend,
    heard: Arc<Mutex<Heard>>,
}

impl Backend for Listening {
    fn spawn(&mut self, mut sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        self.heard.lock().unwrap().started += 1;
        let heard = Arc::clone(&self.heard);
        self.program.spawn(Box::new(move |event| {
            heard.lock().unwrap().said.push(event.clone());
            sink(event);
        }))
    }
}

/// The app's analysis scheduler with the real program as its analysis process, on `songs`. One
/// worker, so one song at a time; nothing is saved until the process ends, so what is found
/// saved afterwards was saved because it was asked to end.
fn analyse(data: &Path, songs: &Arc<[lj_core::Track]>) -> (Analysis, Arc<Mutex<Heard>>) {
    let build = lj_app_analysis::protocol::build_identity(Some(Path::new(EXE)));
    let heard = Arc::new(Mutex::new(Heard::default()));
    let analysis = Analysis::start(Config {
        data_dir: data.to_path_buf(),
        models_dir: Some(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../androidApp/src/main/assets/ml"),
        ),
        backend: Box::new(Listening {
            program: ChildBackend::new(
                EXE.into(),
                vec![lj_app_analysis::WORKER_ARG.into()],
                vec![(lj_app_analysis::protocol::APP_BUILD_ENV.into(), build)],
            ),
            heard: Arc::clone(&heard),
        }),
        workers: 1,
        memory: None,
        power: Box::new(|| None),
        power_every: Duration::from_secs(30),
        linger: Duration::from_secs(60),
        restart_delay: Duration::from_millis(200),
        save_every_ms: Some(3_600_000),
        track_limit: lj_app_analysis::limit::TRACK_LIMIT,
    });
    // A pause of an earlier start is remembered.
    analysis.set_paused(false);
    analysis.set_library(Arc::clone(songs), [], true);
    (analysis, heard)
}

/// Waits for `found` in what was heard, as long as for a window.
fn hear<T>(heard: &Mutex<Heard>, what: &str, found: impl Fn(&Heard) -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        let now = heard.lock().unwrap();
        if let Some(found) = found(&now) {
            return found;
        }
        assert!(started.elapsed() < WINDOW_WAIT, "{what}: {:?}", now.said);
        drop(now);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A newer version installed while long songs are being analysed: the analysis process ends when
/// the system asks it to, in the time the system gives; what it had done is saved; the song it
/// was in the middle of is neither lost nor held against the file, and is analysed next time.
///
/// Asked twice: at full speed, wherever the work happens to be, and with the work surely between
/// two windows of one song. The app's side is its scheduler, here in the test, which is told
/// nothing: to it the process ends out of the blue, as when it is closed before the app is.
#[test]
fn an_installer_in_the_middle_of_a_song_costs_only_that_song() {
    let _one = one_at_a_time();
    let home = scratch("update-song");
    let (data, music) = (home.join("data"), home.join("music"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&music).unwrap();

    // Twenty minutes of noise (silence would have no sound to describe), under many names: more
    // songs than are analysed by the time the installer is answered.
    const MINUTES: u32 = 20;
    const SONGS: usize = 150;
    let mut wav = silence(MINUTES * 60);
    let mut noise = 0x9E37_79B9u32;
    for sample in wav[44..].as_chunks_mut::<2>().0 {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        *sample = ((noise as i16) / 8).to_le_bytes();
    }
    let first = music.join("Long 000.wav");
    std::fs::write(&first, &wav).unwrap();
    let songs: Arc<[lj_core::Track]> = (0..SONGS)
        .map(|n| {
            let path = music.join(format!("Long {n:03}.wav"));
            if n > 0 {
                std::fs::hard_link(&first, &path).unwrap();
            }
            let tags = lj_core::TagInfo {
                duration_ms: u64::from(MINUTES) * 60_000,
                ..Default::default()
            };
            lj_core::Track::from_tags(path, tags, wav.len() as u64, 1)
        })
        .collect();
    drop(wav);

    // Has the system ask, as the installer does, and checks what is true however the work stood.
    let install = |analysis: &Analysis, heard: &Mutex<Heard>, when: &str| {
        let manager = RestartManager::for_file(EXE);
        let holders = manager.own_holders(when);
        assert_eq!(
            holders.len(),
            1,
            "{when}: the analysis process alone; this test is process {}, the app started {} \
             analysis process(es): {holders:#?}",
            std::process::id(),
            heard.lock().unwrap().started
        );
        let asked = Instant::now();
        let status = RestartManager::ask_to_close(&holders);
        note(&format!(
            "an installer asks {when}: {holders:?} answered {status} after {} ms",
            asked.elapsed().as_millis()
        ));
        assert_eq!(status, 0, "{when}: it did not end in time");
        assert!(hear(heard, "its end", Heard::ended), "{when}: ended badly");
        // Well past the pause before a crashed process is started again: none is, or it would
        // hold the file the installer is replacing.
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(heard.lock().unwrap().started, 1, "{when}: started again");
        drop(manager);
        assert_eq!(
            RestartManager::for_file(EXE).own_holders(when),
            [],
            "{when}: the program's file is free"
        );
        analysis.shutdown();
        assert_eq!(analysis.status().failures, [], "{when}");
        let state = std::fs::read_to_string(data.join("analysis_desktop.json")).unwrap();
        assert!(state.contains(r#""strikes":{}"#), "{when}: {state}");
    };

    // At full speed.
    let (analysis, heard) = analyse(&data, &songs);
    let done = hear(&heard, "two songs", |h| {
        Some(h.finished_count()).filter(|&n| n >= 2)
    });
    install(&analysis, &heard, "at full speed");

    // The next start finds the finished songs analysed and all others still to do.
    let (analysis, heard) = analyse(&data, &songs);
    let (saved, to_do, failed) = hear(&heard, "the plan", Heard::planned);
    assert!(saved >= done, "{saved} songs saved of {done} finished");
    assert!(to_do > 0, "every song was done before the installer asked");
    assert_eq!((saved + to_do, failed), (SONGS, vec![]));

    // Between two windows of one song: the pass is paused while a song is under way. A song that
    // was in its last window ends all the same; then the next one is tried.
    let halved = loop {
        let song = hear(&heard, "a song under way", |h| {
            h.under_way().map(str::to_owned)
        });
        analysis.set_paused(true);
        // Far longer than one window takes.
        std::thread::sleep(Duration::from_secs(2));
        if !heard.lock().unwrap().finished(&song) {
            break song;
        }
        analysis.set_paused(false);
    };
    let done = saved + heard.lock().unwrap().finished_count();
    install(&analysis, &heard, "in the middle of a song");

    let (analysis, heard) = analyse(&data, &songs);
    let (saved, to_do, failed) = hear(&heard, "the plan", Heard::planned);
    assert_eq!((saved, to_do, failed), (done, SONGS - done, vec![]));
    // The song it was in the middle of comes first, and now to its end.
    let next = hear(&heard, "a song", |h| h.songs().next().map(str::to_owned));
    assert_eq!(next, halved);
    hear(&heard, "its end", |h| h.finished(&halved).then_some(()));
    analysis.shutdown();
    assert_eq!(analysis.status().failures, []);
    let _ = std::fs::remove_dir_all(&home);
}

/// A line for `instance.log` beside the pictures, and for the test's own output.
fn note_instance(text: &str) {
    use std::io::Write;
    eprintln!("[instance-test] {text}");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(shots_dir().join("instance.log"));
    if let Ok(mut log) = log {
        let _ = writeln!(log, "{text}");
    }
}

/// Starts the program on `home`, silent, with `open` on the command line; what it says goes to
/// `log`. `alone`: with `LATENTJAM_NEW_INSTANCE=1`.
fn start_on(home: &Path, log: &Path, open: &[&Path], alone: bool) -> Running {
    let mut command = Command::new(EXE);
    command
        .env("LATENTJAM_HOME", home)
        .env("LATENTJAM_WINDOW", format!("{}x{}", USUAL.0, USUAL.1))
        .env("LATENTJAM_THEME", "dark")
        .env("LATENTJAM_AUDIO_OUTPUT", "null")
        .env_remove(lj_platform::instance::NEW_INSTANCE_ENV)
        .args(open)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(log).unwrap());
    if alone {
        command.env(lj_platform::instance::NEW_INSTANCE_ENV, "1");
    }
    Running(command.spawn().expect("latentjam.exe starts"))
}

fn said_in(log: &Path) -> String {
    std::fs::read_to_string(log).unwrap_or_default()
}

/// The window of a start that is to have one.
fn window_within(running: &mut Running, what: &str, log: &Path) -> HWND {
    let started = Instant::now();
    loop {
        if let Some(window) = window_of(running.0.id()) {
            return window;
        }
        assert!(
            running.0.try_wait().unwrap().is_none() && started.elapsed() < WINDOW_WAIT,
            "{what}: no window:\n{}",
            said_in(log)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for a start that is to end by itself with success; how long it took.
fn ends_well(running: &mut Running, what: &str, logs: &[&Path]) -> Duration {
    let started = Instant::now();
    loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "{what}: ended with {status}:\n{}",
                logs.iter().map(|l| said_in(l)).collect::<String>()
            );
            return started.elapsed();
        }
        assert!(
            window_of(running.0.id()).is_none(),
            "{what}: got a window of its own:\n{}",
            logs.iter().map(|l| said_in(l)).collect::<String>()
        );
        assert!(
            started.elapsed() < EXIT_WAIT,
            "{what}: still running after {EXIT_WAIT:?}:\n{}",
            logs.iter().map(|l| said_in(l)).collect::<String>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How many later starts the copy that wrote `log` says it took.
fn taken_in(log: &Path) -> usize {
    said_in(log).matches("a later start handed over").count()
}

/// Waits until the copy that wrote `log` has taken `count` later starts.
fn taken_within(log: &Path, count: usize, what: &str) {
    let started = Instant::now();
    while taken_in(log) < count {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{what}: the running copy did not take it:\n{}",
            said_in(log)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn is_in_front(window: HWND) -> bool {
    // SAFETY: a plain call.
    unsafe { GetForegroundWindow() == window }
}

fn close_and_end(running: &mut Running, window: HWND, what: &str, log: &Path) {
    // SAFETY: a message with no pointers to a live window.
    assert_ne!(unsafe { PostMessageW(window, WM_CLOSE, 0, 0) }, 0);
    let asked = Instant::now();
    loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "{what}: ended with {status}:\n{}",
                said_in(log)
            );
            return;
        }
        assert!(
            asked.elapsed() < EXIT_WAIT,
            "{what}: still running:\n{}",
            said_in(log)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts the program where `window.txt` in `data` says, waits until it is at rest, lets `then` do
/// something to the window and closes it; the window's top-left pixel as it came up.
fn open_where_it_was(home: &Path, log: &Path, what: &str, then: impl FnOnce(HWND)) -> (i32, i32) {
    let mut running = Running(
        Command::new(EXE)
            .env("LATENTJAM_HOME", home)
            .env_remove("LATENTJAM_WINDOW")
            .env("LATENTJAM_AUDIO_OUTPUT", "null")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(log).unwrap())
            .spawn()
            .expect("latentjam.exe starts"),
    );
    let window = window_within(&mut running, what, log);
    std::thread::sleep(SETTLE);
    let mut at = RECT::default();
    // SAFETY: a live window and a valid out-value.
    assert_ne!(unsafe { GetWindowRect(window, &mut at) }, 0, "{what}");
    then(window);
    close_and_end(&mut running, window, what, log);
    (at.left, at.top)
}

/// The window comes back to the pixel it was at, start after start; a maximised one to its
/// ordinary place; one whose screen is gone to the main screen.
#[test]
fn the_window_comes_back_where_it_was() {
    let _one = one_at_a_time();
    see_real_dots();
    let dpi = screen_dpi();
    if !fits((900, 600 + TITLE_BAR), dpi) {
        eprintln!("the screen is too small for a window with room around it: not checked");
        return;
    }
    let home = scratch("place");
    let log = shots_dir().join("place.log");
    let file = home.join("data").join("window.txt");
    std::fs::create_dir_all(home.join("data")).unwrap();
    let kept = || std::fs::read_to_string(&file).unwrap();

    let logical = |pixels: i32| pixels as f32 * DPI_100 as f32 / dpi as f32;
    let place = format!("900.{dpi:03}x600{:+.3}{:+.3}", logical(61), logical(35));
    std::fs::write(&file, &place).unwrap();
    for start in ["the first start", "the second start"] {
        assert_eq!(open_where_it_was(&home, &log, start, |_| ()), (61, 35));
        assert_eq!(kept(), place, "{start}");
    }

    open_where_it_was(&home, &log, "maximised", |window| {
        // SAFETY: a plain call on a live window.
        unsafe { ShowWindow(window, SW_MAXIMIZE) };
        std::thread::sleep(SETTLE);
    });
    assert_eq!(kept(), place, "maximised");

    // As the version before wrote it, on a screen that is gone.
    std::fs::write(&file, "900x600+30000+20000").unwrap();
    let (x, y) = open_where_it_was(&home, &log, "a screen that is gone", |_| ());
    let (w, h) = screen_size();
    assert!(
        (0..w as i32).contains(&x) && (0..h as i32).contains(&y),
        "opened at {x}, {y}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// One running copy per data folder, through the real program and the real named pipe: a second
/// start with a file hands it to the running window and ends with success, without a window of
/// its own; a start without files brings a minimised window back; a start asked to run alone
/// hands its file over too when the data folder is the running copy's, and gets its own window
/// on a folder of its own. What cannot be required of a test machine (whether Windows lets the
/// window take the front; what a start does in the moment the first copy is ending) is written
/// to `instance.log` for a person to read.
#[test]
fn a_second_start_goes_to_the_running_window() {
    let _one = one_at_a_time();
    see_real_dots();
    let shots = shots_dir();
    let _ = std::fs::remove_file(shots.join("instance.log"));
    let home = scratch("second");
    let song = home.join("Handed over.wav");
    std::fs::write(&song, silence(20)).unwrap();
    let data = home.join("home");

    let first_log = shots.join("instance-first.log");
    let mut first = start_on(&data, &first_log, &[], false);
    let window = window_within(&mut first, "the first start", &first_log);
    std::thread::sleep(SETTLE);
    let (_, _, before) = picture_of(window);

    // A second start with a file.
    let second_log = shots.join("instance-second.log");
    let mut second = start_on(&data, &second_log, &[&song], false);
    let took = ends_well(&mut second, "the second start", &[&second_log, &first_log]);
    taken_within(&first_log, 1, "the second start");
    assert!(
        said_in(&first_log).contains("handed over 1 path(s), 1 usable"),
        "the file did not arrive whole:\n{}",
        said_in(&first_log)
    );
    std::thread::sleep(SETTLE);
    assert!(
        first.0.try_wait().unwrap().is_none(),
        "the first copy ended:\n{}",
        said_in(&first_log)
    );
    let (w, h, after) = picture_of(window);
    save_bmp(&shots.join("second-start.bmp"), w, h, &after);
    note_instance(&format!(
        "a second start with a file: ended with success after {} ms; the first window's picture changed: {}; the first window is in front: {}",
        took.as_millis(),
        before != after,
        is_in_front(window)
    ));

    // A start without files, while the window is minimised: the window comes back.
    // SAFETY: plain calls on a live window.
    unsafe { ShowWindow(window, SW_MINIMIZE) };
    std::thread::sleep(Duration::from_secs(1));
    // SAFETY: as above.
    assert_ne!(unsafe { IsIconic(window) }, 0, "the window was minimised");
    let third_log = shots.join("instance-third.log");
    let mut third = start_on(&data, &third_log, &[], false);
    let took = ends_well(
        &mut third,
        "a start without files",
        &[&third_log, &first_log],
    );
    taken_within(&first_log, 2, "a start without files");
    let asked = Instant::now();
    // SAFETY: as above.
    while unsafe { IsIconic(window) } != 0 {
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "the minimised window did not come back:\n{}",
            said_in(&first_log)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(1));
    note_instance(&format!(
        "a start without files, the window minimised: ended with success after {} ms; the window came back after {} ms; it is in front: {}",
        took.as_millis(),
        asked.elapsed().as_millis().saturating_sub(1000),
        is_in_front(window)
    ));

    // A start asked to run alone on the same data folder may not use it while the first copy
    // does (two copies would write over each other's files): its file goes to the first copy,
    // and it ends with success without a window.
    let same_log = shots.join("instance-alone-same.log");
    let mut same = start_on(&data, &same_log, &[&song], true);
    ends_well(
        &mut same,
        "a start asked to run alone on the same data folder",
        &[&same_log, &first_log],
    );
    taken_within(
        &first_log,
        3,
        "a start asked to run alone on the same data folder",
    );

    // A start asked to run alone on a data folder of its own: its own window, nothing handed
    // over.
    let alone_log = shots.join("instance-alone.log");
    let mut alone = start_on(&home.join("other-home"), &alone_log, &[&song], true);
    let alone_window = window_within(&mut alone, "a start asked to run alone", &alone_log);
    assert_ne!(alone_window, window);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(taken_in(&first_log), 3, "{}", said_in(&first_log));
    close_and_end(
        &mut alone,
        alone_window,
        "a start asked to run alone",
        &alone_log,
    );
    close_and_end(&mut first, window, "the first start", &first_log);

    // A start in the moment the first copy is ending (its window was just closed). Nothing is
    // required but that it neither hangs nor fails: it is written down what it did.
    for delay in [0u64, 50, 200, 1000] {
        let ending_log = shots.join(format!("instance-ending-{delay}.log"));
        let late_log = shots.join(format!("instance-late-{delay}.log"));
        let mut ending = start_on(&data, &ending_log, &[], false);
        let ending_window = window_within(&mut ending, "a copy to end", &ending_log);
        std::thread::sleep(SETTLE);
        // SAFETY: a message with no pointers to a live window.
        assert_ne!(unsafe { PostMessageW(ending_window, WM_CLOSE, 0, 0) }, 0);
        let closed = Instant::now();
        std::thread::sleep(Duration::from_millis(delay));
        let mut late = start_on(&data, &late_log, &[&song], false);
        let mut ended_after = None;
        let did = loop {
            if ended_after.is_none() && ending.0.try_wait().unwrap().is_some() {
                ended_after = Some(closed.elapsed());
            }
            if let Some(status) = late.0.try_wait().unwrap() {
                break format!(
                    "ended with {status} after {} ms without a window; the ending copy says it took {} start(s): the file is lost",
                    closed.elapsed().as_millis(),
                    taken_in(&ending_log)
                );
            }
            if let Some(late_window) = window_of(late.0.id()) {
                let after = closed.elapsed();
                close_and_end(&mut late, late_window, "a late start", &late_log);
                break format!(
                    "got its own window after {} ms; the ending copy says it took {} start(s)",
                    after.as_millis(),
                    taken_in(&ending_log)
                );
            }
            assert!(
                closed.elapsed() < WINDOW_WAIT,
                "a late start neither ended nor got a window:\n{}\n{}",
                said_in(&late_log),
                said_in(&ending_log)
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let asked = Instant::now();
        while ended_after.is_none() {
            if ending.0.try_wait().unwrap().is_some() {
                ended_after = Some(closed.elapsed());
            }
            assert!(
                asked.elapsed() < EXIT_WAIT,
                "the closed copy still runs:\n{}",
                said_in(&ending_log)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        note_instance(&format!(
            "a start {delay} ms after the window was closed (the closed copy ended after {} ms): {did}",
            ended_after.unwrap().as_millis()
        ));
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// What the program holds and has used so far.
struct Cost {
    /// Memory that is the program's alone, in megabytes: what Task Manager calls "commit".
    private_mb: f64,
    /// Memory of it that is in the machine's chips right now, in megabytes.
    working_mb: f64,
    /// Processor time used since the start, all threads together, in seconds.
    cpu_s: f64,
}

fn cost_of(program: &Child) -> Cost {
    let handle = program.as_raw_handle();
    let hundred_ns =
        |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64;
    // SAFETY: the handle is the live child's; the out-values are valid and as large as said.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        memory.cb = size;
        let asked = GetProcessMemoryInfo(
            handle,
            (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        );
        assert_ne!(asked, 0, "Windows would not tell the program's memory");
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        GetProcessTimes(handle, &mut made, &mut ended, &mut kernel, &mut user);
        const MB: f64 = 1024.0 * 1024.0;
        Cost {
            private_mb: memory.PrivateUsage as f64 / MB,
            working_mb: memory.WorkingSetSize as f64 / MB,
            cpu_s: (hundred_ns(kernel) + hundred_ns(user)) / 1e7,
        }
    }
}

/// What Windows counts as the program's graphics memory, as its counters put it; a note when
/// the machine keeps no such counters or has none for this program.
fn graphics_memory_of(pid: u32) -> String {
    let script = format!(
        "$c = Get-Counter '\\GPU Process Memory(pid_{pid}_*)\\Dedicated Usage',\
         '\\GPU Process Memory(pid_{pid}_*)\\Shared Usage' -ErrorAction SilentlyContinue; \
         if ($c) {{ $c.CounterSamples | ForEach-Object {{ \
         $_.Path.Substring($_.Path.LastIndexOf('(')) + ' ' + \
         [math]::Round($_.CookedValue / 1MB, 1) + ' MB' }} }}"
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            if lines.is_empty() {
                "no graphics-memory counters for this program".to_owned()
            } else {
                lines.join("; ")
            }
        }
        Err(e) => format!("the counters could not be asked: {e}"),
    }
}

/// How many times the list was drawn, by the program's own once-a-second count on stderr.
fn draws_in(said: &str) -> u32 {
    said.lines()
        .filter(|l| l.starts_with("[frames]"))
        .filter_map(|l| l.split(", ").nth(1)?.split(' ').next()?.parse::<u32>().ok())
        .sum()
}

/// What one measured start showed.
struct Measured {
    card: bool,
    window_ms: u128,
    frame_ms: u128,
}

/// One start for measuring: `backend` as the toolkit's switch takes it (none: its own choice),
/// `song` to play into nothing from the start. Waits for the first drawn frame, then until
/// `until` after the start, and writes what the program cost to `drawing.log`. Says whether a
/// graphics card drew the window (the program's own line about it), and when the window and its
/// first drawn frame came. Without `table` nothing is written to `drawing.log`.
fn measure(
    what: &str,
    backend: Option<&str>,
    home: &Path,
    song: Option<&Path>,
    until: Duration,
    table: bool,
) -> Measured {
    let shots = shots_dir();
    let log_path = shots.join(format!(
        "drawing-{}.log",
        what.replace([' ', ',', '\''], "-")
    ));
    let log = std::fs::File::create(&log_path).unwrap();
    let mut command = Command::new(EXE);
    command
        .env("LATENTJAM_HOME", home)
        .env("LATENTJAM_WINDOW", format!("{}x{}", USUAL.0, USUAL.1))
        .env("LATENTJAM_THEME", "dark")
        .env("LATENTJAM_AUDIO_OUTPUT", "null")
        .env("LATENTJAM_GRAPHICS", "1")
        .env("LATENTJAM_FRAMES", "1")
        .env_remove("ICED_BACKEND")
        .env_remove("WGPU_POWER_PREF")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    if let Some(backend) = backend {
        command.env("ICED_BACKEND", backend);
    }
    if let Some(song) = song {
        command.arg(song);
    }
    let started = Instant::now();
    let mut running = Running(command.spawn().expect("latentjam.exe starts"));
    let said = || std::fs::read_to_string(&log_path).unwrap_or_default();

    let window = loop {
        if let Some(window) = window_of(running.0.id()) {
            break window;
        }
        assert!(
            running.0.try_wait().unwrap().is_none() && started.elapsed() < WINDOW_WAIT,
            "{what}: no window:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let window_ms = started.elapsed().as_millis();
    // The first frame with something on it: looked for every 50 ms, so known to that much.
    loop {
        if picture_if_any(window).is_some_and(|(_, _, p)| colours(&p) >= DRAWN_COLOURS) {
            break;
        }
        assert!(
            running.0.try_wait().unwrap().is_none() && started.elapsed() < WINDOW_WAIT,
            "{what}: nothing drawn:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let frame_ms = started.elapsed().as_millis();
    let at_frame = cost_of(&running.0);

    std::thread::sleep(until.saturating_sub(started.elapsed()));
    assert!(
        running.0.try_wait().unwrap().is_none(),
        "{what}: the program ended by itself:\n{}",
        said()
    );
    let at_end = cost_of(&running.0);
    // Asking takes over twenty seconds on GitHub's arm64 runners: only where the answer is
    // written down. The other starts get a moment for their last lines to be written.
    let graphics = if table {
        graphics_memory_of(running.0.id())
    } else {
        std::thread::sleep(Duration::from_millis(500));
        String::new()
    };
    let text = said();
    let card_line = text.lines().find(|l| l.starts_with("[graphics] card:"));
    let card = card_line.unwrap_or("[graphics] no card taken: the processor draws (tiny-skia)");
    assert!(
        text.contains("[audio] output: null"),
        "{what}: a song would have been heard:\n{text}"
    );
    use std::io::Write;
    let mut sink: Box<dyn Write> = if table {
        Box::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(shots.join("drawing.log"))
                .unwrap(),
        )
    } else {
        Box::new(std::io::sink())
    };
    writeln!(
        sink,
        "{what}\n  {card}\n  window after {window_ms} ms, first drawn frame after {frame_ms} ms\n  \
         at the first frame: private {:.0} MB, in memory {:.0} MB, processor {:.2} s\n  \
         after {} s: private {:.0} MB, in memory {:.0} MB, processor {:.2} s \
         ({:.2} s since the first frame), list drawn {} times\n  \
         graphics memory: {graphics}",
        at_frame.private_mb,
        at_frame.working_mb,
        at_frame.cpu_s,
        until.as_secs(),
        at_end.private_mb,
        at_end.working_mb,
        at_end.cpu_s,
        at_end.cpu_s - at_frame.cpu_s,
        draws_in(&text),
    )
    .unwrap();

    // SAFETY: a message with no pointers to a live window.
    assert_ne!(unsafe { PostMessageW(window, WM_CLOSE, 0, 0) }, 0);
    let asked = Instant::now();
    let status = loop {
        if let Some(status) = running.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            asked.elapsed() < EXIT_WAIT,
            "{what}: still running:\n{}",
            said()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "{what}: ended with {status}:\n{}", said());
    Measured {
        card: card_line.is_some(),
        window_ms,
        frame_ms,
    }
}

/// The program starts, draws, plays into nothing and closes in each way of drawing, and its own
/// choice is the right one: the processor when Windows has no real graphics card (a GitHub
/// runner), a card when it has one. The numbers are for a person (`drawing.log`).
#[test]
fn what_drawing_costs_is_written_down() {
    /// At rest the program has settled long before this; playing, this is where the other
    /// systems were measured.
    const AT_REST: Duration = Duration::from_secs(10);
    const PLAYING: Duration = Duration::from_secs(30);
    let _one = one_at_a_time();
    see_real_dots();
    let _ = std::fs::remove_file(shots_dir().join("drawing.log"));
    {
        use std::io::Write;
        let asked = Instant::now();
        let real = lj_platform::real_graphics_card();
        let took = asked.elapsed();
        let mut table = std::fs::File::create(shots_dir().join("drawing.log")).unwrap();
        writeln!(
            table,
            "a real graphics card: {real:?}, found out in {:.1} ms",
            took.as_secs_f64() * 1000.0
        )
        .unwrap();
    }
    let home = scratch("drawing");
    let song = home.join("A minute of silence.wav");
    std::fs::write(&song, silence(60)).unwrap();
    let real = lj_platform::real_graphics_card();
    // "wgpu" by name is what the toolkit took by itself before the program chose: on a machine
    // without a card, Windows' stand-in for one.
    for (name, backend) in [
        ("the program's choice", None),
        ("wgpu", Some("wgpu")),
        ("tiny-skia", Some("tiny-skia")),
    ] {
        let at_rest = format!("{name}, at rest");
        let card_at_rest = measure(&at_rest, backend, &home, None, AT_REST, true).card;
        let playing = format!("{name}, playing");
        let card_playing = measure(&playing, backend, &home, Some(&song), PLAYING, true).card;
        let expected = match (backend, real) {
            (None, Some(real)) => Some(real),
            (None, None) => None,
            (Some("tiny-skia"), _) => Some(false),
            (Some(_), _) => Some(true),
        };
        if let Some(expected) = expected {
            assert_eq!(
                (card_at_rest, card_playing),
                (expected, expected),
                "{name}: a card drew the window (at rest, playing), with a real card: {real:?}"
            );
        }
    }

    // The answer about the graphics card is kept between starts. What that saves: the first
    // drawn frame of starts that ask the system (the file taken away before each) beside starts
    // that go by the file. One start scatters by tens of milliseconds on a runner, as much as
    // the saving, so there are several of each and the middle one is the number to read.
    const STARTS: usize = 5;
    let memory = home
        .join("cache")
        .join(lj_platform::GRAPHICS_CARD_MEMORY_FILE);
    let kept = || {
        std::fs::read_to_string(&memory)
            .ok()
            .map(|t| t.trim().to_string())
    };
    let word = |real: bool| if real { "real" } else { "software" };
    let mut lines = Vec::new();
    for remembered in [false, true] {
        let mut frames = Vec::new();
        let mut windows = Vec::new();
        for start in 1..=STARTS {
            if !remembered {
                let _ = std::fs::remove_file(&memory);
            }
            let name = format!(
                "start {start} {}",
                if remembered { "remembered" } else { "asked" }
            );
            let seen = measure(&name, None, &home, None, Duration::ZERO, false);
            frames.push(seen.frame_ms);
            windows.push(seen.window_ms);
            if let Some(real) = real {
                assert_eq!(seen.card, real, "{name}: a card drew the window");
                assert_eq!(
                    kept().as_deref(),
                    Some(word(real)),
                    "{name}: the kept answer"
                );
            }
        }
        let middle = |v: &[u128]| {
            let mut v = v.to_vec();
            v.sort_unstable();
            v[v.len() / 2]
        };
        lines.push(format!(
            "  {}: window after {windows:?} ms (middle {}), first drawn frame after {frames:?} ms (middle {})",
            if remembered {
                "going by the kept answer"
            } else {
                "asking the system"
            },
            middle(&windows),
            middle(&frames),
        ));
    }
    {
        use std::io::Write;
        let mut table = std::fs::OpenOptions::new()
            .append(true)
            .open(shots_dir().join("drawing.log"))
            .unwrap();
        writeln!(
            table,
            "the program's choice, {STARTS} starts each way\n{}",
            lines.join("\n")
        )
        .unwrap();
    }

    // A kept answer that is no longer true (the card taken out, or put in) lives for one start:
    // that start goes by it, asks the system once its window is up and writes the true answer
    // down, and the next start goes by that.
    if let Some(real) = real {
        std::fs::write(&memory, word(!real)).unwrap();
        let wrong = measure("a wrong kept answer", None, &home, None, AT_REST, false);
        assert_eq!(
            wrong.card, !real,
            "the start with a wrong kept answer goes by it"
        );
        assert_eq!(
            kept().as_deref(),
            Some(word(real)),
            "the answer was not put right once the window was up"
        );
        let after = measure(
            "after a wrong kept answer",
            None,
            &home,
            None,
            SETTLE,
            false,
        );
        assert_eq!(after.card, real, "the start after a wrong kept answer");
    }
    let _ = std::fs::remove_dir_all(&home);
}
