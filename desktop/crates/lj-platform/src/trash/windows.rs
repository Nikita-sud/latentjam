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
//!
//! The second name is only ever taken away while the file has another (its own, or its place in
//! the bin), by a removal of that one name that leaves the file's attributes as they are (a
//! read-only file included); and the file gets its name back only by a move that fails rather
//! than replace whatever took the name meanwhile. A second name a stopped program left behind is
//! dealt with at the next move from its folder by the rule of [`super::keep`].
//!
//! The second name goes at the first moment the file is known to lie in the bin: inside the
//! system's own report of the deletion ([`Watch`]), before the system's call has returned. A
//! second name that outlived its file's arrival in the bin would, once the bin is emptied, be the
//! file's only name, and the next tidying could not tell it from a file the system lost: it
//! would give a deleted file back to its folder. What is left of that is a program stopped
//! between the system's move and its report, and a second name that could not be removed (the
//! file held open by another program); in both the file comes back rather than be lost.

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
use windows_sys::Win32::Foundation::MAX_PATH;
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
    /// Whether the second name was removed inside the system's report, the file being in the bin.
    unlinked: bool,
    /// The error the whole operation ended with, if it did, whatever was reported of the file.
    failed: Option<String>,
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
        // Before the second name is made: beside a file held open it could not be removed again.
        if held_by_another(path) {
            let refused = crate::in_use::error(format!(
                "{} is not moved to the Recycle Bin: it is in use by another program",
                path.display()
            ));
            return (Err(refused), Seen::default());
        }
    }
    if let Some(folder) = path.parent() {
        tidy_second_names(folder);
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
    let (asked, second) = (path.to_path_buf(), keep.clone());
    let outcome = std::thread::Builder::new()
        .name("recycle".into())
        .spawn(move || perform(&asked, &second))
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
        // An error after the system reported the file as in the bin (its second name was removed
        // then, which asks that the two be one file) does not take it out again.
        (performed, true, Some(went)) if performed.is_ok() || seen.unlinked => {
            if let Err(e) = performed {
                eprintln!(
                    "[trash] {} is in the Recycle Bin all the same: {e}",
                    path.display()
                );
            }
            // The bin holds the file under its own name now; ours is one name too many. It went
            // inside the system's report already, unless that could not remove it.
            let left = std::fs::symlink_metadata(&keep).is_ok();
            if let Some(e) = left
                .then(|| remove_second_name(&keep, &went).err())
                .flatten()
            {
                eprintln!(
                    "[trash] {} is in the Recycle Bin; its second name {} stays: {e}",
                    path.display(),
                    keep.display()
                );
            }
            Ok(went)
        }
        (performed, false, _) => {
            let why = match performed {
                Err(why) => match path.as_os_str().encode_wide().count() {
                    // The words for a path the system cannot take may be "not found".
                    n if n >= MAX_PATH as usize => format!(
                        "its path has {n} characters, and the system may take no more than {} \
                         here ({why})",
                        MAX_PATH - 1
                    ),
                    _ => why,
                },
                Ok(()) if seen.stopped => "the system would have destroyed it".to_string(),
                Ok(()) => "the system left it in place".to_string(),
            };
            // The second name goes only while the file at `path` is the same file.
            let kept = match same_file(path, &keep) {
                Ok(Some(true)) => match remove_second_name(&keep, path) {
                    Ok(()) => String::new(),
                    Err(e) => format!("; its second name {} stays ({e})", keep.display()),
                },
                _ => format!("; the file as it was is kept as {}", keep.display()),
            };
            let words = format!(
                "the Recycle Bin did not take {}: {why}{kept}",
                path.display()
            );
            // Taken by another program since the look before.
            Err(if in_use_now(path) {
                crate::in_use::error(format!("{words}; it is in use by another program"))
            } else {
                io::Error::other(words)
            })
        }
        (_, true, _) => {
            // Left its place and is not in the bin: the kept name becomes the file again, unless
            // something else took the name meanwhile.
            match move_no_replace(&keep, path) {
                Ok(()) => Err(io::Error::other(format!(
                    "{} did not arrive in the Recycle Bin and was put back",
                    path.display()
                ))),
                Err(e) => Err(io::Error::other(format!(
                    "{} left its folder without arriving in the Recycle Bin; it is kept as {} ({e})",
                    path.display(),
                    keep.display()
                ))),
            }
        }
    };
    (result, seen)
}

