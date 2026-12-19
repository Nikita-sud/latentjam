// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Recycle Bin on Windows: a file goes into the bin, or it stays where it is and the call
//! fails. It is never destroyed. Three things stand between a file and its end:
//!
//! 1. Before anything is asked of the system, the drive is looked at ([`refusal`]): a network
//!    drive, a drive without a bin, a bin switched off ("Don't move files to the Recycle Bin"),
//!    a policy against the bin, a file larger than the bin: all refused.
//! 2. The system's own file operation (`IFileOperation`, no window of any kind) is watched
//!    ([`Watch`]): for each file the system says whether it will recycle it; a file it would
//!    destroy instead is refused at that moment, before it is touched.
//! 3. While the system works, a second name for the same file (a hard link) is kept beside it.
//!    A file that left its place without arriving in the bin gets its name back from that link.
//!    This is not spare caution: on the machines of the automatic checks the system said of a
//!    file larger than the bin that it would recycle it, reported success, and the file was in
//!    no bin; only the second name brought it back. So a drive that cannot give a second name
//!    (FAT, exFAT) is refused altogether.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::core::{implement, Ref, HRESULT, HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
    FOF_ALLOWUNDO, FOF_NO_UI, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};

/// `GetDriveTypeW`: a drive on another machine.
const DRIVE_REMOTE: u32 = 4;
/// `GetDriveTypeW`: the root names nothing.
const DRIVE_NO_ROOT_DIR: u32 = 1;
/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: what [`Watch`] answers to stop a file's deletion.
const CANCELLED: HRESULT = HRESULT(0x800704C7_u32 as i32);

/// Moves the file at `path` (absolute, not a folder) to the Recycle Bin and says where in the
/// bin it lies.
pub(super) fn recycle(path: &Path) -> io::Result<Option<PathBuf>> {
    recycle_with(path, true).0.map(Some)
}

/// What the system said about the one file while it worked.
#[derive(Debug, Default, Clone)]
struct Seen {
    /// The flags the system gave before deleting, if it came that far.
    before: Option<u32>,
    /// Whether [`Watch`] stopped the deletion because the system would not recycle.
    stopped: bool,
    /// The system's result for the deletion, if it reported one.
    result: Option<i32>,
    /// Where in the bin the system says the file went.
    went: Option<PathBuf>,
}

/// The file's place inside the bin, or why it is still where it was; and what the system said.
/// `look_first` is false only in the tests, which need to see what the system itself does with
/// a file its bin cannot take.
fn recycle_with(path: &Path, look_first: bool) -> (io::Result<PathBuf>, Seen) {
    if look_first {
        if let Some(why) = refusal(path) {
            let refused = io::Error::other(format!(
                "{} is not moved to the Recycle Bin: {why}",
                path.display()
            ));
            return (Err(refused), Seen::default());
        }
    }
    // A second name for the same file, so that nothing the system does can be its end. Without
    // it nothing is asked of the system: see the third point at the top.
    let keep = keep_name(path);
    if let Err(e) = std::fs::hard_link(path, &keep) {
        let refused = io::Error::other(format!(
            "{} is not moved to the Recycle Bin: its drive gives a file no second name to keep \
             it by meanwhile ({e})",
            path.display()
        ));
        return (Err(refused), Seen::default());
    }
    // The system's file operation wants a thread set up its own way; ours is made for it and
    // ends with it, so the caller's thread is left as it was.
    let asked = path.to_path_buf();
    let outcome = std::thread::Builder::new()
        .name("recycle".into())
        .spawn(move || perform(&asked))
        .map_err(io::Error::other)
        .and_then(|t| {
            t.join()
                .map_err(|_| io::Error::other("the move to the Recycle Bin broke off"))
        });
    let (performed, seen) = match outcome {
        Ok(pair) => pair,
        Err(e) => (Err(e.to_string()), Seen::default()),
    };
    let gone = std::fs::symlink_metadata(path).is_err();
    let went = seen
        .went
        .clone()
        .filter(|w| std::fs::symlink_metadata(w).is_ok());
    let result = match (performed, gone, went) {
        (Ok(()), true, Some(went)) => {
            // The bin holds the file under its own name now; ours is one name too many.
            let _ = std::fs::remove_file(&keep);
            Ok(went)
        }
        (performed, false, _) => {
            let _ = std::fs::remove_file(&keep);
            let why = match performed {
                Err(why) => why,
                Ok(()) if seen.stopped => "the system would have destroyed it".to_string(),
                Ok(()) => "the system left it in place".to_string(),
            };
            Err(io::Error::other(format!(
                "the Recycle Bin did not take {}: {why}",
                path.display()
            )))
        }
        (_, true, _) => {
            // Left its place and is not in the bin: the kept name becomes the file again.
            if std::fs::rename(&keep, path).is_ok() {
                Err(io::Error::other(format!(
                    "{} did not arrive in the Recycle Bin and was put back",
                    path.display()
                )))
            } else {
                Err(io::Error::other(format!(
                    "{} left its folder without arriving in the Recycle Bin; it is kept as {}",
                    path.display(),
                    keep.display()
                )))
            }
        }
    };
    (result, seen)
}

