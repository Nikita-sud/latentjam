/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
plugins { alias(libs.plugins.androidLibrary) }

val abi = providers.gradleProperty("latentjam.fdroidAbi").orNull

android {
    namespace = "io.github.nikitasud.latentjam.inference"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
        externalNativeBuild { cmake { arguments += "-DANDROID_STL=c++_static" } }
        ndk { abiFilters += abi?.let(::listOf) ?: listOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64") }
    }
    externalNativeBuild { cmake { path = file("src/main/cpp/CMakeLists.txt"); version = "3.22.1" } }
}
