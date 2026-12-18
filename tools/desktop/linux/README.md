<!-- Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 -->
# Linux package

`package.sh` builds `LatentJam-<version>-linux-<arch>.tar.gz` from an already built `latentjam`
(arch `x86_64` or `aarch64`, read from the program file). Output goes to `desktop/target/linux/`.

    cargo build --locked --release            # in desktop/
    tools/desktop/linux/package.sh            # --binary <file>, --out <folder>, --no-ml

It needs bash, GNU or BSD tar and the Rust toolchain that built the program (for the standard
library's notices). It builds nothing and downloads nothing.

## What the archive holds

One folder, `LatentJam-<version>-linux-<arch>/`, laid out as an install prefix:

- `bin/latentjam`, the program as cargo's release profile writes it (symbols stripped).
- `share/applications/latentjam.desktop`, the launcher (`latentjam.desktop` here). Its name is
  `lj_platform::desktop_entry::APP_ID`, which the program also gives its window (Wayland app id,
  X11 `WM_CLASS`, also in `StartupWMClass`) and MPRIS (`DesktopEntry`): the desktop takes the
  window's and the media controls' name and icon from it. `Exec=latentjam %F`: the program opens
  the files and folders given on its command line, and imports the M3U/M3U8 playlists among them
  (and `.vlc` files: shared-mime-info gives `*.vlc` the M3U type `audio/x-mpegurl` itself, so a
  file manager hands them over as M3U). When the program already runs with the same data folder,
  a second start hands its files to the running copy and ends (`lj_platform::instance`).
  `MimeType` lists the audio types the program plays and the playlist types, exactly
  `lj_platform::desktop_entry::opened_mime_types()`. The program is not made the default player.
- `share/icons/hicolor/`: `latentjam.png` at 16, 22, 24, 32, 48, 64, 128, 256 and 512 px, and
  `scalable/apps/latentjam.svg`, which is `branding/logo.svg`, the mark the phone, Windows and
  macOS icons are made of. The PNGs are committed (`icons/`); `make-icons.sh` renders them again
  from the logo with `rsvg-convert` after a change of the logo.
- `share/latentjam/ml`: the models and data packs, copied unchanged from
  `androidApp/src/main/assets/ml` with their licence texts. The program finds the folder with
  `lj_platform::bundled_ml_dir()` (`<prefix>/share/latentjam/ml`, or `ml` beside the program).
  `--no-ml` leaves it out; without the models the library analysis does not run, and Settings says
  so.
- `share/licenses/latentjam/`: `LICENSE` and `NOTICE` (the app's own), `THIRD-PARTY-LICENSES.md`
  (the third-party crates and their licences), `THIRD-PARTY-NOTICES.txt` (their licence texts,
  copyright lines and notices, and those of the ported code and the font and icons) and
  `RUST-STD-COPYRIGHT.html` (the Rust standard library's notices, copied from the toolchain:
  `share/doc/rust/COPYRIGHT-library.html` under `rustc --print sysroot`). About opens them from
  there. The two third-party files are generated; after a change to `desktop/Cargo.lock` write
  them again with `python3 desktop/tools/third_party_licenses.py` (a test fails until then).
- `install.sh` and `uninstall.sh`.

## Installing

    tar -xzf LatentJam-<version>-linux-<arch>.tar.gz
    LatentJam-<version>-linux-<arch>/install.sh            # into ~/.local
    LatentJam-<version>-linux-<arch>/install.sh --prefix /some/folder

`install.sh` copies the files into the prefix (no `sudo`, no administrator rights), writes the
launcher with the program's full path in `Exec`, so the prefix's `bin` need not be in `PATH`, and
runs `update-desktop-database` (and `gtk-update-icon-cache`, only where the prefix's icon theme
has an `index.theme`) when they are installed. A desktop finds the launcher only in its data
folders: `~/.local/share` (the default prefix) or a folder in `XDG_DATA_DIRS`.
`uninstall.sh [--prefix …]` removes the same files again.

Under `~/.local` the models' folder, `~/.local/share/latentjam/ml`, is inside the program's data
folder (`~/.local/share/latentjam`, the XDG rule): installing replaces only `ml` there, and
uninstalling removes `ml` and leaves the library and settings.

The program is linked against the system's C library and ALSA (`libasound.so.2`); the window's
Wayland or X11 and xkbcommon libraries, and D-Bus, are loaded from the system while it runs. The
archive carries none of them. A program built on Ubuntu 24.04, as the one checked below is, asks
for glibc 2.39 or later (`objdump -T`), so it does not start on older systems. CI therefore builds
its release binary inside Ubuntu 22.04 (the "Release binary, built on Ubuntu 22.04" step of
`.github/workflows/desktop.yml`) and fails if that binary asks for a glibc newer than 2.35; its
tests and the launcher's validation stay on 24.04.

### The C library it needs (measured 2026-12-18, aarch64, Rust 1.98.0, commit bcd3245d6)

| Built on | Newest glibc version asked for | By | Starts on |
|---|---|---|---|
| Ubuntu 24.04 (glibc 2.39) | `GLIBC_2.39` | `pidfd_spawnp`, `pidfd_getpid` | 24.04; not 22.04 (`version 'GLIBC_2.39' not found`) |
| Ubuntu 22.04 (glibc 2.35) | `GLIBC_2.35` | `hypotf` (libm) | 22.04 and 24.04 (window up, sound into nothing) |

The two 2.39 symbols are weak references of Rust's standard library (`std::process`, which tries the
pidfd spawn first where the C library has it): no crate of the workspace names them (`strings` over
the build's `.rlib`s finds them only in `libstd`). A weak reference still carries its version, and
the loader refuses a C library without that version. Built on 22.04 the newest version asked for is
2.35, one symbol (`hypotf`, libm); everything else is 2.34 or older. By its versions that
build also suits Debian 12 (glibc 2.36), which was not run. The 22.04 build's archive also installs
and uninstalls there (`install.sh`, `uninstall.sh`, nothing left); 22.04's `desktop-file-validate`
(0.26) does not know the launcher's `Version=1.5` and reports it as an error, which 24.04's (0.27)
does not. x86-64 was not measured here.

The `--no-ml` archive has the same name as the full one.

## What was checked, and what was not

Checked in Ubuntu 24.04 (`tools/desktop/linux-check`, aarch64, a release build) on 2026-12-18:

- `desktop-file-validate` (0.27) passes the launcher, and the installed one, with no message;
  `shellcheck` (0.9.0) passes the four scripts.
- `install.sh --prefix <temporary folder>`, then `xdg-mime query default` for `audio/flac`,
  `audio/mpeg`, `audio/x-matroska`, `audio/x-mpegurl` and `application/vnd.apple.mpegurl` with
  `XDG_DATA_HOME` at the prefix's `share`: `latentjam.desktop` each time.
- The installed program, started as the launcher's `Exec` would start it with a FLAC file and an
  M3U8 file (sound into nothing, `LATENTJAM_AUDIO_OUTPUT=null`): it played the FLAC file and offered
  to import the playlist. Its window's `WM_CLASS` (`xprop`) was `"latentjam", "latentjam"`; MPRIS
  (`dbus-send`) answered `DesktopEntry` `latentjam`. With a music folder it analysed the files
  with the models from `share/latentjam/ml`, and About offered the Rust standard library notices,
  which only `share/licenses/latentjam/` holds.
- Wayland alone (`DISPLAY` unset, X11 not reachable), with the stand-ins of `desktop/patches/` in
  place of `wayland-protocols-plasma` and `wayland-protocols-misc` (a `ci-release` build): under
  sway 1.9's headless backend with its software renderer, the window stayed up 12 s, `swaymsg -t
  get_tree` showed an `xdg_shell` window with app id `latentjam`, and `WAYLAND_DEBUG=1` showed
  `xdg_toplevel.set_app_id("latentjam")`; with the default renderer (wgpu; no GPU in the
  container, so on Mesa's software drivers) and with `ICED_BACKEND=tiny-skia`. The same app id under KWin
  5.27.11's virtual backend, which did not offer the blur global, so the blur protocol itself was
  not exercised.
- `uninstall.sh` left no file of the package and no file naming it; the folders it shares with
  other programs (`bin`, `share/applications`, the icon folders) and `mimeinfo.cache` stay. Installed
  into `~/.local` over an existing data folder, installing twice and uninstalling kept that
  folder's files.

`desktop/app/tests/linux_desktop_file.rs` holds the launcher's name, types, `StartupWMClass` and
lines, and the icons' sizes, to the program on every system. CI (`.github/workflows/desktop.yml`,
Linux job) builds the archive from the release binary, validates the launcher, lists the archive,
installs it into a temporary prefix and uninstalls it again.

Not checked: a real desktop session (GNOME, KDE Plasma, others) showing the launcher, its icon in
a dock or in the media controls, or "Open With" in a file manager; KWin's blur on a real Plasma
session; an x86-64 archive outside CI; other distributions. The archive is not signed.
