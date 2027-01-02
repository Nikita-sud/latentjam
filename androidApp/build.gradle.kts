/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
import com.android.build.api.artifact.SingleArtifact
import java.io.ByteArrayOutputStream
import java.util.Properties
import javax.inject.Inject
import org.gradle.process.ExecOperations
import org.gradle.work.DisableCachingByDefault

plugins {
    alias(libs.plugins.androidApplication)
}

// The Google Play upload key lives outside the repository; `keystore.properties` at the root
// (git-ignored) names it. It is used ONLY when a build asks for it with
// `-Platentjam.playSigning=true`: GitHub releases get their key after the build, see buildTypes below.
val playSigningRequested = providers.gradleProperty("latentjam.playSigning").orNull == "true"
// `-Platentjam.fdroid=true` is what F-Droid's build server passes: one universal APK, no ABI
// splits (they would share a versionCode, and fdroidserver expects exactly one output), and
// no signing at all, because F-Droid signs with its own key after the build.
val fdroidBuild = providers.gradleProperty("latentjam.fdroid").orNull == "true"
// `-Platentjam.fdroidAbi=<abi>` (with latentjam.fdroid): F-Droid builds one APK per ABI, one recipe entry each, instead
// of the universal one. Every ABI split, in every channel, carries its own versionCode (abiVersionCode below), so
// the four APKs of one release never share a code and an upgrade never goes down.
val fdroidAbi: String? = providers.gradleProperty("latentjam.fdroidAbi").orNull
/** The last digit of an ABI split's versionCode: base × 10 + this. */
val abiVersionDigits = mapOf("armeabi-v7a" to 1, "arm64-v8a" to 2, "x86" to 3, "x86_64" to 4)
require(fdroidAbi == null || (fdroidBuild && fdroidAbi in abiVersionDigits)) {
    "latentjam.fdroidAbi needs latentjam.fdroid=true and one of ${abiVersionDigits.keys}"
}
// `-Platentjam.unsigned=true`: a release build with no signature at all — what tools/release/build.sh builds for
// GitHub and Play, signed afterwards (CI behind the owner's approval, or locally with an interactive password).
// Without it a plain release build is signed with the host's debug key.
val unsignedRequested = providers.gradleProperty("latentjam.unsigned").orNull == "true"
// `-Platentjam.bundle=true`: ABI splits off, as `bundleRelease` needs (Google Play splits by ABI itself).
// `latentjam.playSigning=true` implies it.
val bundleRequested = providers.gradleProperty("latentjam.bundle").orNull == "true" || playSigningRequested
require(!(unsignedRequested && playSigningRequested)) {
    "latentjam.unsigned and latentjam.playSigning exclude each other"
}
val uploadKeystore: Properties? = rootProject.file("keystore.properties")
    .takeIf { it.isFile }
    ?.let { file -> Properties().apply { file.inputStream().use(::load) } }
if (playSigningRequested) {
    requireNotNull(uploadKeystore) {
        "latentjam.playSigning=true needs keystore.properties at the repository root"
    }
}

