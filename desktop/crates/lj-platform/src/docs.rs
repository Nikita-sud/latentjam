// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The licence files the packages install with the program, and opening a file in the app the
//! system has for it.
//!
//! Where the packages put them:
//! * macOS (`tools/desktop/macos/package-app.sh`): `LatentJam.app/Contents/Resources/` holds
//!   `LICENSE`, `THIRD-PARTY-LICENSES.md`, `THIRD-PARTY-NOTICES.txt` and
//!   `RUST-STD-COPYRIGHT.html`; the models' `LICENSE-MODEL.txt` is in `Resources/ml/`.
//! * Windows (`tools/desktop/windows/latentjam.iss`): beside `latentjam.exe`, the licence as
//!   `LICENSE.txt`; the models' licence in `ml\`.
//! * Linux: beside the program (a portable folder, an AppImage's tree), or under its install
//!   prefix (`/usr/bin/latentjam` with `/usr/share/latentjam/`, `/usr/share/licenses/latentjam/`
//!   or `/usr/share/doc/latentjam/`). The package of `tools/desktop/linux/package.sh` puts the
//!   licence files in `share/licenses/latentjam/` and the models in `share/latentjam/ml/`.
//! * A program run from the repository (`cargo run`, tests): the repository's own copies; the
//!   Rust standard library's notices only come with a package, so that entry is absent there.

use std::path::{Path, PathBuf};

/// One of the files About opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doc {
    /// The app's own licence (Apache-2.0).
    Licence,
    /// THIRD-PARTY-LICENSES.md: every component and its licence.
    ThirdPartyList,
    /// THIRD-PARTY-NOTICES.txt: the licence texts and notices in full.
    ThirdPartyTexts,
    /// RUST-STD-COPYRIGHT.html: the Rust standard library's notices.
    RustStd,
    /// ml/LICENSE-MODEL.txt: the models' licence.
    ModelLicence,
}

impl Doc {
    pub const ALL: [Doc; 5] = [
        Doc::Licence,
        Doc::ThirdPartyList,
        Doc::ThirdPartyTexts,
        Doc::RustStd,
        Doc::ModelLicence,
    ];

    /// The file's names, as the packages write them.
    fn names(self) -> &'static [&'static str] {
        match self {
            Doc::Licence => &["LICENSE", "LICENSE.txt"],
            Doc::ThirdPartyList => &["THIRD-PARTY-LICENSES.md"],
            Doc::ThirdPartyTexts => &["THIRD-PARTY-NOTICES.txt"],
            Doc::RustStd => &["RUST-STD-COPYRIGHT.html"],
            Doc::ModelLicence => &["LICENSE-MODEL.txt"],
        }
    }

    /// Where the file is in the repository, from its root.
    fn in_repository(self) -> Option<&'static str> {
        match self {
            Doc::Licence => Some("LICENSE"),
            Doc::ThirdPartyList => Some("desktop/THIRD-PARTY-LICENSES.md"),
            Doc::ThirdPartyTexts => Some("desktop/THIRD-PARTY-NOTICES.txt"),
            Doc::RustStd => None,
            Doc::ModelLicence => Some("androidApp/src/main/assets/ml/LICENSE-MODEL.txt"),
        }
    }
}

/// How a package lays the program out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// An app bundle: the program in `Contents/MacOS`, the files in `Contents/Resources`.
    MacBundle,
    /// The files beside the program.
    Windows,
    /// The files beside the program or under its install prefix.
    Linux,
}

impl Layout {
    /// This system's.
    pub fn here() -> Layout {
        if cfg!(target_os = "macos") {
            Layout::MacBundle
        } else if cfg!(windows) {
            Layout::Windows
        } else {
            Layout::Linux
        }
    }
}

/// The folders a package puts the files in, for a program at `exe`, in the order to look.
fn package_dirs(layout: Layout, exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else {
        return Vec::new();
    };
    match layout {
        Layout::MacBundle => {
            let bundle = dir.file_name().is_some_and(|n| n == "MacOS")
                && dir
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == "Contents");
            match (bundle, dir.parent()) {
                (true, Some(contents)) => vec![contents.join("Resources")],
                _ => vec![dir.to_path_buf()],
            }
        }
        Layout::Windows => vec![dir.to_path_buf()],
        Layout::Linux => {
            let mut out = vec![dir.to_path_buf()];
            if let Some(prefix) = dir.parent() {
                out.push(prefix.join("share").join("latentjam"));
                out.push(prefix.join("share").join("licenses").join("latentjam"));
                out.push(prefix.join("share").join("doc").join("latentjam"));
            }
            out
        }
    }
}

/// Every place `doc` may be, in the order to look: the package's folders (the models' licence in
/// their `ml` folder), the models' own folder (`models`, as the analysis found it), then the
/// repository at `repo`.
pub fn candidates(
    doc: Doc,
    layout: Layout,
    exe: &Path,
    models: Option<&Path>,
    repo: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in package_dirs(layout, exe) {
        let dir = if doc == Doc::ModelLicence {
            dir.join("ml")
        } else {
            dir
        };
        out.extend(doc.names().iter().map(|n| dir.join(n)));
    }
    if doc == Doc::ModelLicence {
        if let Some(m) = models {
            out.extend(doc.names().iter().map(|n| m.join(n)));
        }
    }
    if let (Some(repo), Some(rel)) = (repo, doc.in_repository()) {
        out.push(repo.join(rel));
    }
    out
}