/// Whether another program has the file open in a way that keeps it from being moved. One that
/// lets it go within about half a second (an antivirus, the search indexer) does not count.
fn held_by_another(path: &Path) -> bool {
    for wait in [10, 20, 40, 80, 160, 200] {
        if !in_use_now(path) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    in_use_now(path)
}

/// Whether the file may not be opened for a move right now because another program has it.
fn in_use_now(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::DELETE;
    open(path, DELETE).is_err_and(|e| crate::in_use::is(&e))
}

/// The second name kept beside `path` while the system works.
fn keep_name(path: &Path) -> PathBuf {
    super::keep::name(path, std::process::id())
}

/// Second names that programs of ours which stopped meanwhile left in `folder` (see
/// [`super::keep`]): each loses its name while the file has its own, gets its own name back when
/// that is free, and is left alone when another file has it. One whose own name is free while the
/// file has a further name (it is in the bin) just loses the second name. A second name of a
/// process still running (this one included), or of one that cannot be looked at, is not touched.
fn tidy_second_names(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((own, pid)) = super::keep::parse(&name) else {
            continue;
        };
        if pid == std::process::id() || process_running(pid) {
            continue;
        }
        let second = entry.path();
        if !std::fs::symlink_metadata(&second).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let own = folder.join(own);
        let done = match same_file(&own, &second) {
            Err(e) => Err(e),
            // Its own name is free, yet the file has another name somewhere: it arrived in the
            // bin and only the removal of the second name was missed. Giving the name back would
            // bring a deleted file back into its folder, so the second name alone goes.
            Ok(None)
                if file_facts(&second).is_ok_and(|f| f.is_some_and(|(_, names)| names > 1)) =>
            {
                remove_one_name_of_several(&second)
            }
            Ok(state) => match super::keep::action(state) {
                super::keep::Action::Remove => remove_second_name(&second, &own),
                super::keep::Action::PutBack => move_no_replace(&second, &own),
                super::keep::Action::Leave => Ok(()),
            },
        };
        if let Err(e) = done {
            eprintln!("[trash] {} is left as it is: {e}", second.display());
        }
    }
}

/// Whether a process with this number runs now.
fn process_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain numbers in; a handle out, closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        // Only "no process has this number" means it is gone. One we may not look at (another
        // user's, or one started with more rights) may be a copy of this program in the middle
        // of a move, and its second name is its safety: it counts as running.
        // SAFETY: no arguments; reads this thread's last error.
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    let mut code = 0u32;
    // SAFETY: the handle just opened, and a u32 to write to.
    let asked = unsafe { GetExitCodeProcess(process, &mut code) } != 0;
    // SAFETY: the handle opened above, closed once.
    unsafe { CloseHandle(process) };
    !asked || code == STILL_ACTIVE as u32
}

/// Renames `from` to `to` on its volume, failing rather than replace anything at `to`
/// (`MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` nor `MOVEFILE_COPY_ALLOWED`).
fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (from_w, to_w) = (wide_path(from), wide_path(to));
    // SAFETY: two NUL-terminated paths alive for the call.
    if unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Opens `path` itself (a link is not followed) for `access`, or says it is not there.
fn open(path: &Path, access: u32) -> io::Result<Option<Handle>> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let path_w = wide_path(path);
    // SAFETY: a NUL-terminated path alive for the call; no security attributes, no template.
    let handle = unsafe {
        CreateFileW(
            path_w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e)
        };
    }
    Ok(Some(Handle(handle)))
}

