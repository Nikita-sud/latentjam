<!-- Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 -->
# macOS package

`package-app.sh` builds `LatentJam.app` for Apple silicon from the Rust workspace in `desktop/`;
with `--dmg` it also writes a disk image. Output goes to `desktop/target/macos/`.

    tools/desktop/macos/package-app.sh --dmg

It needs a Rust toolchain new enough for the workspace (1.88 or later) first in `PATH`, and Xcode's
command line tools (`codesign`, `iconutil`, `sips`, `hdiutil`, `strip`, `swift`).

## Signing

- Default: an ad-hoc signature. The app runs on the Mac that built it. A copy downloaded from the
  internet is stopped by Gatekeeper (`spctl` answers "rejected") until the user allows it under
  System Settings, Privacy & Security.
- `LATENTJAM_SIGN_IDENTITY="Developer ID Application: ..."` signs with that certificate and the
  hardened runtime. Notarization is a separate step this script does not do.

## What the package holds

- The binary (symbols stripped) and `Info.plist` (from `Info.plist.in`; bundle id
  `io.github.nikitasud.latentjam.desktop`, minimum macOS 14.2).
- In `Info.plist`, the audio types the app plays (mp3, flac, ogg, opus, m4a, aac, wav) and the
  playlists it brings in (m3u, m3u8), so Finder
  offers it under Open With and its Dock icon takes dropped files. It does not make itself the
  default player. The files reach the program through `lj_platform::on_files_opened`.
- The languages: `CFBundleLocalizations` in `Info.plist`, and for each a folder
  `<language>.lproj` with `InfoPlist.strings`, the sentences macOS shows when it asks whether the app
  may read a folder. Without them macOS shows its own parts of the app (the file choosers' buttons)
  in English. A language added to `desktop/crates/lj-ui/i18n/desktop` needs both: the test
  `desktop/app/tests/macos_languages.rs` fails until then. The translations have not been reviewed by
  native speakers.
- The icon. `make-icon.swift` puts the iOS app's square 1024 px master on a rounded plate of
  824 px with clear margins and a shadow, the shape macOS icons have; without that the icon stands
  larger than its neighbours in the Dock on macOS 14 and 15.
- `Contents/Resources/ml`: the models and data packs, copied unchanged from
  `androidApp/src/main/assets/ml` with their licence texts. The app finds the folder with
  `lj_platform::bundled_ml_dir()`. `--no-ml` leaves it out.
- The licence files, in `Contents/Resources`: `LICENSE`, `NOTICE`, `THIRD-PARTY-LICENSES.md` (the
  third-party crates and their licences), `THIRD-PARTY-NOTICES.txt` (their licence texts, copyright
  lines and notices, and those of the ported code and the font and icons) and
  `RUST-STD-COPYRIGHT.html` (the Rust standard library's notices, copied from the toolchain that
  built the binary: `share/doc/rust/COPYRIGHT-library.html` under `rustc --print sysroot`). The
  first two third-party files are generated; after a change to `desktop/Cargo.lock` write them again
  with `python3 desktop/tools/third_party_licenses.py` (a test fails until then).

Sizes on 2026-12-14: the app 25 MB (binary 5.2 MB, `ml` 19 MB, of which the three models are
7.4 MB), the disk image 21 MB; with `--no-ml` 5.4 MB and 2.9 MB.