// Deliberately a ZERO-SOURCE packaging shell: AGP 9 forbids pairing
// com.android.application with the KMP plugin AND with the classic
// org.jetbrains.kotlin.android plugin, so every line of Kotlin — including
// MainActivity — lives in :composeApp (androidMain), compiled by the proven
// KMP toolchain. This module contributes only the manifest, launcher
// resources, and packaging identity.
android {
    namespace = "io.github.nikitasud.latentjam.app.android"
    compileSdk = 36

    defaultConfig {
        // ".kmp" suffix lets this build coexist on-device with another
        // LatentJam build during development. Drop the suffix when this
        // becomes the only one.
        applicationId = "io.github.nikitasud.latentjam.kmp"
        minSdk = 24
        targetSdk = 36
        versionCode = 52
        versionName = "1.0.0"
    }

    if (uploadKeystore != null) {
        signingConfigs.create("upload") {
            storeFile = file(uploadKeystore.getProperty("storeFile"))
            storePassword = uploadKeystore.getProperty("storePassword")
            keyAlias = uploadKeystore.getProperty("keyAlias")
            keyPassword = uploadKeystore.getProperty("keyPassword")
        }
    }

    // The map refresh test build's debug switch (buildTypes.debug).
    buildFeatures { resValues = true }

    buildTypes {
        // A separate application and data directory for local debug and optimized previews.
        // The normal APK and Play builds keep their existing identity.
        if (providers.gradleProperty("latentjam.preview").orNull == "true") {
            listOf("debug", "release").forEach { variant ->
                getByName(variant) {
                    applicationIdSuffix = ".preview"
                    versionNameSuffix = "-preview"
                }
            }
        }
        debug {
            // `-Platentjam.mapRefreshTestBuild=true`: a debug test build with the Map refresh (and region
            // identity, which follows it) on from the first launch. The app reads it only when debuggable.
            resValue(
                "bool",
                "map_refresh_test_build",
                (providers.gradleProperty("latentjam.mapRefreshTestBuild").orNull == "true").toString(),
            )
        }
        release {
            // Compose, Media3 and the local model pipeline all benefit from ahead-of-time R8
            // optimization. Debug remains intentionally untouched for useful stack traces.
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            // The debug key is for local builds only. A GitHub release is built unsigned and signed afterwards with
            // the release key (tools/release/build.sh, .github/workflows/release.yml), which a check of the
            // certificate enforces. Google Play is a separate channel with its own signature (Play App Signing
            // re-signs uploads anyway), so only a build that asks for it, `bundleRelease -Platentjam.playSigning=true`,
            // uses the upload key.
            signingConfig = when {
                playSigningRequested -> signingConfigs.getByName("upload")
                fdroidBuild || unsignedRequested -> null
                else -> signingConfigs.getByName("debug")
            }
        }
        create("benchmark") {
            initWith(getByName("release"))
            applicationIdSuffix = ".benchmark"
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += "release"
            // Generate readable rules first, then measure the same optimized build with/without them.
            if (providers.gradleProperty("latentjam.profileGeneration").orNull == "true") {
                isMinifyEnabled = false
                isShrinkResources = false
            }
        }
    }

    // One APK per ABI. Splits apply to every build type, so x86_64 stays in the list for Intel-hosted
    // emulators — the release upload simply never includes that file. A Play bundle splits by
    // ABI on Google's side and AGP refuses to build one while these splits are on, so a bundle
    // build (latentjam.bundle, or latentjam.playSigning) turns them off.
    packaging {
        // F-Droid serves one universal APK, so its download size matters more than the
        // install-time extraction that compressed native libraries cost. The other channels
        // keep AGP's default: uncompressed, page-aligned libraries loaded straight from the APK.
        jniLibs.useLegacyPackaging = fdroidBuild
    }

    // The artist knowledge pack and the entity index are read in place, a few bytes per lookup, so
    // the app maps them from the APK instead of copying 12 MB onto a Java heap that is 48 MB in all
    // on the smallest devices (core/smart's assetBytes). Only an uncompressed entry can be mapped;
    // storing these two costs the APK about 1.1 MB.
    androidResources {
        noCompress += listOf("music_entities_250k.bin", "artist_knowledge.bin")
    }

    splits {
        abi {
            isEnable = !bundleRequested && (!fdroidBuild || fdroidAbi != null)
            reset()
            if (fdroidAbi != null) include(fdroidAbi) else include("arm64-v8a", "armeabi-v7a", "x86_64")
            isUniversalApk = false
        }
    }
}

// Per-ABI versionCodes: base × 10 + the ABI's digit for every split APK; a universal APK (the Play bundle's input, the
// plain F-Droid build) keeps the base. Read now, as a plain Int: the configuration cache cannot store this script.
val baseVersionCode: Int = checkNotNull(android.defaultConfig.versionCode)
androidComponents {
    onVariants { variant ->
        for (output in variant.outputs) {
            val abi = output.filters
                .firstOrNull { it.filterType == com.android.build.api.variant.FilterConfiguration.FilterType.ABI }
                ?.identifier ?: continue
            output.versionCode.set(baseVersionCode * 10 + abiVersionDigits.getValue(abi))
        }
    }
}

// Device-targeted builds compile the first supported ABI in Studio's preference list. Validate it instead of
// disabling the gate for the very APK used in release device checks.
val buildOnlyTargetAbi = providers.gradleProperty("android.buildOnlyTargetAbi").orNull != "false"
val supportedDeviceAbis = setOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64")
// A plain list, read now: a provider lambda would capture this script, which the configuration cache
// cannot store, and every release build would then fail.
val deviceAbis: List<String> = providers.gradleProperty("android.injected.build.abi").orNull
    ?.takeIf { buildOnlyTargetAbi }
    ?.split(',')?.map(String::trim)
    ?.firstOrNull { it in supportedDeviceAbis }
    ?.let { listOf(it) }
    .orEmpty()
