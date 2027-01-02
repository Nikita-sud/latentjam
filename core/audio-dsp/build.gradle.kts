/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
plugins { alias(libs.plugins.androidLibrary) }
val desktopCodecs = providers.gradleProperty("latentjam.desktopCodecs")
    .orElse(providers.environmentVariable("LJ_DESKTOP_CODECS")).orElse("AUTO")

android {
    namespace = "io.github.nikitasud.latentjam.audiodsp"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
        externalNativeBuild { cmake { arguments += listOf("-DANDROID_STL=c++_static", "-DLJ_DESKTOP_CODECS=${desktopCodecs.get()}") } }
        ndk { abiFilters += providers.gradleProperty("latentjam.fdroidAbi").orNull?.let(::listOf) ?: listOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64") }
    }
    externalNativeBuild { cmake { path = file("src/main/cpp/CMakeLists.txt"); version = "3.22.1" } }
}
