// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Showing a file or a folder in the system's file manager: Explorer, Finder, or the one the
//! Linux desktop has. Nothing in the file is opened or read.

use std::io;
use std::path::Path;

/// Opens the file manager. A file is shown selected in its folder (on a Linux desktop whose file
/// manager cannot do that, its folder is opened); a folder is opened. An error when nothing has
/// that name or the system could not show it. Waits for the system to take it, so call it off
/// the window's thread.
pub fn show_in_file_manager(path: &Path) -> io::Result<()> {
    // Through links, as the file manager goes.
    if std::fs::metadata(path)?.is_dir() {
        show_folder(path)
    } else {
        show_file(path)
    }
}

#[cfg(not(windows))]
fn show_folder(path: &Path) -> io::Result<()> {
    crate::docs::open_with_default_app(path)
}

#[cfg(target_os = "macos")]
fn show_file(path: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};
    let status = Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("open -R: {status}")))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn show_file(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    match crate::file_manager::show_item(path) {
        Ok(()) => return Ok(()),
        Err(e) => eprintln!("[reveal] the file manager shows no single file: {e}"),
    }
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    show_folder(folder)
}

/// The folder in a window of its own. The separator at the end keeps the system from taking the
/// name for a program's (`log` for a `log.exe` beside it).
#[cfg(windows)]
fn show_folder(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let folder = lj_core::pathcodec::shell_units(&path.join(""));
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    // SAFETY: every pointer is to a NUL-terminated UTF-16 string that outlives the call, or null.
    let done = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            folder.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if done > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!("ShellExecuteW: {done}")))
    }
}

/// The file selected in its folder's window. The system's own call and not `explorer /select,`:
/// that one tells no failure, and takes a comma in a name for the end of it.
#[cfg(windows)]
fn show_file(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    let name = lj_core::pathcodec::shell_units(path);
    let shown = move || {
        // SAFETY: this thread was made for this call alone; its use of the system's objects is
        // ended below when it began here. The name is NUL-terminated and outlives the calls; the
        // item list is the system's, freed once; no items beside it are named.
        unsafe {
            let began = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            if began < 0 {
                return Err(io::Error::other(format!("CoInitializeEx: {began:#x}")));
            }
            let item = ILCreateFromPathW(name.as_ptr());
            let result = if item.is_null() {
                // Not "not found": the file is there, the Shell cannot name it.
                Err(io::Error::other("ILCreateFromPathW"))
            } else {
                let done = SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0);
                ILFree(item);
                if done < 0 {
                    Err(io::Error::other(format!(
                        "SHOpenFolderAndSelectItems: {done:#x}"
                    )))
                } else {
                    Ok(())
                }
            };
            CoUninitialize();
            result
        }
    };
    std::thread::Builder::new()
        .name("reveal".into())
        .spawn(shown)?
        .join()
        .map_err(|_| io::Error::other("showing the file broke off"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_there_is_an_error_and_shows_nothing() {
        let gone = std::env::temp_dir().join(format!("lj-reveal-none-{}", std::process::id()));
        let e = show_in_file_manager(&gone).expect_err("nothing to show");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        let e = show_in_file_manager(&gone.join("latentjam.log")).expect_err("nothing to show");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    /// Explorer really asked, for a file and for a folder, both with a comma and a space in the
    /// name; the windows it opened are found by the folder's name and closed. Only on the
    /// machines of the automatic checks: it opens windows.
    #[cfg(windows)]
    #[test]
    fn explorer_shows_the_file_and_the_folder() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowTextW, PostMessageW, WM_CLOSE,
        };
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it opens windows");
            return;
        }
        struct Look {
            title: String,
            found: Vec<HWND>,
        }
        unsafe extern "system" fn each(window: HWND, look: LPARAM) -> i32 {
            // SAFETY: `look` is the address of the Look below, alive for all of EnumWindows.
            let look = unsafe { &mut *(look as *mut Look) };
            let (mut class, mut title) = ([0u16; 64], [0u16; 512]);
            // SAFETY: a window handle the system just gave, and buffers of the stated lengths.
            let (c, t) = unsafe {
                (
                    GetClassNameW(window, class.as_mut_ptr(), class.len() as i32),
                    GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32),
                )
            };
            let text = |b: &[u16], n: i32| String::from_utf16_lossy(&b[..n.max(0) as usize]);
            if text(&class, c) == "CabinetWClass" && text(&title, t).contains(&look.title) {
                look.found.push(window);
            }
            1
        }
        let windows = |title: &str| {
            let mut look = Look {
                title: title.to_string(),
                found: Vec::new(),
            };
            // SAFETY: the callback only reads its arguments and writes to `look`, which outlives
            // the call.
            unsafe { EnumWindows(Some(each), &raw mut look as LPARAM) };
            look.found
        };
        let root = std::env::temp_dir().join(format!("lj-reveal-{}", std::process::id()));
        for (name, file) in [
            ("shown file, here", Some("latentjam, one.log")),
            ("shown folder, here", None),
        ] {
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let target = match file {
                Some(f) => {
                    std::fs::write(folder.join(f), "a line").unwrap();
                    folder.join(f)
                }
                None => folder.clone(),
            };
            // As `canonicalize` writes it, `\\?\C:\…`: the Shell itself does not take that.
            let target = std::fs::canonicalize(target).unwrap();
            let started = Instant::now();
            show_in_file_manager(&target).unwrap_or_else(|e| panic!("{name}: {e}"));
            let asked = started.elapsed();
            let found = loop {
                let found = windows(name);
                if !found.is_empty() || started.elapsed() > Duration::from_secs(60) {
                    break found;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            println!(
                "{name}: asked in {asked:?}, {} window(s) after {:?}",
                found.len(),
                started.elapsed()
            );
            assert!(!found.is_empty(), "{name}: Explorer shows a window of it");
            for w in found {
                // SAFETY: posts a plain message to a window; one gone meanwhile is an error only.
                unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Finder really asked, on the machines of the automatic checks only: it opens a window.
    #[cfg(target_os = "macos")]
    #[test]
    fn finder_shows_the_file() {
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it opens a window");
            return;
        }
        let dir = std::env::temp_dir().join(format!("lj-reveal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("latentjam, one.log");
        std::fs::write(&file, "a line").unwrap();
        show_in_file_manager(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
