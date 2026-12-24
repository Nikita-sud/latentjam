<!-- Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 -->
# Windows installer

`package.ps1` builds `LatentJam-<version>-windows-<arch>-setup.exe` from an already built
`latentjam.exe` with [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`latentjam.iss`). Output
goes to `desktop/target/windows/`.

    pwsh tools/desktop/windows/package.ps1    # -Arch arm64 for a Windows on Arm build

It needs Inno Setup 6 (`ISCC.exe` in `PATH` or in its usual folder). GitHub's `windows-2025` and
`windows-11-arm` runners have it.

## Building the program

With Rust's own `gnullvm` toolchain, which brings its linker: neither Visual Studio nor the Windows
SDK is needed, and none of Microsoft's code gets into the program. In `desktop/`, for x64 (on
Windows on Arm put `aarch64` for `x86_64`):

    rustup toolchain install 1.98.0-x86_64-pc-windows-gnullvm --profile minimal
    python tools/windows-gnullvm/import_libs.py x86_64 target/import-libs/x86_64
    cargo +1.98.0-x86_64-pc-windows-gnullvm build --locked --release

`desktop/.cargo/config.toml` has the linker's settings and says why each is there. `import_libs.py`
writes import libraries for four system DLLs that the toolchain lacks; once is enough.

The installer's licence files are written for this build. A program built with Microsoft's toolchain
holds other start-up code and asks for `vcruntime140.dll`: do not package one. CI checks what it
built (`desktop.yml`, "What the Windows program is made of"):

- `tools/windows-gnullvm/pe_imports.py` fails if the program asks for a compiler's run-time DLL;
- `tools/windows-gnullvm/link_map.py` fails if the linker took an object from the toolchain's C
  libraries that is not in `objects.txt`, the list of those whose licence was read.

For another Rust version read the licences again first: the head of `objects.txt` says of what.

## What the installer does

- Installs for the current user, without administrator rights, into
  `%LOCALAPPDATA%\Programs\LatentJam`. The first page offers "for all users" instead; that one
  asks for administrator rights and installs into `Program Files`.
- Puts `latentjam.exe`, the licence files (see below) and the `ml` folder (the models and data packs, copied
  unchanged from `androidApp/src/main/assets/ml` with their licence texts) there. The program finds
  the folder with `lj_platform::bundled_ml_dir()`. `-NoMl` leaves it out.
- Adds one shortcut to the Start menu. It carries the id `LatentJam.Desktop`
  (`lj_platform::APP_USER_MODEL_ID`), which the running program names too: that is where Windows
  takes the name and the icon it shows in the media panel.
- Registers the uninstaller under "Installed apps".
- Does not make the program the default player, adds no file types, no start with Windows, no
  desktop shortcut.
- Leaves the user's library and settings (`%APPDATA%\LatentJam`, `%LOCALAPPDATA%\LatentJam`)
  alone, when installing over an older version and when uninstalling.
- Asks the running program to close, both for an update and for uninstalling: it saves and ends.
  When it does not end, the uninstaller removes nothing: it asks the person to close the program,
  or, run silently, stops with an error.

## Licence files

`LICENSE.txt` and `NOTICE.txt` (the app's own), `THIRD-PARTY-LICENSES.md` (the third-party crates
and their licences), `THIRD-PARTY-NOTICES.txt` (their licence texts, copyright lines and notices, and
those of the ported code, the font and icons, and the C start-up code and unwinder in the program) and `RUST-STD-COPYRIGHT.html` (the Rust standard
library's notices, which `package.ps1` copies from the toolchain that builds the workspace:
`share\doc\rust\COPYRIGHT-library.html` under `rustc --print sysroot`). The two third-party files
are generated; after a change to `desktop/Cargo.lock` write them again with
`python3 desktop/tools/third_party_licenses.py` (a test fails until then).

## Signing

The installer and the program are not signed. Windows SmartScreen then warns about a file
downloaded from the internet ("Windows protected your PC"); the user has to choose "More info",
"Run anyway". Signing needs a code-signing certificate and is not set up.

## Checking it

`check-installer.ps1` installs silently into a temporary folder, checks the files, the shortcut
and its id, the uninstaller's registration, updates over the running program, then uninstalls,
also while the program runs, and checks that all of it is gone. It is meant for CI: on a computer with LatentJam installed it would replace that installation.

    pwsh tools/desktop/windows/check-installer.ps1 -Setup <installer> -Exe desktop/target/release/latentjam.exe
