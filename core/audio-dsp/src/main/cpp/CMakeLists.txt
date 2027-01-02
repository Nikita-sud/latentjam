# Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
cmake_minimum_required(VERSION 3.22.1)
project(latentjam_equalizer LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
add_library(lj_equalizer SHARED lj_equalizer.cpp lj_loudness.cpp vendor/libebur128/ebur128.c)
# Apple's ALAC decoder (Apache-2.0): Android has none, so Apple Lossless .m4a would play silently (issue #34).
set(LJ_ALAC_SOURCES vendor/alac/ALACDecoder.cpp vendor/alac/ALACBitUtilities.c vendor/alac/EndianPortable.c
    vendor/alac/ag_dec.c vendor/alac/dp_dec.c vendor/alac/matrix_dec.c)
# Apple's code counts on 32-bit sums wrapping around, which C leaves undefined: without this the optimiser decodes some
# 32-bit packets wrong.
set_source_files_properties(${LJ_ALAC_SOURCES} PROPERTIES COMPILE_OPTIONS -fwrapv)
# LatentJam's own AAC decoder: the system one of older Android versions drops frames of ordinary files (issue #47).
set(LJ_AAC_SOURCES aac/lj_aac.cpp aac/lj_aac_sbr.cpp aac/lj_aac_ps.cpp)
target_compile_options(lj_equalizer PRIVATE -O3 -ffp-contract=off -fno-fast-math)
target_include_directories(lj_equalizer PRIVATE vendor/libebur128/queue)
if(UNIX AND NOT APPLE)
    target_link_libraries(lj_equalizer PRIVATE m)
endif()
if(ANDROID)
    include(desktop_codecs.cmake)
    target_sources(lj_equalizer PRIVATE lj_desktop_jni.cpp)
    target_sources(lj_equalizer PRIVATE lj_equalizer_jni.cpp lj_loudness_jni.cpp lj_alac_jni.cpp ${LJ_ALAC_SOURCES}
        lj_aac_jni.cpp ${LJ_AAC_SOURCES})
    # Keep stripped build IDs independent of the absolute checkout/build directories.
    target_compile_options(lj_equalizer PRIVATE
        "-ffile-prefix-map=${CMAKE_CURRENT_SOURCE_DIR}=."
        "-fdebug-prefix-map=${CMAKE_BINARY_DIR}=.")
    target_link_options(lj_equalizer PRIVATE -Wl,-z,max-page-size=16384)
elseif(LJ_EQ_JNI)
    find_package(JNI REQUIRED)
    target_include_directories(lj_equalizer PRIVATE ${JNI_INCLUDE_DIRS})
    target_sources(lj_equalizer PRIVATE lj_equalizer_jni.cpp lj_loudness_jni.cpp lj_alac_jni.cpp ${LJ_ALAC_SOURCES}
        lj_aac_jni.cpp ${LJ_AAC_SOURCES})
endif()
if(LJ_EQ_TESTS)
    enable_testing()
    add_executable(lj_equalizer_test tests/lj_equalizer_test.cpp)
    find_package(Threads REQUIRED)
    target_link_libraries(lj_equalizer_test PRIVATE lj_equalizer Threads::Threads)
    target_include_directories(lj_equalizer_test PRIVATE .)
    target_compile_options(lj_equalizer_test PRIVATE -ffp-contract=off -fno-fast-math)
    add_test(NAME equalizer COMMAND lj_equalizer_test)
    add_executable(lj_loudness_test tests/lj_loudness_test.cpp)
    target_include_directories(lj_loudness_test PRIVATE .)
    target_link_libraries(lj_loudness_test PRIVATE lj_equalizer Threads::Threads)
    add_test(NAME loudness COMMAND lj_loudness_test)
    add_executable(lj_aac_test tests/lj_aac_test.cpp ${LJ_AAC_SOURCES})
    target_compile_options(lj_aac_test PRIVATE -ffp-contract=off -fno-fast-math)
    add_test(NAME aac COMMAND lj_aac_test)
    add_executable(lj_alac_test tests/lj_alac_test.cpp ${LJ_ALAC_SOURCES})
    add_test(NAME alac COMMAND lj_alac_test)
    # Decodes an ADTS file to raw PCM, for tools/aac/compare.py.
    add_executable(lj_aac_tool tests/lj_aac_tool.cpp ${LJ_AAC_SOURCES})
    # The library's arithmetic: without these the tool's samples differ from the app's in their last bits.
    target_compile_options(lj_aac_tool PRIVATE -O3 -ffp-contract=off -fno-fast-math)
endif()

option(LJ_EQ_APPLE_TESTS "Run AVAudioEngine tests (requires available host CoreAudio services)" OFF)
if(APPLE AND LJ_EQ_TESTS AND LJ_EQ_APPLE_TESTS)
    enable_language(OBJCXX)
    add_executable(lj_ios_effect_test tests/ios_effect_test.mm lj_equalizer_ios.mm)
    target_include_directories(lj_ios_effect_test PRIVATE .)
    target_compile_options(lj_ios_effect_test PRIVATE -fobjc-arc -ffp-contract=off -fno-fast-math)
    target_link_libraries(lj_ios_effect_test PRIVATE lj_equalizer "-framework AVFoundation" "-framework AudioToolbox" "-framework Foundation" objc)
    target_link_options(lj_ios_effect_test PRIVATE "-Wl,-rpath,$<TARGET_FILE_DIR:lj_equalizer>")
    add_test(NAME apple_audio_unit COMMAND lj_ios_effect_test)
endif()
