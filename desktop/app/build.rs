// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows only: gives latentjam.exe its icon and its manifest. Both are in windows/latentjam.res,
// a compiled resource file made ahead of time by tools/windows-resources/make_resources.py; the
// Microsoft linker takes such a file like an object file, so no resource compiler runs here.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/latentjam.res");
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets the package folder");
        println!("cargo:rustc-link-arg-bins={dir}\\windows\\latentjam.res");
    }
}