androidComponents {
    onVariants { variant ->
        val variantName = variant.name.replaceFirstChar(Char::uppercaseChar)
        val verify = tasks.register<CheckNativeLibraries>("check${variantName}NativeLibraries") {
            group = LifecycleBasePlugin.VERIFICATION_GROUP
            description = "Fails when an ABI of this build lacks LatentJam's native libraries."
            nativeLibraries.set(variant.artifacts.get(SingleArtifact.MERGED_NATIVE_LIBS))
            requestedAbis.set(deviceAbis.ifEmpty { listOfNotNull(fdroidAbi) })
        }
        tasks.named { it == "assemble$variantName" || it == "bundle$variantName" }
            .configureEach { dependsOn(verify) }
        // R8 mis-encodes a method that needs more than 256 registers, and the verifier then rejects
        // its class at launch: the 0.8.1 candidate fe24e12c crashed on start in every release build.
        // Every release channel, including universal and device-targeted APKs, runs the gate.
        if (variant.buildType == "release") {
            val registers = tasks.register<CheckDexRegisters>("check${variantName}DexRegisters") {
                group = LifecycleBasePlugin.VERIFICATION_GROUP
                description = "Fails when a method of this build's APKs needs more than 255 registers."
                apks.set(variant.artifacts.get(SingleArtifact.APK))
                mapping.set(variant.artifacts.get(SingleArtifact.OBFUSCATION_MAPPING_FILE))
                script.set(rootProject.layout.projectDirectory.file("tools/release/check-dex-registers.py"))
                report.set(layout.buildDirectory.file("reports/dex-registers/${variant.name}.txt"))
            }
            // The Play bundle carries the same R8 output, so it waits for the same gate.
            tasks.named { it == "assemble$variantName" || it == "bundle$variantName" }.configureEach { dependsOn(registers) }
        }
    }
}

/**
 * Runs tools/release/check-dex-registers.py over the APKs in [apks]: fails when a method needs more
 * than 255 registers or the check cannot run (for example no python3 or no SDK dexdump).
 */
@DisableCachingByDefault(because = "Reading the DEX again is as quick as a cache lookup")
abstract class CheckDexRegisters : DefaultTask() {

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.NAME_ONLY)
    abstract val apks: DirectoryProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val mapping: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val script: RegularFileProperty

    @get:OutputFile
    abstract val report: RegularFileProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @TaskAction
    fun check() {
        val files = apks.get().asFile.listFiles().orEmpty().filter { it.name.endsWith(".apk") }.sortedBy { it.name }
        val output = ByteArrayOutputStream()
        val exitValue = try {
            execOperations.exec {
                commandLine(
                    listOf("python3", script.get().asFile.path, "--mapping", mapping.get().asFile.path) +
                        files.map { it.path },
                )
                standardOutput = output
                errorOutput = output
                isIgnoreExitValue = true
            }.exitValue
        } catch (failure: GradleException) {
            output.write("${failure.message}\n".toByteArray())
            2
        }
        val text = output.toString(Charsets.UTF_8)
        report.get().asFile.writeText(text)
        when (exitValue) {
            0 -> logger.info(text)
            1 -> throw GradleException("A method needs more than 255 registers; R8 mis-encodes it:\n$text")
            else -> throw GradleException(
                "Could not check the DEX register counts (exit $exitValue); " +
                    "release verification is incomplete. Install python3 and Android SDK build-tools " +
                    "and rerun checkReleaseDexRegisters:\n$text",
            )
        }
    }
}

/** Checks every native library required by a packaged runtime, including targeted device builds. */
@DisableCachingByDefault(because = "Listing the libraries again is as quick as a cache lookup")
abstract class CheckNativeLibraries : DefaultTask() {

    @get:InputFiles
    @get:IgnoreEmptyDirectories
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val nativeLibraries: DirectoryProperty

    @get:Input
    abstract val requestedAbis: ListProperty<String>

    @TaskAction
    fun check() {
        val abis = nativeLibraries.get().asFile.resolve("lib").listFiles().orEmpty().filter { it.isDirectory }
        val requested = requestedAbis.get().toSet()
        val selected = abis.filter { requested.isEmpty() || it.name in requested }
        val absentAbis = requested - selected.map { it.name }.toSet()
        val legacy = abis.flatMap { abi ->
            abi.listFiles().orEmpty().filter { it.name.contains("onnxruntime", ignoreCase = true) || it.name == "libljq4.so" }
        }
        if (legacy.isNotEmpty()) throw GradleException("Unexpected legacy inference libraries: $legacy")
        val missing = selected.flatMap { abi ->
            listOf("liblj_infer.so", "libljmap.so", "liblj_equalizer.so")
                .filterNot { abi.resolve(it).isFile }.map { "${abi.name}/$it" }
        }
            .sorted()
        if (selected.isEmpty() || absentAbis.isNotEmpty() || missing.isNotEmpty()) {
            throw GradleException(
                "Native packaging is incomplete. Missing ABIs: $absentAbis; libraries: $missing. " +
                    "Every packaged ABI needs inference, map and audio DSP libraries.",
            )
        }
    }
}

dependencies {
    implementation(project(":composeApp"))
    implementation("androidx.profileinstaller:profileinstaller:1.4.1")
}
