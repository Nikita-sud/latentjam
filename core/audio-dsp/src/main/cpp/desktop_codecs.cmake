# Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
# Keep the existing decoders for builds without Rust (including offline F-Droid builders).
# CI passes ON so a missing toolchain can't silently remove the accelerated path.
set(LJ_DESKTOP_CODECS AUTO CACHE STRING "ARM64 desktop analysis decoder: ON, OFF or AUTO")
if(NOT LJ_DESKTOP_CODECS MATCHES "^(AUTO|ON|OFF)$")
    message(FATAL_ERROR "LJ_DESKTOP_CODECS must be AUTO, ON or OFF")
endif()
if(NOT ANDROID_ABI STREQUAL "arm64-v8a" OR LJ_DESKTOP_CODECS STREQUAL "OFF")
    return()
endif()
set(LJ_RUST_TOOLCHAIN 1.98.0)
set(LJ_RUST_TARGET aarch64-linux-android)
find_program(LJ_RUSTUP rustup)
if(LJ_RUSTUP)
    foreach(tool IN ITEMS cargo rustc)
        execute_process(COMMAND "${LJ_RUSTUP}" which --toolchain "${LJ_RUST_TOOLCHAIN}" "${tool}"
            OUTPUT_VARIABLE LJ_${tool} OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
    endforeach()
    if(EXISTS "${LJ_rustc}")
        execute_process(COMMAND "${LJ_rustc}" --print sysroot
            OUTPUT_VARIABLE LJ_SYSROOT OUTPUT_STRIP_TRAILING_WHITESPACE)
    endif()
endif()
if(NOT EXISTS "${LJ_cargo}" OR NOT EXISTS "${LJ_SYSROOT}/lib/rustlib/${LJ_RUST_TARGET}/lib")
    if(LJ_DESKTOP_CODECS STREQUAL "ON")
        message(FATAL_ERROR "Install Rust ${LJ_RUST_TOOLCHAIN} and target ${LJ_RUST_TARGET} with rustup")
    endif()
    message(STATUS "No pinned Rust ARM64 toolchain, using the standard Android analysis decoders")
    return()
endif()
get_filename_component(codec_root "${CMAKE_CURRENT_LIST_DIR}/../../../desktop-codecs" ABSOLUTE)
set(cargo_dir "${CMAKE_CURRENT_BINARY_DIR}/rust")
set(codec_lib "${cargo_dir}/${LJ_RUST_TARGET}/release/liblj_desktop_codecs.a")
file(GLOB_RECURSE codec_sources CONFIGURE_DEPENDS
    "${codec_root}/src/*.rs" "${codec_root}/vendor/*.rs" "${codec_root}/vendor/Cargo.toml")
add_custom_command(OUTPUT "${codec_lib}"
    COMMAND "${CMAKE_COMMAND}" -E env "RUSTC=${LJ_rustc}"
        "CARGO_ENCODED_RUSTFLAGS=--remap-path-prefix=${codec_root}=lj-desktop-codecs"
        "${LJ_cargo}" build --frozen --release --target "${LJ_RUST_TARGET}" --target-dir "${cargo_dir}"
    WORKING_DIRECTORY "${codec_root}"
    DEPENDS ${codec_sources} "${codec_root}/Cargo.toml" "${codec_root}/Cargo.lock"
    VERBATIM)
add_custom_target(lj_build_desktop_codecs DEPENDS "${codec_lib}")
add_dependencies(lj_equalizer lj_build_desktop_codecs)
target_compile_definitions(lj_equalizer PRIVATE LJ_DESKTOP_CODECS=1)
target_link_libraries(lj_equalizer PRIVATE "${codec_lib}" dl log)
target_link_options(lj_equalizer PRIVATE -Wl,--exclude-libs,liblj_desktop_codecs.a)