/// The repository this program was built from, while it is still there (a program run with
/// `cargo run` or a test).
fn repository() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)?;
    root.join("desktop")
        .join("Cargo.toml")
        .is_file()
        .then(|| root.to_path_buf())
}

/// Where `doc` is for this program, or `None` when it is not there (a run from the repository
/// has no Rust standard library notices). `models` is the models' folder, when there is one.
pub fn find(doc: Doc, models: Option<&Path>) -> Option<PathBuf> {
    // The Dock and Finder start the real file; a link to it must not hide the bundle.
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    candidates(doc, Layout::here(), &exe, models, repository().as_deref())
        .into_iter()
        .find(|p| p.is_file())
}

/// Opens `path` in the app the system has for its kind (a text editor, a browser), as a double
/// click in the file manager does. Waits for the system to take it, so call it off the window's
/// thread. A file kind with no app falls back to the system's text editor where there is one.
pub fn open_with_default_app(path: &Path) -> std::io::Result<()> {
    os_open(path, true)
}

/// Opens a web page of the program's own (an `https` address, never one read from a file) in the
/// system's browser. Waits for the system to take it, as [`open_with_default_app`].
pub fn open_web_page(address: &'static str) -> std::io::Result<()> {
    if !is_web_address(address) {
        return Err(std::io::Error::other("not a web address"));
    }
    os_open(Path::new(address), false)
}

fn is_web_address(address: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._/".contains(&b);
    (address.strip_prefix("https://"))
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(plain))
}

/// `editor`: a file no app claims goes to the text editor where the system has one.
#[cfg(target_os = "macos")]
fn os_open(path: &Path, editor: bool) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new("/usr/bin/open")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    if run(&[path.as_os_str()])?.success() {
        return Ok(());
    }
    // A file without an extension (LICENSE), or a kind no app claims: the text editor.
    if editor && run(&["-t".as_ref(), path.as_os_str()])?.success() {
        return Ok(());
    }
    Err(std::io::Error::other("no app opened the file"))
}

#[cfg(windows)]
fn os_open(path: &Path, editor: bool) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = lj_core::pathcodec::shell_units(path);
    let verb: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
    // SAFETY: every pointer is to a NUL-terminated UTF-16 string that outlives the call, or null.
    let done = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    // Above 32 is success; SE_ERR_NOASSOC (31): no app for `.md` on this computer.
    if done > 32 {
        return Ok(());
    }
    if !editor {
        return Err(std::io::Error::other(format!("ShellExecuteW: {done}")));
    }
    let notepad = std::process::Command::new("notepad.exe")
        .arg(plain_name(&file))
        .spawn();
    notepad
        .map(|_| ())
        .map_err(|_| std::io::Error::other(format!("ShellExecuteW: {done}")))
}