/// A handle of ours, closed when dropped.
struct Handle(windows_sys::Win32::Foundation::HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle CreateFileW gave, closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// A file's volume and its number on it.
type FileId = (u32, u32, u32);

/// The volume and the number of the file at `path`, or `None` when nothing has that name.
fn file_id(path: &Path) -> io::Result<Option<FileId>> {
    Ok(file_facts(path)?.map(|(id, _)| id))
}

/// The same, and how many names the file has.
fn file_facts(path: &Path) -> io::Result<Option<(FileId, u32)>> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let Some(handle) = open(path, 0)? else {
        return Ok(None);
    };
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid value of that plain struct.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a live handle and a struct of the right type to fill.
    if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some((
        (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ),
        info.nNumberOfLinks,
    )))
}

/// What has the name `own` compared with the file named `second`: nothing (`None`), the same
/// file (`Some(true)`), another (`Some(false)`).
fn same_file(own: &Path, second: &Path) -> io::Result<Option<bool>> {
    let second = file_id(second)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    Ok(file_id(own)?.map(|id| id == second))
}

/// Takes the name `second` away from a file that has more names than this one, wherever the
/// others are; the file's attributes stay as they are. Only by the deletion that ignores the
/// read-only attribute: where that is not had, the name is left.
fn remove_one_name_of_several(second: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfoEx, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO_EX,
    };
    let Some(handle) = open(second, DELETE)? else {
        return Ok(());
    };
    // Counted again on the handle that deletes: never the file's only name.
    {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid value of that plain struct.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a live handle and a struct of the right type to fill.
        if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.nNumberOfLinks < 2 {
            return Err(io::Error::other(format!(
                "{} is its file's only name",
                second.display()
            )));
        }
    }
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: a live handle opened for deletion, and the struct of the class named.
    if unsafe {
        SetFileInformationByHandle(
            handle.0,
            FileDispositionInfoEx,
            (&raw const info).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Takes the name `second` away from a file that keeps the name `other`, its attributes as they
/// are. A hard link shares them, so a read-only file's second name is read-only too, and its
/// attribute cannot be cleared on that name alone: the name is removed by a deletion that ignores
/// the attribute (Windows 10 1809 and later, NTFS); where that is not had, the attribute is
/// cleared, the name removed, and the attribute set again through `other`.
fn remove_second_name(second: &Path, other: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfoEx, GetFileAttributesW, SetFileAttributesW, SetFileInformationByHandle,
        DELETE, FILE_ATTRIBUTE_READONLY, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO_EX, INVALID_FILE_ATTRIBUTES,
    };
    // Never the file's only name.
    if same_file(other, second)? != Some(true) {
        return Err(io::Error::other(format!(
            "{} is not another name of {}",
            other.display(),
            second.display()
        )));
    }
    let first = match open(second, DELETE) {
        Err(e) => e,
        Ok(None) => return Ok(()),
        Ok(Some(handle)) => {
            let info = FILE_DISPOSITION_INFO_EX {
                Flags: FILE_DISPOSITION_FLAG_DELETE
                    | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                    | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
            };
            // SAFETY: a live handle opened for deletion, and the struct of the class named.
            let done = unsafe {
                SetFileInformationByHandle(
                    handle.0,
                    FileDispositionInfoEx,
                    (&raw const info).cast(),
                    std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            } != 0;
            if done {
                return Ok(());
            }
            io::Error::last_os_error()
        }
    };
    let second_w = wide_path(second);
    // SAFETY: a NUL-terminated path alive for the call.
    let attributes = unsafe { GetFileAttributesW(second_w.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES || attributes & FILE_ATTRIBUTE_READONLY == 0 {
        return std::fs::remove_file(second)
            .map_err(|e| io::Error::new(e.kind(), format!("{first}; then {e}")));
    }
    // SAFETY: as above.
    if unsafe { SetFileAttributesW(second_w.as_ptr(), attributes & !FILE_ATTRIBUTE_READONLY) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let removed = std::fs::remove_file(second);
    let other_w = wide_path(other);
    // The file's own attributes again, through the name it keeps (through `second` when that
    // could not be removed).
    let back_on = if removed.is_ok() { &other_w } else { &second_w };
    // SAFETY: a NUL-terminated path alive for the call.
    if unsafe { SetFileAttributesW(back_on.as_ptr(), attributes) } == 0 {
        eprintln!(
            "[trash] {} could not be made read-only again: {}",
            other.display(),
            io::Error::last_os_error()
        );
    }
    removed
}

/// Why `path` must not be handed to the system at all, or `None`.
fn refusal(path: &Path) -> Option<String> {
    let path_w = wide(path.as_os_str());
    let mut root_w = [0u16; 512];
    // SAFETY: a NUL-terminated path and a buffer of the stated length, both alive for the call.
    if unsafe { GetVolumePathNameW(path_w.as_ptr(), root_w.as_mut_ptr(), root_w.len() as u32) } == 0
    {
        return Some(format!(
            "its drive cannot be named ({})",
            io::Error::last_os_error()
        ));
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

/// `path` for the calls on files made here, in the form without a limit of length: the second name
/// is longer than the file's own, and the standard library, which makes it, has no such limit
/// either. An absolute path is first written out in full, for that form knows no `.`, `..` or `/`.
/// The Shell and the question for the drive get the plain form ([`wide`]).
fn wide_path(path: &Path) -> Vec<u16> {
    let full = Some(path)
        .filter(|p| p.is_absolute())
        .and_then(|p| std::path::absolute(p).ok());
    let units: Vec<u16> = full
        .as_deref()
        .unwrap_or(path)
        .as_os_str()
        .encode_wide()
        .collect();
    let mut long = super::long_form(&units);
    long.push(0);
    long
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// The system's file operation on this thread: its result in words, and what it said meanwhile.
/// `keep` is the file's second name, which [`Watch`] removes once the file lies in the bin.
fn perform(path: &Path, keep: &Path) -> (Result<(), String>, Seen) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let result = operate(path, keep, &seen).map_err(|e| e.to_string());
    let mut seen = seen.lock().map(|s| s.clone()).unwrap_or_default();
    seen.failed = result.as_ref().err().cloned();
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

fn operate(path: &Path, keep: &Path, seen: &Arc<Mutex<Seen>>) -> windows::core::Result<()> {
    // SAFETY: this thread was made for this call alone and has not used the system's objects.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    let _apartment = Apartment;
    let watch: IFileOperationProgressSink = Watch {
        seen: seen.clone(),
        keep: keep.to_path_buf(),
    }
    .into();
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
    #[cfg(test)]
    if tests::fault(tests::AFTER_ALL) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

/// Listens to the system while it deletes the one file.
#[implement(IFileOperationProgressSink)]
struct Watch {
    seen: Arc<Mutex<Seen>>,
    /// The second name of the file being deleted.
    keep: PathBuf,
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
    /// The system has dealt with the file and says where in the bin it lies. If that place holds
    /// this very file, its second name goes now, while the system's call is still under way: the
    /// shortest time a second name can outlive the file's arrival in the bin.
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
        // `remove_second_name` itself refuses unless `went` is another name of the same file.
        let unlinked = result.is_ok()
            && went
                .as_deref()
                .is_some_and(|went| remove_second_name(&self.keep, went).is_ok());
        if let Ok(mut seen) = self.seen.lock() {
            seen.result = Some(result.0);
            seen.went = went;
            seen.unlinked = unlinked;
        }
        #[cfg(test)]
        if tests::fault(tests::IN_THE_REPORT) {
            return Err(CANCELLED.into());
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
    /// Set: the moving process ends as soon as the system's call has returned, doing nothing of
    /// what the program does after it.
    const CHILD_STOPS: &str = "LATENTJAM_RECYCLE_STOPS";
    /// Set in a moving process: where an error comes after the file is in the bin.
    const CHILD_FAULT: &str = "LATENTJAM_RECYCLE_FAULT";
    /// The answer to the system's report of the deletion is an error, for the system to pass on.
    pub(super) const IN_THE_REPORT: &str = "in the report";
    /// The whole operation ends with an error once the system has done everything.
    pub(super) const AFTER_ALL: &str = "after all";
    const WORDS: &[u8] = b"latentjam recycle test";

    /// Held by the test that switches the bin off and on, and by the one that reads whether it is
    /// on: the setting belongs to the drive, and the tests run side by side.
    static BIN_SETTINGS: Mutex<()> = Mutex::new(());

    fn bin_settings() -> std::sync::MutexGuard<'static, ()> {
        // A test that failed while holding it has put its setting back as it unwound.
        BIN_SETTINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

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

    pub(super) fn fault(at: &str) -> bool {
        std::env::var_os(CHILD_FAULT).is_some_and(|f| f == at)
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
        let (result, seen) = if std::env::var_os(CHILD_STOPS).is_some() {
            // A program stopped right after the system's call: the second name is made, the
            // system asked, and nothing more is done.
            let keep = keep_name(&file);
            std::fs::hard_link(&file, &keep).unwrap();
            let (performed, seen) = perform(&file, &keep);
            let went = seen.went.clone();
            let result = performed
                .map_err(io::Error::other)
                .and_then(|()| went.ok_or_else(|| io::Error::other("no place in the bin told")));
            (result, seen)
        } else {
            recycle_with(&file, look)
        };
        let seen = format!(
            "flags before {:?}, stopped by the watch {}, the system's result {:?}, second name \
             removed in the system's report {}; the whole operation: {}",
            seen.before.map(|f| format!("{f:#x}")),
            seen.stopped,
            seen.result.map(|r| format!("{r:#x}")),
            seen.unlinked,
            seen.failed.as_deref().unwrap_or("ended well"),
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
        moved_by(file, look, dir, None)
    }

    /// As [`moved`], with something set for the moving process: [`CHILD_STOPS`] or
    /// [`CHILD_FAULT`].
    fn moved_by(file: &Path, look: bool, dir: &Path, with: Option<(&str, &str)>) -> Told {
        let says = dir.join(format!("says-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&says);
        let started = Instant::now();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env_remove(CHILD_STOPS).env_remove(CHILD_FAULT);
        command.envs(with);
        let mut child = command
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

    /// Runs everywhere: the bin's setting is read, nothing is changed and nothing is moved.
    #[test]
    fn a_file_that_cannot_be_given_a_second_name_is_refused_and_left_alone() {
        let _settings = bin_settings();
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

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lj-recycle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_only(path: &Path, on: bool) {
        let mut p = std::fs::metadata(path).unwrap().permissions();
        p.set_readonly(on);
        std::fs::set_permissions(path, p).unwrap();
    }

    /// A process number no process has (above any Windows gives).
    const GONE: u32 = 4_000_000_001;

    /// Runs everywhere: a move back never replaces what took the name meanwhile.
    #[test]
    fn a_name_is_given_back_only_when_it_is_free() {
        let dir = scratch("noreplace");
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, b"mine").unwrap();
        std::fs::write(&b, b"theirs").unwrap();
        assert!(move_no_replace(&a, &b).is_err());
        assert_eq!(std::fs::read(&a).unwrap(), b"mine");
        assert_eq!(std::fs::read(&b).unwrap(), b"theirs");
        let c = dir.join("c.txt");
        move_no_replace(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read(&c).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs everywhere: a read-only file loses its second name and stays read-only and whole;
    /// a name that is the file's only one is never taken.
    #[test]
    fn a_read_only_files_second_name_goes_and_the_file_stays_read_only() {
        let dir = scratch("readonly");
        let file = dir.join("ro.txt");
        std::fs::write(&file, WORDS).unwrap();
        let second = keep_name(&file);
        std::fs::hard_link(&file, &second).unwrap();
        read_only(&file, true);
        remove_second_name(&second, &file).unwrap();
        assert!(!second.exists());
        assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        // Another file at `other`: the second name is the file's only one, and stays.
        let lone = dir.join("lone.txt.latentjam-keep-1");
        std::fs::write(&lone, b"only copy").unwrap();
        assert!(remove_second_name(&lone, &file).is_err());
        assert_eq!(std::fs::read(&lone).unwrap(), b"only copy");
        read_only(&file, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs everywhere: second names a stopped program left are tidied by the rule, and one of a
    /// running process is not touched.
    #[test]
    fn second_names_left_behind_are_removed_given_back_or_left() {
        let dir = scratch("tidy");
        // The file has its own name still: the second goes.
        let kept = dir.join("kept.txt");
        std::fs::write(&kept, b"k").unwrap();
        let kept_second = super::super::keep::name(&kept, GONE);
        std::fs::hard_link(&kept, &kept_second).unwrap();
        read_only(&kept, true);
        // Its own name is free: the second becomes it again.
        let lost = dir.join("lost.txt");
        let lost_second = super::super::keep::name(&lost, GONE);
        std::fs::write(&lost_second, b"l").unwrap();
        // Its own name is free, but the file has another name elsewhere (as in the bin): the
        // second name goes and the file is not brought back.
        let binned = dir.join("binned.txt");
        let binned_second = super::super::keep::name(&binned, GONE);
        std::fs::write(&binned_second, b"b").unwrap();
        let elsewhere = dir.join("as-if-in-the-bin");
        std::fs::hard_link(&binned_second, &elsewhere).unwrap();
        // Another file has the name: both are left.
        let taken = dir.join("taken.txt");
        std::fs::write(&taken, b"new").unwrap();
        let taken_second = super::super::keep::name(&taken, GONE);
        std::fs::write(&taken_second, b"old").unwrap();
        // This process's own: left (a move may be under way).
        let mine = dir.join("mine.txt");
        let mine_second = keep_name(&mine);
        std::fs::write(&mine_second, b"m").unwrap();

        tidy_second_names(&dir);
        assert!(!kept_second.exists());
        assert_eq!(std::fs::read(&kept).unwrap(), b"k");
        assert!(std::fs::metadata(&kept).unwrap().permissions().readonly());
        assert!(!lost_second.exists());
        assert_eq!(std::fs::read(&lost).unwrap(), b"l");
        assert!(!binned_second.exists() && !binned.exists());
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"b");
        assert_eq!(std::fs::read(&taken).unwrap(), b"new");
        assert_eq!(std::fs::read(&taken_second).unwrap(), b"old");
        assert_eq!(std::fs::read(&mine_second).unwrap(), b"m");
        read_only(&kept, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn units(path: &Path) -> usize {
        path.as_os_str().encode_wide().count()
    }

    /// A folder made inside `dir` in which the path of a file called `name` has `length` units.
    fn deep(dir: &Path, name: &str, length: usize) -> PathBuf {
        let mut folder = dir.to_path_buf();
        let mut left = length
            .checked_sub(units(dir) + 1 + name.len())
            .expect("the temporary folder's path is short");
        while left > 0 {
            let part = if left > 100 { 50 } else { left };
            folder.push("d".repeat(part - 1));
            left -= part;
        }
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(units(&folder.join(name)), length);
        folder
    }

    /// Runs everywhere: a path of 250 units is an ordinary one, and its second name is past the
    /// 259 of the system's plain form; at 300 both are.
    #[test]
    fn a_second_name_past_the_plain_length_of_a_path_is_seen_and_goes() {
        let dir = scratch("long");
        for length in [250, 300] {
            let folder = deep(&dir, "song.txt", length);
            let file = folder.join("song.txt");
            std::fs::write(&file, WORDS).unwrap();
            let second = keep_name(&file);
            assert!(units(&second) >= 260);
            std::fs::hard_link(&file, &second).unwrap();
            assert_eq!(same_file(&file, &second).unwrap(), Some(true));
            remove_second_name(&second, &file).unwrap();
            assert!(!second.exists());

            // Left by a program that stopped: gone while the file has its own name.
            let left = super::super::keep::name(&file, GONE);
            std::fs::hard_link(&file, &left).unwrap();
            tidy_second_names(&folder);
            assert!(!left.exists());
            assert_eq!(std::fs::read(&file).unwrap(), WORDS);

            // And the file's name again when it has no other.
            std::fs::rename(&file, &left).unwrap();
            tidy_second_names(&folder);
            assert!(!left.exists());
            assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs everywhere: a name with no room for the ending of a second name gets a shorter one,
    /// and it is dealt with as any other.
    #[test]
    fn a_file_with_the_longest_name_gets_a_second_name_too() {
        let dir = scratch("longest");
        let file = dir.join(format!("{}.txt", "n".repeat(251)));
        std::fs::write(&file, WORDS).unwrap();
        let second = keep_name(&file);
        std::fs::hard_link(&file, &second).unwrap();
        remove_second_name(&second, &file).unwrap();
        assert!(!second.exists());

        let left = super::super::keep::name(&file, GONE);
        std::fs::hard_link(&file, &left).unwrap();
        tidy_second_names(&dir);
        assert!(!left.exists());
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);

        // The file's only name: it becomes a file with a shorter name, not nothing.
        std::fs::rename(&file, &left).unwrap();
        tidy_second_names(&dir);
        assert!(!left.exists());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].extension().is_some_and(|e| e == "txt"));
        assert_eq!(std::fs::read(&names[0]).unwrap(), WORDS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs everywhere: what the form without a limit does not know is written out before.
    #[test]
    fn a_path_is_written_out_before_it_gets_the_long_form() {
        let long = |path: &str| from_wide(&wide_path(Path::new(path)));
        assert_eq!(long(r"C:\m\.\b\..\a.txt"), r"\\?\C:\m\a.txt");
        assert_eq!(long("C:/m/a.txt"), r"\\?\C:\m\a.txt");
        assert_eq!(long(r"\\nas\music\a.txt"), r"\\?\UNC\nas\music\a.txt");
        assert_eq!(long(r"\\?\C:\m\a.txt"), r"\\?\C:\m\a.txt");
        assert_eq!(long(r"m\a.txt"), r"m\a.txt");
    }

    /// Opens `file` as a program does that shares it for reading only, as most players do.
    fn hold(file: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(file)
            .unwrap()
    }

    /// Runs everywhere: nothing is moved.
    #[test]
    fn a_file_another_program_holds_is_known_and_a_short_hold_is_waited_out() {
        let dir = scratch("held");
        let file = dir.join("latentjam-recycle-test.txt");
        std::fs::write(&file, WORDS).unwrap();
        assert!(!held_by_another(&file));
        assert!(!held_by_another(&dir.join("not there")));
        let held = hold(&file);
        assert!(held_by_another(&file));
        let short = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        assert!(!held_by_another(&file), "let go within the wait");
        short.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_in_use_stays_whole_with_no_second_name_and_says_so() {
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it needs the bin on");
            return;
        }
        let _settings = bin_settings();
        let dir = scratch("in-use");
        let file = dir.join("latentjam-recycle-test.txt");
        std::fs::write(&file, WORDS).unwrap();
        let held = hold(&file);
        let e = super::super::move_to_trash(&file).expect_err("held by another program");
        assert!(crate::in_use::is(&e), "{e}");
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        assert!(!keep_name(&file).exists(), "no second name was made");
        // Not looked at first, as when it is taken between the look and the move: what the
        // system itself says, and the same words.
        let told = moved(&file, false, &dir);
        note(&said("a file in use, not looked at first", &told));
        assert_eq!(told.windows, 0, "no window of the system's shows");
        let why = told.result.expect_err("held by another program");
        assert!(why.contains("in use by another program"), "{why}");
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_a_long_path_leaves_no_second_name_behind() {
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it needs the bin on");
            return;
        }
        let _settings = bin_settings();
        let dir = scratch("long-bin");
        // The Shell takes the path, and only the second name is past its plain length.
        let file = deep(&dir, "song.txt", 250).join("song.txt");
        std::fs::write(&file, WORDS).unwrap();
        let told = moved(&file, true, &dir);
        assert!(told.result.is_ok(), "{told:?}");
        kept_or_in_the_bin("a path of 250", &file, &told);
        // The path itself is past it, by its folders or by its name: in the bin or in place, and
        // the reason is not the drive.
        let longest = format!("{}.txt", "n".repeat(251));
        for file in [
            deep(&dir, "song.txt", 300).join("song.txt"),
            dir.join(&longest),
        ] {
            std::fs::write(&file, WORDS).unwrap();
            let told = moved(&file, true, &dir);
            kept_or_in_the_bin("a path past 259", &file, &told);
            if let Err(why) = &told.result {
                assert!(!why.contains("no second name"), "{why}");
            }
            assert_eq!(std::fs::read(&file).unwrap(), WORDS);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_goes_to_the_real_bin_or_stays_whatever_the_drive() {
        if std::env::var_os("GITHUB_ACTIONS").is_none_or(|v| v != "true") {
            println!("only on the machines of the automatic checks: it changes bin settings");
            return;
        }
        let _settings = bin_settings();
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

        // 1b. A read-only file: into the bin, its second name gone, still read-only.
        read_only(&file, true);
        let told = moved(&file, true, &dir);
        note(&said("a read-only file", &told));
        let went = told
            .result
            .as_ref()
            .expect("the bin takes a read-only file");
        assert!(!file.exists() && !keep_name(&file).exists());
        taken_out(went, &file);
        assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
        read_only(&file, false);
        assert_eq!(std::fs::read(&file).unwrap(), WORDS);

        // 1c. The program stops right after the system's call; the bin is then emptied of the
        //     file; the next move from the folder tidies up. The deleted file must not come
        //     back: its second name went inside the system's report, before the stop.
        let told = moved_by(&file, true, &dir, Some((CHILD_STOPS, "1")));
        note(&said(
            "a plain file, the program stopped after the system's call",
            &told,
        ));
        let went = told.result.as_ref().expect("the bin takes the file");
        assert!(
            told.seen.contains("report true"),
            "the second name went inside the system's report: {}",
            told.seen
        );
        assert!(!file.exists(), "the file left its folder");
        assert_eq!(std::fs::read(went).unwrap(), WORDS);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| super::super::keep::parse(&e.file_name()).is_some())
            .map(|e| e.path())
            .collect();
        assert!(
            left.is_empty(),
            "no second name outlived the move: {left:?}"
        );
        // The bin emptied of this one item of ours.
        taken_out(went, &dir.join("emptied.tmp"));
        std::fs::remove_file(dir.join("emptied.tmp")).unwrap();
        tidy_second_names(&dir);
        assert!(!file.exists(), "a deleted file does not come back");
        std::fs::write(&file, WORDS).unwrap();

        // 1d. The operation fails after the system reported the file as in the bin: it is in the
        //     bin all the same, and nothing brings it back. Whether the system turns an error
        //     answered to its report into one of the operation is for the notes; the error after
        //     all is certain.
        for at in [IN_THE_REPORT, AFTER_ALL] {
            let what = format!("a plain file, an error {at}");
            let told = moved_by(&file, true, &dir, Some((CHILD_FAULT, at)));
            note(&said(&what, &told));
            let went = told.result.as_ref().expect("it is in the bin all the same");
            assert!(told.seen.contains("report true"), "{what}: {}", told.seen);
            assert!(
                at == IN_THE_REPORT || !told.seen.ends_with("ended well"),
                "{what}: {}",
                told.seen
            );
            assert!(
                !file.exists() && !keep_name(&file).exists(),
                "{what}: neither of its names is left"
            );
            assert_eq!(std::fs::read(went).unwrap(), WORDS);
            taken_out(went, &file);
        }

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