/// The second name kept beside `path` while the system works.
fn keep_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(format!(".latentjam-keep-{}", std::process::id()));
    path.with_file_name(name)
}

/// Why `path` must not be handed to the system at all, or `None`.
fn refusal(path: &Path) -> Option<String> {
    let path_w = wide(path.as_os_str());
    let mut root_w = [0u16; 512];
    // SAFETY: a NUL-terminated path and a buffer of the stated length, both alive for the call.
    if unsafe { GetVolumePathNameW(path_w.as_ptr(), root_w.as_mut_ptr(), root_w.len() as u32) } == 0
    {
        return Some("its drive cannot be named".into());
    }
    let root = from_wide(&root_w);
    // SAFETY: `root_w` is NUL-terminated by the call above and outlives this one.
    match unsafe { GetDriveTypeW(root_w.as_ptr()) } {
        DRIVE_REMOTE => return Some(format!("{root} is a network drive")),
        DRIVE_NO_ROOT_DIR => return Some(format!("{root} is not a drive")),
        _ => {}
    }
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    // SAFETY: a NUL-terminated root and a sized SHQUERYRBINFO that outlive the call.
    if unsafe { SHQueryRecycleBinW(root_w.as_ptr(), &mut info) } < 0 {
        return Some(format!("{root} keeps no Recycle Bin"));
    }
    const POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if number(hive, POLICY, "NoRecycleFiles").is_some_and(|n| n != 0) {
            return Some("a policy of this machine switches the Recycle Bin off".into());
        }
    }
    if let Some(key) = bin_key(&root_w) {
        if number(HKEY_CURRENT_USER, &key, "NukeOnDelete").is_some_and(|n| n != 0) {
            return Some(format!("the Recycle Bin is switched off for {root}"));
        }
        // The bin's size for this drive, in megabytes.
        if let Some(most) = number(HKEY_CURRENT_USER, &key, "MaxCapacity") {
            let size = std::fs::symlink_metadata(path).map_or(0, |m| m.len());
            if size > u64::from(most) * 1024 * 1024 {
                return Some(format!("it is larger than the Recycle Bin of {root}"));
            }
        }
    }
    None
}

/// Where the user's settings of the bin on the drive at `root_w` are kept, when the drive has a
/// volume name (a `subst` letter and a network path have none).
fn bin_key(root_w: &[u16]) -> Option<String> {
    let mut volume = [0u16; 64];
    // SAFETY: a NUL-terminated root and a buffer of the stated length, both alive for the call.
    if unsafe {
        GetVolumeNameForVolumeMountPointW(root_w.as_ptr(), volume.as_mut_ptr(), volume.len() as u32)
    } == 0
    {
        return None;
    }
    // "\\?\Volume{…}\": the braces and what is between them.
    let volume = from_wide(&volume);
    let from = volume.find('{')?;
    let to = volume.find('}')?;
    Some(format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{}",
        volume.get(from..=to)?
    ))
}

