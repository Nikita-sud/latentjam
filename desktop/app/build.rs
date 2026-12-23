// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Windows only: gives latentjam.exe its icon and its manifest. Both are in windows/latentjam.res,
// a compiled resource file made ahead of time by tools/windows-resources/make_resources.py; the
// Microsoft linker and LLVM's take such a file like an object file, so no resource compiler runs
// here.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/latentjam.res");
    println!("cargo:rerun-if-env-changed=LJ_LINK_MAP");
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets the package folder");
    if target("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bins={dir}\\windows\\latentjam.res");
    } else if target("CARGO_CFG_TARGET_ENV") == "gnu" && target("CARGO_CFG_TARGET_ABI") == "llvm" {
        // `*-pc-windows-gnullvm`, linked by LLD itself (.cargo/config.toml), without a compiler
        // in between: the arguments are the linker's own.
        println!("cargo:rustc-link-arg-bins={dir}/windows/latentjam.res");
        // For CI: a file to list what went into the program, and from which library.
        if let Ok(map) = std::env::var("LJ_LINK_MAP") {
            println!("cargo:rustc-link-arg-bins=-Map={map}");
        }
    }
}
