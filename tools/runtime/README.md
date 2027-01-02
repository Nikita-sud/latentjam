# Mobile inference verification

LatentJam builds the graph reader and kernels in `core/inference` for every mobile target.
The three `.onnx` files are model data. Android links JNI in `liblj_infer.so`
and iOS uses the local `LatentJamInference` pod. The inference build has no remote Cargo
dependencies. Both platforms use Cargo with `--frozen`.

## Prerequisites

Use Rust 1.98.0 via rustup. Install the targets for your platform before the first build.

```sh
rustup toolchain install 1.98.0 --profile minimal \
  --target aarch64-linux-android,armv7-linux-androideabi,i686-linux-android,x86_64-linux-android
rustup toolchain install 1.98.0 --profile minimal \
  --target aarch64-apple-ios,aarch64-apple-ios-sim,x86_64-apple-ios
```

Use JDK 21, Android SDK 36, build tools 36.0.0, NDK 28.2.13676358 and CMake 3.22.1.
The release jobs enable the additional ARM64 analysis decoders. The F-Droid recipe
installs the pinned toolchain for one target per build. Its source scanner sees the
inference sources directly. Updating this recipe requires a matching fdroiddata MR.

## Verification

Run from the repository root. On Linux change `darwin-x86_64` to `linux-x86_64`.

```sh
STRIP="$ANDROID_HOME/ndk/28.2.13676358/toolchains/llvm/prebuilt/darwin-x86_64/bin/llvm-strip"
python3 tools/runtime/build_compact_release.py --strip-tool "$STRIP" --check-only
python3 tools/runtime/build_compact_release.py --strip-tool "$STRIP" --offline
```

The second invocation needs an already populated Gradle cache. Omit `--offline`
to let Gradle resolve normal project dependencies. Add `--allow-dirty` for local
experiments. Such a build cannot receive clean release status.

The wrapper builds the three app splits. It verifies the packaged model hashes,
repeats NDK stripping independently on the local inference library and compares
that result byte-for-byte with each APK. It also checks native dependencies, JNI
entry points, absence of the legacy runtime, ABI identity, DEX registers and
16 KiB alignment on 64-bit APKs. It records source, tool and artifact hashes in
`build/reports/compact-release/provenance.json`. A preflight result covers inputs only.
The Play bundle and universal F-Droid job check all four ABIs, including x86.
`tools/ci/reproducible_android.py` compares two unsigned universal builds from a single snapshot.

Before changing `models.json`, verify the provenance of each replacement model,
its input and output contract, identical Android and iOS assets, and model tests on
both platforms. The file pins SHA-256 hashes of the three exact shipped graphs.

## Android JNI comparison

Use two trusted APKs containing the current models and the same JNI interface.
This probe runs directly through `app_process` and does not install the app. It loads
native code from the APKs with the permissions of the device shell. Use a test
device or emulator. The host needs NumPy, `JAVA_HOME` and `ANDROID_HOME`.

```sh
python3 tools/runtime/compare_android.py \
  --baseline /path/to/baseline.apk --candidate /path/to/candidate.apk \
  --serial "$ANDROID_SERIAL" --sdk "$ANDROID_HOME" \
  --output /tmp/latentjam-inference-comparison --require-bitwise
```

Choose an unused output directory. The probe uses synthetic input by default.
It runs three 10-second waveforms, four token lengths and three semantic batch
sizes. `--parallel` enables the persistent audio worker in both runs. Each log gives
model opening time and the median of five warm calls. `comparison.json` records the
tensor shapes, maximum absolute error, RMS error and byte equality. Without
`--require-bitwise` a finite numerical difference is reported but does not fail
the comparison. Passing this probe alone does not establish retrieval quality.

Optional `--audio` inputs require ffmpeg and at least 30 seconds of audio.
`--listener-vectors` accepts versioned local 384-dimensional float embeddings.
These options copy excerpts or selected vectors to the test device. The probe
removes its temporary directory on exit and leaves host results in `--output`.

## iOS

After `pod install --deployment` and a Debug simulator build, run the check on
the resulting app. It checks linked symbols and runs the three model contracts
on a disposable iPhone simulator.

```sh
python3 tools/ci/ios_verify.py --smoke build/ios/Build/Products/Debug-iphonesimulator/LatentJam.app
```