/// A 32-bit number from the registry, when it is there.
fn number(hive: HKEY, key: &str, name: &str) -> Option<u32> {
    let key_w = wide(key.as_ref());
    let name_w = wide(name.as_ref());
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: NUL-terminated names, and a u32 with its size, all alive for the call.
    let status = unsafe {
        RegGetValueW(
            hive,
            key_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(value)
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// The system's file operation on this thread: its result in words, and what it said meanwhile.
fn perform(path: &Path) -> (Result<(), String>, Seen) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let result = operate(path, &seen).map_err(|e| e.to_string());
    let seen = seen.lock().map(|s| s.clone()).unwrap_or_default();
    (result, seen)
}

/// Ends this thread's use of the system's objects when it goes.
struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful CoInitializeEx on this same thread.
        unsafe { CoUninitialize() };
    }
}

fn operate(path: &Path, seen: &Arc<Mutex<Seen>>) -> windows::core::Result<()> {
    // SAFETY: this thread was made for this call alone and has not used the system's objects.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    let _apartment = Apartment;
    let watch: IFileOperationProgressSink = Watch { seen: seen.clone() }.into();
    // SAFETY: the system's own objects, made, used and released on this one thread; every
    // argument is alive for its call. No window is named as owner, and FOF_NO_UI forbids the
    // operation every window of its own.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)?;
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None::<&IBindCtx>)?;
        op.DeleteItem(&item, &watch)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(CANCELLED.into());
        }
    }
    Ok(())
}

/// Listens to the system while it deletes the one file.
#[implement(IFileOperationProgressSink)]
struct Watch {
    seen: Arc<Mutex<Seen>>,
}

