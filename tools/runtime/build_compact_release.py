#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Build the split release and verify the exact local inference library and models in each APK."""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile

sys.dont_write_bytecode = True

ABIS = ("arm64-v8a", "armeabi-v7a", "x86_64")


def sha(path):
    with path.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
        return digest.hexdigest()


def validate_candidate(root):
    """Models are versioned independently from the graph interpreter."""
    expected = json.loads((root / "tools/runtime/models.json").read_text())
    actual = {x.name: sha(x) for x in (root / "androidApp/src/main/assets/ml").glob("*.onnx")}
    required = {"mnv4_audio.onnx", "text_encoder.onnx", "universal_semantic_head.onnx"}
    if set(expected) != required or actual != expected:
        raise ValueError("Expected the exact shipped model set and hashes")
    rust = root / "core/inference/rust"
    lock = rust / "Cargo.lock"
    if re.search(r"^source\s*=", lock.read_text(), re.MULTILINE):
        raise ValueError("Inference must build from in-tree Cargo sources")
    return {"models": actual, "cargo_lock_sha256": sha(lock), "engine": "lj-infer"}


def packaged_native(root, strip_tool):
    """Reproduce AGP stripping on copies of this module's compiled release outputs."""
    source = root / "core/inference/build/intermediates/merged_native_libs/release/mergeReleaseNativeLibs/out/lib"
    result = {"tool": str(strip_tool), "tool_sha256": sha(strip_tool),
              "tool_version": subprocess.check_output([str(strip_tool), "--version"], text=True).strip(),
              "commands": [], "native": {}}
    with tempfile.TemporaryDirectory(prefix="latentjam-infer-strip-") as temporary:
        for abi in ABIS:
            binary = source / abi / "liblj_infer.so"
            copy = Path(temporary) / f"{abi}.so"
            command = [str(strip_tool), "--strip-unneeded", "-o", str(copy), str(binary)]
            subprocess.run(command, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            result["commands"].append({"abi": abi, "source_sha256": sha(binary), "argv": command})
            result["native"][abi] = {"bytes": copy.stat().st_size, "sha256": sha(copy)}
    # Compactness guard against replacing lj-infer with a full interpreter. The outgoing
    # reduced ARM64 runtime alone was 11,278,568 bytes, before its JNI and operator libraries.
    if result["native"]["arm64-v8a"]["bytes"] >= 11278568:
        raise ValueError("ARM64 inference no longer smaller than the prior release runtime")
    return result


def verify_runtime(apk, abi, expected, models):
    """Check the packaged bytes, even if Gradle packaged a stale or different dependency."""
    with zipfile.ZipFile(apk) as archive:
        names = archive.namelist()
        if len(names) != len(set(names)):
            raise ValueError(f"Duplicate APK members: {apk}")
        packaged_abis = {name.split('/')[1] for name in names if name.startswith('lib/') and name.endswith('.so')}
        if packaged_abis != {abi}:
            raise ValueError(f"Expected one {abi} split, got {packaged_abis}: {apk}")
        target = f"lib/{abi}/liblj_infer.so"
        if target not in names or hashlib.sha256(archive.read(target)).hexdigest() != expected[abi]["sha256"]:
            raise ValueError(f"Packaged engine differs from the local build: {apk.name}: {target}")
        packaged = {name[len("assets/ml/"):]: hashlib.sha256(archive.read(name)).hexdigest()
                    for name in names if name.startswith("assets/ml/") and name.endswith(".onnx")}
        if packaged != models:
            raise ValueError(f"Packaged model set or bytes changed: {apk}")


def module(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def source_identity(root):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root)
    return {"commit": git("rev-parse", "HEAD").decode().strip(),
            "status": git("status", "--porcelain=v1", "--untracked-files=all").decode(),
            "tracked_diff_sha256": hashlib.sha256(git("diff", "--binary", "HEAD")).hexdigest(),
            "untracked_sha256": {name: sha(root / name) for name in
                                  git("ls-files", "--others", "--exclude-standard", "-z").decode().split("\0") if name}}


def validate_source(identity, allow_dirty=False):
    if identity["status"] and not allow_dirty:
        raise ValueError("Source tree has local changes; commit the candidate first, or use --allow-dirty for a development build")


def validate_strip_tool(root, tool):
    # llvm-strip can be a symlink to llvm-objcopy; validate its owning NDK,
    # rather than rejecting a legitimate resolved executable name.
    versions = set()
    for module in ("audio-dsp", "map-native", "inference"):
        text = (root / f"core/{module}/build.gradle.kts").read_text()
        match = re.search(r'ndkVersion\s*=\s*"([^"]+)"', text)
        if not match:
            raise ValueError(f"Cannot determine NDK version for {module}")
        versions.add(match.group(1))
    if len(versions) != 1:
        raise ValueError("Native modules use different NDK versions")
    properties = next((p / "source.properties" for p in tool.resolve().parents
                       if (p / "source.properties").is_file()), None)
    match = re.search(r'^Pkg.Revision\s*=\s*(\S+)\s*$', properties.read_text(), re.MULTILINE) if properties else None
    if not match or match.group(1) not in versions:
        raise ValueError(f"Strip tool must belong to the app's NDK {next(iter(versions))}")
    return match.group(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strip-tool", required=True, type=Path, help="llvm-strip from the same NDK used by AGP (currently 28.2.13676358)")
    parser.add_argument("--output", type=Path, default=Path("build/reports/compact-release"))
    parser.add_argument("--max-workers", type=int, default=2)
    parser.add_argument("--offline", action="store_true", help="Pass --offline to Gradle; wrapper never downloads a runtime")
    parser.add_argument("--check-only", action="store_true", help="Validate inputs and record the command, without building APKs")
    parser.add_argument("--allow-dirty", action="store_true", help="Explicit development build; result cannot receive release status 'verified'")
    args = parser.parse_args()
    if args.max_workers < 1:
        parser.error("--max-workers must be positive")
    root = Path(__file__).resolve().parents[2]
    strip_tool = args.strip_tool.absolute()  # Keep argv[0] as llvm-strip, even when symlinked to llvm-objcopy.
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    report_path = output / "provenance.json"
    report = {"status": "failed", "started_utc": datetime.now(timezone.utc).isoformat(),
              "wrapper_argv": [sys.executable, *sys.argv], "project": str(root), "apks": []}
    try:
        report["source"] = source_identity(root)
        validate_source(report["source"], args.allow_dirty)
        report["ndk_version"] = validate_strip_tool(root, strip_tool)
        report["runtime"] = validate_candidate(root)
        report["strip_sha256"] = sha(strip_tool)
        command = [str(root / "gradlew"), ":core:inference:clean", ":androidApp:clean",
                   ":androidApp:assembleRelease", ":androidApp:checkReleaseDexRegisters",
                   ":androidApp:checkReleaseNativeLibraries", "--no-configuration-cache", "--no-build-cache",
                   f"--max-workers={args.max_workers}", "-Platentjam.desktopCodecs=ON"]
        if args.offline:
            command.append("--offline")
        report["gradle_argv"] = command
        print(json.dumps({"gradle_argv": command, "output": str(output)}, indent=2), flush=True)
        if args.check_only:
            report["status"] = "preflight_passed_no_build"
            return 0
        with (output / "gradle.log").open("w") as log:
            result = subprocess.run(command, cwd=root, stdout=log, stderr=subprocess.STDOUT)
        report["gradle_exit_code"] = result.returncode
        if result.returncode:
            raise ValueError(f"Gradle failed with {result.returncode}; see {output / 'gradle.log'}")
        if validate_candidate(root) != report["runtime"] or sha(strip_tool) != report["strip_sha256"]:
            raise ValueError("Runtime inputs or strip tool changed during the build")
        report["native_packaging"] = packaged_native(root, strip_tool)
        resolver = module(root / "tools/release/resolve-apk.py", "compact_resolver")
        inventory = module(root / "tools/ci/apk_inventory.py", "compact_inventory")
        for abi in ABIS:
            apk = resolver.resolve(root, "release", abi)
            verify_runtime(apk, abi, report["native_packaging"]["native"], report["runtime"]["models"])
            item = inventory.inspect(apk)  # Required custom libraries plus ELF/ZIP 16 KiB gates.
            item.update({"path": str(apk), "abi": abi, "mib": item["bytes"] / 1048576,
                         "runtime": "lj-infer"})
            report["apks"].append(item)
            print(f'{abi}: {item["bytes"]} bytes ({item["mib"]:.2f} MiB), SHA256 {item["sha256"]}', flush=True)
        report["source_after"] = source_identity(root)
        if report["source_after"] != report["source"]:
            raise ValueError("Source files changed during the build; repeat for attributable APKs")
        report["status"] = "verified_with_local_changes" if report["source"]["status"] else "verified"
        report["gates"] = ["Gradle release/DEX/native", "packaged lj-infer SHA256 after NDK stripping", "exact model hashes", "no legacy runtime", "ELF/ZIP 16 KiB"]
        return 0
    except (OSError, ValueError, KeyError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        report["error"] = str(error)
        print(f"Compact release failed: {error}", file=sys.stderr)
        return 1
    finally:
        report["finished_utc"] = datetime.now(timezone.utc).isoformat()
        temporary = report_path.with_suffix(".json.tmp")
        temporary.write_text(json.dumps(report, indent=2) + "\n")
        temporary.replace(report_path)
        print(f"Provenance: {report_path}", flush=True)


if __name__ == "__main__":
    raise SystemExit(main())
