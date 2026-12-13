<!-- Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 -->
# macOS package

`package-app.sh` builds `LatentJam.app` for Apple silicon from the Rust workspace in `desktop/`;
with `--dmg` it also writes a disk image. Output goes to `desktop/target/macos/`.

    tools/desktop/macos/package-app.sh --dmg

It needs a Rust toolchain new enough for the workspace (1.88 or later) first in `PATH`, and Xcode's
command line tools (`codesign`, `iconutil`, `sips`, `hdiutil`, `strip`).

## Signing

- Default: an ad-hoc signature. The app runs on the Mac that built it. A copy downloaded from the
  internet is stopped by Gatekeeper (`spctl` answers "rejected") until the user allows it under
  System Settings, Privacy & Security.
- `LATENTJAM_SIGN_IDENTITY="Developer ID Application: ..."` signs with that certificate and the
  hardened runtime. Notarization is a separate step this script does not do.

## What the package holds

The binary (symbols stripped), `Info.plist` (from `Info.plist.in`; bundle id
`io.github.nikitasud.latentjam.desktop`, minimum macOS 14.0), the icon scaled from the iOS app's
1024 px master, and the licence files.
