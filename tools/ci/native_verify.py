#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Verify vendored bytes/notices, then exercise native contracts on the host."""
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

def main():
    vendor = ROOT / "core/map-native/src/main/cpp/vendor"
    manifest = json.loads((vendor / "manifest.sha256.json").read_text())
    actual = {p.relative_to(vendor).as_posix() for p in vendor.rglob("*")
              if p.is_file() and p.name != "manifest.sha256.json"}
    if actual != set(manifest):
        raise SystemExit("Review added/removed vendored files before changing the manifest")
    for name, sha in manifest.items():
        if hashlib.sha256((vendor / name).read_bytes()).hexdigest() != sha:
            raise SystemExit("Modified vendored source: " + name)
    notices = (ROOT / "core/map-native/THIRD-PARTY-NOTICES.txt").read_bytes()
    for path in ("androidApp/src/main/assets/ml", "iosApp/iosApp/ml"):
        if (ROOT / path / "MAP-NATIVE-NOTICES.txt").read_bytes() != notices:
            raise SystemExit("Bundled map notices differ: " + path)
    if b"This product includes software developed by the Delft University of Technology." not in notices:
        raise SystemExit("Missing BSD acknowledgement")
    signalsmith = ROOT / "core/audio-dsp/src/main/cpp/vendor/signalsmith"
    expected_files = set()
    for line in (signalsmith / "UPSTREAM.txt").read_text().splitlines():
        if "  " in line and len(line.split("  ")[0]) == 64:
            expected, filename = line.split("  ", 1)
            expected_files.add(filename)
            if hashlib.sha256((signalsmith / filename).read_bytes()).hexdigest() != expected:
                raise SystemExit("Modified Signalsmith source: " + filename)
    if expected_files != {p.name for p in signalsmith.iterdir() if p.is_file() and p.name != "UPSTREAM.txt"}:
        raise SystemExit("Signalsmith manifest does not cover the vendored files")
    signalsmith_notice = (ROOT / "composeApp/src/commonMain/composeResources/files/licenses/signalsmith-dsp.txt").read_text()
    if (signalsmith / "LICENSE.txt").read_text().strip() not in signalsmith_notice:
        raise SystemExit("Missing Signalsmith license notice")
    ebur = ROOT / "core/audio-dsp/src/main/cpp/vendor/libebur128"
    for line in (ebur / "UPSTREAM.txt").read_text().splitlines():
        if "  " in line and len(line.split("  ")[0]) == 64:
            expected, filename = line.split("  ", 1)
            if hashlib.sha256((ebur / filename).read_bytes()).hexdigest() != expected:
                raise SystemExit("Modified libebur128 source: " + filename)
    bundled_notice = (ROOT / "composeApp/src/commonMain/composeResources/files/licenses/libebur128.txt").read_text()
    if (ebur / "COPYING").read_text() not in bundled_notice or (ebur / "queue/sys/queue.h").read_text().split("#ifndef")[0].rstrip() not in bundled_notice:
        raise SystemExit("Missing libebur128 MIT/BSD notices")
    alac = ROOT / "core/audio-dsp/src/main/cpp/vendor/alac"
    # These files carry LatentJam's marked fixes (vendor/alac/README.md); every other file is Apple's, unchanged.
    alac_changed = {"ALACDecoder.cpp", "ALACDecoder.h", "EndianPortable.c", "ag_dec.c", "aglib.h"}
    alac_files = set()
    for line in (alac / "UPSTREAM.txt").read_text().splitlines():
        if "  " in line and len(line.split("  ")[0]) == 64:
            expected, filename = line.split("  ", 1)
            alac_files.add(filename)
            text = (alac / filename).read_bytes()
            if filename in alac_changed:
                if b"LatentJam:" not in text:
                    raise SystemExit("ALAC fix marker missing: " + filename)
            elif hashlib.sha256(text).hexdigest() != expected:
                raise SystemExit("Modified ALAC source: " + filename)
    if alac_files != {p.name for p in alac.iterdir() if p.is_file() and p.name not in ("UPSTREAM.txt", "README.md")}:
        raise SystemExit("ALAC manifest does not cover the vendored files")
    if (alac / "LICENSE").read_text().strip() not in (ROOT / "composeApp/src/commonMain/composeResources/files/licenses/apple-alac.txt").read_text():
        raise SystemExit("Missing Apple ALAC license notice")
    for path in ("androidApp/src/main/assets/ml", "iosApp/iosApp/ml"):
        engine_notice = (ROOT / path / "LICENSE-MODEL.txt").read_text()
        for holder in ("Copyright (c) Microsoft Corporation", "Copyright (C) 2007  Julien Pommier"):
            if holder not in engine_notice:
                raise SystemExit("Missing inference engine notice (" + holder + "): " + path)
    opus = ROOT / "core/audio-dsp/desktop-codecs/vendor/lj-codec-opus/COPYING.libopus"
    if (ROOT / "androidApp/src/main/assets/LICENSE-libopus.txt").read_bytes() != opus.read_bytes():
        raise SystemExit("The bundled libopus notice differs from the vendored one")
    inference = ROOT / "build" / "inference-contracts"
    subprocess.run(["cmake", "-S", str(ROOT / "core/inference/src/main/cpp"), "-B", str(inference),
                    "-DLJ_INFERENCE_TESTS=ON", "-DCMAKE_BUILD_TYPE=Release"], check=True)
    subprocess.run(["cmake", "--build", str(inference), "--parallel", "2"], check=True)
    subprocess.run(["ctest", "--test-dir", str(inference), "--no-tests=error", "--output-on-failure"], check=True)

    audio_build = ROOT / "build/audio-contracts"
    subprocess.run(["cmake", "-S", str(ROOT / "core/audio-dsp/src/main/cpp"), "-B", str(audio_build),
                    "-DLJ_EQ_TESTS=ON", "-DCMAKE_BUILD_TYPE=Debug",
                    "-DCMAKE_C_FLAGS=-fsanitize=address,undefined -fno-omit-frame-pointer",
                    "-DCMAKE_CXX_FLAGS=-fsanitize=address,undefined -fno-omit-frame-pointer",
                    "-DCMAKE_EXE_LINKER_FLAGS=-fsanitize=address,undefined",
                    "-DCMAKE_SHARED_LINKER_FLAGS=-fsanitize=address,undefined"], check=True)
    subprocess.run(["cmake", "--build", str(audio_build), "--parallel", "2"], check=True)
    subprocess.run(["ctest", "--test-dir", str(audio_build), "--output-on-failure"], check=True)
    audio_tsan = ROOT / "build/audio-contracts-tsan"
    if audio_tsan.exists():
        shutil.rmtree(audio_tsan)
    tsan_compilers = []
    if sys.platform.startswith("linux"):
        clang = shutil.which("clang")
        clangxx = shutil.which("clang++")
        if clang and clangxx:
            tsan_compilers = [f"-DCMAKE_C_COMPILER={clang}", f"-DCMAKE_CXX_COMPILER={clangxx}"]
    subprocess.run(["cmake", "-S", str(ROOT / "core/audio-dsp/src/main/cpp"), "-B", str(audio_tsan),
                    "-DLJ_EQ_TESTS=ON", "-DCMAKE_BUILD_TYPE=Debug", *tsan_compilers,
                    "-DCMAKE_C_FLAGS=-fsanitize=thread -fno-omit-frame-pointer",
                    "-DCMAKE_CXX_FLAGS=-fsanitize=thread -fno-omit-frame-pointer",
                    "-DCMAKE_EXE_LINKER_FLAGS=-fsanitize=thread",
                    "-DCMAKE_SHARED_LINKER_FLAGS=-fsanitize=thread"], check=True)
    subprocess.run(["cmake", "--build", str(audio_tsan), "--parallel", "2"], check=True)
    tsan_ctest = ["ctest", "--test-dir", str(audio_tsan), "--output-on-failure"]
    # Linux kernels >= 6.6 default vm.mmap_rnd_bits=32, which aborts older TSan runtimes unless ASLR is disabled.
    if sys.platform.startswith("linux") and shutil.which("setarch"):
        arch = platform.machine()
        if subprocess.run(["setarch", arch, "-R", "true"], capture_output=True).returncode == 0:
            tsan_ctest = ["setarch", arch, "-R", *tsan_ctest]
    tsan_env = {**os.environ, "TSAN_OPTIONS": "halt_on_error=1:second_deadlock_stack=1"}
    subprocess.run(tsan_ctest, env=tsan_env, check=True)
    build = ROOT / "build/native-contracts"
    subprocess.run(["cmake", "-S", str(ROOT / "core/map-native/src/main/cpp"),
                    "-B", str(build), "-DLJMAP_TESTS=ON", "-DCMAKE_BUILD_TYPE=Debug",
                    "-DCMAKE_CXX_FLAGS=-fsanitize=address,undefined -fno-omit-frame-pointer",
                    "-DCMAKE_EXE_LINKER_FLAGS=-fsanitize=address,undefined",
                    "-DCMAKE_SHARED_LINKER_FLAGS=-fsanitize=address,undefined"], check=True)
    subprocess.run(["cmake", "--build", str(build), "--parallel", "2"], check=True)
    subprocess.run(["ctest", "--test-dir", str(build), "--output-on-failure"], check=True)

if __name__ == "__main__":
    main()