impl IFileOperationProgressSink_Impl for Watch_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    /// The system is about to delete the file and says whether it will recycle it. If it will
    /// not, the deletion is stopped here, before the file is touched.
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        let recycles = (flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) != 0;
        if let Ok(mut seen) = self.seen.lock() {
            seen.before = Some(flags);
            seen.stopped = !recycles;
        }
        if recycles {
            Ok(())
        } else {
            Err(CANCELLED.into())
        }
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        in_bin: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        let went = in_bin.as_ref().and_then(|item| {
            // SAFETY: a live item; the name it gives is ours to free, and is freed once copied.
            unsafe {
                let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let path = PathBuf::from(OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.0 as *const _));
                Some(path)
            }
        });
        if let Ok(mut seen) = self.seen.lock() {
            seen.result = Some(result.0);
            seen.went = went;
        }
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The real Recycle Bin, on the machines of the automatic checks only: two of the cases
    //! change the user's bin settings for a moment (and put them back), which no person's
    //! machine should go through. Every file touched is made here, in a folder of its own.
    //!
    //! Each move runs in a process of its own (this same test program, started again), so that
    //! a window of the system's would be seen from outside, and a move that waits for an answer
    //! is ended instead of hanging the checks.

    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    const CHILD_FILE: &str = "LATENTJAM_RECYCLE_FILE";
    const CHILD_LOOK: &str = "LATENTJAM_RECYCLE_LOOK";
    const CHILD_SAYS: &str = "LATENTJAM_RECYCLE_SAYS";
    const WORDS: &[u8] = b"latentjam recycle test";

    /// What one move in its own process came to.
    #[derive(Debug)]
    struct Told {
        /// Where in the bin, or why not.
        result: Result<PathBuf, String>,
        /// What the system said while it worked.
        seen: String,
        /// Visible windows the moving process had while it ran.
        windows: usize,
        ms: u128,
    }

    /// The other half of [`moved`]: does nothing unless started by it.
    #[test]
    fn the_move_in_a_process_of_its_own() {
        let (Some(file), Some(says)) = (std::env::var_os(CHILD_FILE), std::env::var_os(CHILD_SAYS))
        else {
            return;
        };
        let file = PathBuf::from(file);
        let look = std::env::var_os(CHILD_LOOK).is_some_and(|l| l == "1");
        let (result, seen) = recycle_with(&file, look);
        let seen = format!(
            "flags before {:?}, stopped by the watch {}, the system's result {:?}",
            seen.before.map(|f| format!("{f:#x}")),
            seen.stopped,
            seen.result.map(|r| format!("{r:#x}")),
        );
        let line = match &result {
            Ok(went) => format!("ok\n{}\n{seen}\n", went.display()),
            Err(e) => format!("err\n{}\n{seen}\n", e.to_string().replace('\n', " ")),
        };
        std::fs::write(says, line).unwrap();
    }

    /// Windows of process `pid` that are on screen now.
    fn windows_of(pid: u32) -> usize {
        struct Count {
            pid: u32,
            n: usize,
        }
        unsafe extern "system" fn each(window: HWND, count: LPARAM) -> i32 {
            // SAFETY: `count` is the address of the Count below, alive for all of EnumWindows.
            let count = unsafe { &mut *(count as *mut Count) };
            let mut owner = 0u32;
            // SAFETY: a window handle the system just gave, and a u32 to write to.
            unsafe { GetWindowThreadProcessId(window, &mut owner) };
            // SAFETY: the same handle.
            if owner == count.pid && unsafe { IsWindowVisible(window) } != 0 {
                count.n += 1;
            }
            1
        }
        let mut count = Count { pid, n: 0 };
        // SAFETY: the callback only reads its arguments and writes to `count`, which outlives
        // the call.
        unsafe { EnumWindows(Some(each), &raw mut count as LPARAM) };
        count.n
    }

    /// Moves `file` in a process of its own and reports. A move that takes a minute is ended.
    fn moved(file: &Path, look: bool, dir: &Path) -> Told {
        let says = dir.join(format!("says-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&says);
        let started = Instant::now();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trash::windows::tests::the_move_in_a_process_of_its_own",
                "--test-threads=1",
            ])
            .env(CHILD_FILE, file)
            .env(CHILD_LOOK, if look { "1" } else { "0" })
            .env(CHILD_SAYS, &says)
            .spawn()
            .unwrap();
        let mut windows = 0;
        let ended = loop {
            windows = windows.max(windows_of(child.id()));
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if started.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let ms = started.elapsed().as_millis();
        let said = std::fs::read_to_string(&says).unwrap_or_default();
        let _ = std::fs::remove_file(&says);
        let mut lines = said.lines();
        let result = match (ended, lines.next(), lines.next()) {
            (None, ..) => Err("it waited for something for a minute and was ended".to_string()),
            (Some(_), Some("ok"), Some(went)) => Ok(PathBuf::from(went)),
            (Some(_), Some("err"), Some(why)) => Err(why.to_string()),
            (Some(status), ..) => Err(format!("the moving process said nothing ({status})")),
        };
        Told {
            result,
            seen: lines.next().unwrap_or("").to_string(),
            windows,
            ms,
        }
    }

    /// Takes a file of ours out of the bin again: its content back under its old name, and the
    /// bin's note about it removed. Only the one item just put there is touched.
    fn taken_out(went: &Path, file: &Path) {
        std::fs::rename(went, file).expect("the file comes back out of the bin");
        // "$R…" is the file, "$I…" beside it the bin's note of where it came from.
        if let Some(name) = went.file_name().and_then(|n| n.to_str()) {
            if let Some(rest) = name.strip_prefix("$R") {
                let _ = std::fs::remove_file(went.with_file_name(format!("$I{rest}")));
            }
        }
    }

    fn reg(args: &[&str]) -> (bool, String) {
        let out = Command::new("reg").args(args).output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    /// One number of the bin's settings, changed until dropped, then as it was before.
    struct Setting {
        key: String,
        name: &'static str,
        was: Option<u32>,
    }

    impl Setting {
        fn set(key: &str, name: &'static str, to: u32) -> Self {
            let was = number(HKEY_CURRENT_USER, key.strip_prefix(r"HKCU\").unwrap(), name);
            let (ok, _) = reg(&[
                "add",
                key,
                "/v",
                name,
                "/t",
                "REG_DWORD",
                "/d",
                &to.to_string(),
                "/f",
            ]);
            assert!(ok, "the bin's setting {name} can be written");
            Self {
                key: key.to_string(),
                name,
                was,
            }
        }
    }

    impl Drop for Setting {
        fn drop(&mut self) {
            match self.was {
                Some(was) => reg(&[
                    "add",
                    &self.key,
                    "/v",
                    self.name,
                    "/t",
                    "REG_DWORD",
                    "/d",
                    &was.to_string(),
                    "/f",
                ]),
                None => reg(&["delete", &self.key, "/v", self.name, "/f"]),
            };
        }
    }

    /// A drive letter that names a folder (`subst`), until dropped.
    struct Letter(String);

    impl Drop for Letter {
        fn drop(&mut self) {
            let _ = Command::new("subst").args([&self.0, "/D"]).output();
        }
    }

    fn letter_for(dir: &Path) -> Option<Letter> {
        // SAFETY: no arguments; gives the letters in use as bits.
        let used = unsafe { GetLogicalDrives() };
        let free = (b'G'..=b'Z')
            .rev()
            .find(|l| used & (1 << (l - b'A')) == 0)?;
        let letter = format!("{}:", free as char);
        Command::new("subst")
            .arg(&letter)
            .arg(dir)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|_| Letter(letter))
    }

    /// The notes go beside the window pictures, which the checks keep for a person to read.
    fn note(line: &str) {
        use std::io::Write;
        println!("{line}");
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // target/<profile>/deps/<program>
        let Some(target) = exe.ancestors().nth(3) else {
            return;
        };
        let dir = target
            .join("tmp")
            .join("window-shots")
            .join(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            });
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("recycle.log"))
            {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    fn said(what: &str, told: &Told) -> String {
        let how = match &told.result {
            Ok(went) => format!("in the bin at {}", went.display()),
            Err(why) => format!("refused ({why})"),
        };
        format!(
            "{what}: {how}; {}; {} ms; windows seen: {}",
            told.seen, told.ms, told.windows
        )
    }

    /// The rule for every move, whatever the drive: in the bin, or still in place. A move that
    /// ended in the bin is taken out again.
    fn kept_or_in_the_bin(what: &str, file: &Path, told: &Told) {
        note(&said(what, told));
        assert_eq!(told.windows, 0, "{what}: no window of the system's shows");
        match &told.result {
            Ok(went) => {
                assert!(
                    !file.exists(),
                    "{what}: said to be in the bin, yet in place"
                );
                assert!(
                    went.exists(),
                    "{what}: said to be in the bin, yet not there"
                );
                taken_out(went, file);
            }
            Err(_) => assert!(file.exists(), "{what}: refused, so it stays in place"),
        }
        assert!(file.exists(), "{what}: the file is here at the end");
        assert!(
            !keep_name(file).exists(),
            "{what}: the second name is gone at the end"
        );
    }

    fn refused_and_in_place(what: &str, file: &Path, told: &Told) {
        note(&said(what, told));
        assert_eq!(told.windows, 0, "{what}: no window of the system's shows");
        assert!(told.result.is_err(), "{what}: it is refused");
        assert!(file.exists(), "{what}: it stays in place");
        assert!(
            !keep_name(file).exists(),
            "{what}: the second name is gone at the end"
        );
    }

    /// Runs everywhere: nothing is asked of the system, so no bin and no setting is touched.
    #[test]
    fn a_file_that_cannot_be_given_a_second_name_is_refused_and_left_alone() {
        let dir = std::env::temp_dir().join(format!("lj-recycle-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("latentjam-recycle-test.txt");
        std::fs::write(&file, WORDS).unwrap();
        // The second name is taken already, so the link cannot be made.
        std::fs::write(keep_name(&file), b"in the way").unwrap();
        let (result, seen) = recycle_with(&file, true);
        let why = result.expect_err("refused").to_string();
        assert!(why.contains("no second name"), "{why}");
        assert!(seen.before.is_none(), "the system was not asked");
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        assert_eq!(std::fs::read(keep_name(&file)).unwrap(), b"in the way");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_goes_to_the_real_bin_or_stays_whatever_the_drive() {
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it changes bin settings");
            return;
        }
        let dir = std::env::temp_dir().join(format!("lj-recycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        // Without the "\\?\" that canonicalize adds: the system's file operation wants the
        // plain form.
        let dir = PathBuf::from(
            dir.to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_string(),
        );
        let file = dir.join("latentjam-recycle-test.txt");
        std::fs::write(&file, WORDS).unwrap();
        note(&format!("--- the Recycle Bin, files in {}", dir.display()));

        // 1. A plain file: into the bin, and out of it again with its content.
        let told = moved(&file, true, &dir);
        note(&said("a plain file", &told));
        assert_eq!(told.windows, 0, "no window of the system's shows");
        let went = told.result.as_ref().expect("the bin takes a plain file");
        assert!(!file.exists(), "the file left its folder");
        assert_eq!(std::fs::read(went).unwrap(), WORDS);
        taken_out(went, &file);
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        assert!(!keep_name(&file).exists());

        // The bin's settings for this drive.
        let root_w = {
            let path_w = wide(file.as_os_str());
            let mut root_w = [0u16; 512];
            // SAFETY: a NUL-terminated path and a buffer of the stated length.
            assert_ne!(
                unsafe {
                    GetVolumePathNameW(path_w.as_ptr(), root_w.as_mut_ptr(), root_w.len() as u32)
                },
                0
            );
            root_w
        };
        let key = format!(r"HKCU\{}", bin_key(&root_w).expect("the drive has a name"));

        // 2. The bin switched off for the drive: refused, in place. Then without our own look
        //    at the settings, to see what the system and the watch do by themselves.
        {
            let _off = Setting::set(&key, "NukeOnDelete", 1);
            let told = moved(&file, true, &dir);
            refused_and_in_place("the bin switched off", &file, &told);
            let told = moved(&file, false, &dir);
            kept_or_in_the_bin("the bin switched off, not looked at first", &file, &told);
        }

        // 3. A file larger than the bin: the same.
        {
            let _on = Setting::set(&key, "NukeOnDelete", 0);
            let _small = Setting::set(&key, "MaxCapacity", 1);
            let big = dir.join("latentjam-recycle-big.bin");
            std::fs::write(&big, vec![7u8; 3 * 1024 * 1024]).unwrap();
            let told = moved(&big, true, &dir);
            refused_and_in_place("a file larger than the bin", &big, &told);
            let told = moved(&big, false, &dir);
            kept_or_in_the_bin(
                "a file larger than the bin, not looked at first",
                &big,
                &told,
            );
            assert_eq!(std::fs::metadata(&big).unwrap().len(), 3 * 1024 * 1024);
            std::fs::remove_file(&big).unwrap();
        }

        // 4a. The same folder reached as a network path of this machine.
        let plain = file.to_string_lossy().into_owned();
        let shared = PathBuf::from(format!(r"\\localhost\{}${}", &plain[..1], &plain[2..]));
        if shared.exists() {
            let told = moved(&shared, true, &dir);
            refused_and_in_place("over the network", &shared, &told);
            let told = moved(&shared, false, &dir);
            kept_or_in_the_bin("over the network, not looked at first", &shared, &told);
        } else {
            note("over the network: this machine does not share its drive, not tried");
        }

        // 4b. The same folder under a letter of its own (`subst`).
        match letter_for(&dir) {
            Some(letter) => {
                let lettered = PathBuf::from(format!(
                    r"{}\{}",
                    letter.0,
                    file.file_name().unwrap().to_string_lossy()
                ));
                assert!(lettered.exists());
                let told = moved(&lettered, true, &dir);
                kept_or_in_the_bin("under a subst letter", &lettered, &told);
                let told = moved(&lettered, false, &dir);
                kept_or_in_the_bin(
                    "under a subst letter, not looked at first",
                    &lettered,
                    &told,
                );
            }
            None => note("under a subst letter: no letter could be made, not tried"),
        }

        assert_eq!(
            std::fs::read(&file).unwrap(),
            WORDS,
            "the file is whole at the end"
        );
        std::fs::remove_file(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