/// The name in `shell_units`, for another program's command line: many take no `\\?\` either.
#[cfg(windows)]
fn plain_name(shell_units: &[u16]) -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(shell_units.strip_suffix(&[0]).unwrap_or(shell_units))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_open(path: &Path, _editor: bool) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    // xdg-open is in every desktop's xdg-utils; gio is GNOME's own.
    match run("xdg-open", &[path.as_os_str()]) {
        Ok(s) if s.success() => Ok(()),
        _ => match run("gio", &["open".as_ref(), path.as_os_str()]) {
            Ok(s) if s.success() => Ok(()),
            Ok(_) => Err(std::io::Error::other("no app opened the file")),
            Err(e) => Err(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{candidates, Doc, Layout};

    fn first(doc: Doc, layout: Layout, exe: &str) -> PathBuf {
        candidates(doc, layout, Path::new(exe), None, None)
            .into_iter()
            .next()
            .expect("a place to look")
    }

    #[test]
    fn only_a_plain_https_address_goes_to_the_browser() {
        assert!(super::is_web_address(
            "https://github.com/Nikita-sud/latentjam"
        ));
        for bad in [
            "https://",
            "http://a.b",
            "file:///etc/hosts",
            "-a",
            "https://a b",
        ] {
            assert!(!super::is_web_address(bad), "{bad}");
        }
    }

    /// `find` gives names as `canonicalize` writes them, `\\?\C:\…`.
    #[cfg(windows)]
    #[test]
    fn another_program_is_given_a_plain_name() {
        let plain = |p: &str| super::plain_name(&lj_core::pathcodec::shell_units(Path::new(p)));
        assert_eq!(
            plain(r"\\?\C:\Program Files\LatentJam\LICENSE.txt"),
            r"C:\Program Files\LatentJam\LICENSE.txt"
        );
        assert_eq!(
            plain(r"\\?\UNC\server\share\LICENSE.txt"),
            r"\\server\share\LICENSE.txt"
        );
        let found = super::find(Doc::Licence, None).expect("the repository's licence");
        let given = plain(found.to_str().unwrap());
        assert!(!given.to_string_lossy().starts_with(r"\\?\"), "{given:?}");
        assert!(Path::new(&given).is_file(), "{given:?}");
    }

    #[test]
    fn a_mac_bundle_keeps_the_files_in_its_resources() {
        let exe = "/Applications/LatentJam.app/Contents/MacOS/latentjam";
        let res = "/Applications/LatentJam.app/Contents/Resources";
        assert_eq!(
            first(Doc::Licence, Layout::MacBundle, exe),
            Path::new(res).join("LICENSE")
        );
        assert_eq!(
            first(Doc::ThirdPartyList, Layout::MacBundle, exe),
            Path::new(res).join("THIRD-PARTY-LICENSES.md")
        );
        assert_eq!(
            first(Doc::ThirdPartyTexts, Layout::MacBundle, exe),
            Path::new(res).join("THIRD-PARTY-NOTICES.txt")
        );
        assert_eq!(
            first(Doc::RustStd, Layout::MacBundle, exe),
            Path::new(res).join("RUST-STD-COPYRIGHT.html")
        );
        assert_eq!(
            first(Doc::ModelLicence, Layout::MacBundle, exe),
            Path::new(res).join("ml").join("LICENSE-MODEL.txt")
        );
    }

    #[test]
    fn a_program_outside_a_bundle_looks_beside_itself() {
        let exe = "/work/desktop/target/release/latentjam";
        assert_eq!(
            first(Doc::ThirdPartyTexts, Layout::MacBundle, exe),
            Path::new("/work/desktop/target/release/THIRD-PARTY-NOTICES.txt")
        );
    }

    #[test]
    fn windows_keeps_the_files_beside_the_program_and_the_licence_as_txt() {
        let exe = Path::new("C:/Program Files/LatentJam/latentjam.exe");
        let dir = exe.parent().unwrap();
        let all = candidates(Doc::Licence, Layout::Windows, exe, None, None);
        assert!(all.contains(&dir.join("LICENSE.txt")), "{all:?}");
        assert_eq!(
            first(
                Doc::RustStd,
                Layout::Windows,
                "C:/Program Files/LatentJam/latentjam.exe"
            ),
            dir.join("RUST-STD-COPYRIGHT.html")
        );
        assert_eq!(
            first(
                Doc::ModelLicence,
                Layout::Windows,
                "C:/Program Files/LatentJam/latentjam.exe"
            ),
            dir.join("ml").join("LICENSE-MODEL.txt")
        );
    }

    #[test]
    fn linux_looks_beside_the_program_then_under_its_prefix() {
        let all = candidates(
            Doc::ThirdPartyList,
            Layout::Linux,
            Path::new("/usr/bin/latentjam"),
            None,
            None,
        );
        assert_eq!(
            all,
            [
                PathBuf::from("/usr/bin/THIRD-PARTY-LICENSES.md"),
                PathBuf::from("/usr/share/latentjam/THIRD-PARTY-LICENSES.md"),
                PathBuf::from("/usr/share/licenses/latentjam/THIRD-PARTY-LICENSES.md"),
                PathBuf::from("/usr/share/doc/latentjam/THIRD-PARTY-LICENSES.md"),
            ]
        );
        assert_eq!(
            first(Doc::ModelLicence, Layout::Linux, "/opt/LatentJam/latentjam"),
            PathBuf::from("/opt/LatentJam/ml/LICENSE-MODEL.txt")
        );
    }

    #[test]
    fn the_models_folder_and_the_repository_come_last() {
        let all = candidates(
            Doc::ModelLicence,
            Layout::Linux,
            Path::new("/opt/lj/latentjam"),
            Some(Path::new("/models")),
            Some(Path::new("/repo")),
        );
        let n = all.len();
        assert_eq!(all[n - 2], PathBuf::from("/models/LICENSE-MODEL.txt"));
        assert_eq!(
            all[n - 1],
            PathBuf::from("/repo/androidApp/src/main/assets/ml/LICENSE-MODEL.txt")
        );
        // The Rust standard library's notices come only with a package.
        let rust = candidates(
            Doc::RustStd,
            Layout::Linux,
            Path::new("/opt/lj/latentjam"),
            None,
            Some(Path::new("/repo")),
        );
        assert!(rust.iter().all(|p| !p.starts_with("/repo")), "{rust:?}");
    }

    #[test]
    fn a_run_from_the_repository_finds_its_copies_but_no_rust_notices() {
        // The test program is in target/, beside no package; the repository is where it was
        // built from.
        assert!(super::find(Doc::Licence, None).is_some());
        assert!(super::find(Doc::ThirdPartyList, None).is_some());
        assert!(super::find(Doc::ThirdPartyTexts, None).is_some());
        assert!(super::find(Doc::ModelLicence, None).is_some());
        assert_eq!(super::find(Doc::RustStd, None), None);
    }
}
