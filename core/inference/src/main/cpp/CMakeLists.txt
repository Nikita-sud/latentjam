# Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
cmake_minimum_required(VERSION 3.22.1)
project(lj_infer CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
add_compile_options(-ffp-contract=off -fno-fast-math)

option(LJ_INFERENCE_TESTS "Check SIMD dots and the SMART hub against portable arithmetic" OFF)
if(LJ_INFERENCE_TESTS)
    enable_testing()
    add_executable(ljdots_test ../../test/cpp/ljdots_test.cc ljdots.cc)
    target_include_directories(ljdots_test PRIVATE .)
    target_compile_options(ljdots_test PRIVATE -O2)
    add_test(NAME ljdots COMMAND ljdots_test)
    set_tests_properties(ljdots PROPERTIES SKIP_RETURN_CODE 77)
endif()
if(NOT ANDROID)
    return()
endif()

set(target_arm64-v8a aarch64-linux-android)
set(target_armeabi-v7a armv7-linux-androideabi)
set(target_x86 i686-linux-android)
set(target_x86_64 x86_64-linux-android)
set(triple "${target_${ANDROID_ABI}}")
if(NOT triple)
    message(FATAL_ERROR "Unsupported ABI: ${ANDROID_ABI}")
endif()
set(toolchain 1.98.0)
find_program(rustup rustup REQUIRED)
foreach(tool IN ITEMS cargo rustc)
    execute_process(COMMAND "${rustup}" which --toolchain "${toolchain}" "${tool}"
        OUTPUT_VARIABLE ${tool} OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
endforeach()
execute_process(COMMAND "${rustc}" --print sysroot OUTPUT_VARIABLE sysroot
    OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
if(NOT EXISTS "${sysroot}/lib/rustlib/${triple}/lib")
    message(FATAL_ERROR "Install the inference target with rustup target add --toolchain ${toolchain} ${triple}")
endif()

get_filename_component(root "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
set(src "${root}/rust")
set(out "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(archive "${out}/${triple}/release/liblj_infer_mobile.a")
file(GLOB_RECURSE inputs CONFIGURE_DEPENDS "${src}/src/*.rs" "${src}/lj-infer/src/*.rs")
add_custom_command(OUTPUT "${archive}"
    COMMAND "${CMAKE_COMMAND}" -E env "RUSTC=${rustc}"
        "CARGO_ENCODED_RUSTFLAGS=--remap-path-prefix=${src}=lj-inference"
        "${cargo}" build --lib --release --frozen --target "${triple}" --target-dir "${out}"
    WORKING_DIRECTORY "${src}"
    DEPENDS ${inputs} "${src}/Cargo.toml" "${src}/Cargo.lock" "${src}/lj-infer/Cargo.toml"
    VERBATIM)
add_custom_target(inference_archive DEPENDS "${archive}")
add_library(lj_infer SHARED inference_jni.cc ljdots.cc ljdots_jni.cc)
add_dependencies(lj_infer inference_archive)
target_include_directories(lj_infer PRIVATE "${root}/include")
target_compile_options(lj_infer PRIVATE -O3 -fvisibility=hidden -fno-exceptions -fno-rtti
    "-ffile-prefix-map=${root}=core/inference" "-fdebug-prefix-map=${CMAKE_BINARY_DIR}=.")
target_link_libraries(lj_infer PRIVATE "${archive}" dl log m)
target_link_options(lj_infer PRIVATE -Wl,--gc-sections -Wl,-z,max-page-size=16384
    -Wl,--exclude-libs,liblj_infer_mobile.a)
