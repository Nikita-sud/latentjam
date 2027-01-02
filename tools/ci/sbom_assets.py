#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Augment CycloneDX with manually reviewed native trees and exact bundled asset hashes."""
import argparse
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    bom = json.loads(args.input.read_text())
    assert bom["bomFormat"] == "CycloneDX"
    manifest = json.loads((ROOT / "tools/ci/bundled-components.json").read_text())
    components = bom.setdefault("components", [])
    added = []
    def add(name, kind, sha, license, description, locations):
        ref = "latentjam-bundled:" + name
        components.append({"bom-ref": ref, "type": kind, "name": name, "version": sha[:16],
                           "hashes": [{"alg": "SHA-256", "content": sha}],
                           "licenses": [{"expression": license}], "description": description,
                           "properties": [{"name": "latentjam:source-path", "value": p} for p in locations]})
        added.append(ref)
    for entry in manifest["native"]:
        directory = ROOT / entry["path"]
        files = sorted(p for p in directory.rglob("*") if p.is_file())
        if not files:
            raise ValueError("Missing native source: " + entry["path"])
        sha = hashlib.sha256()
        for path in files:
            sha.update((str(path.relative_to(directory)) + "\0" + digest(path) + "\n").encode())
        add(entry["name"], "library", sha.hexdigest(), entry["license"],
            "Vendored source tree, not a separately resolved Gradle artifact. " + entry["url"], [entry["path"]])
    android = ROOT / "androidApp/src/main/assets/ml"
    ios = ROOT / "iosApp/iosApp/ml"
    expected = set(manifest["assets"])
    # Every model asset in the tree is reviewed, shipped or not: a new file must be added to the manifest.
    actual = {p.name for p in android.iterdir() if p.suffix in (".onnx", ".bin", ".json", ".f16", ".ljq")} | {"text_vocab.txt"}
    if actual != expected:
        raise ValueError("Review the asset inventory: " + str(actual ^ expected))
    # Only what the APK packages belongs to the application's SBOM: androidResources.ignoreAssetsPattern leaves the
    # learned ranker's files in the tree (its host tests) and out of the APK, and the iOS target excludes the same files.
    gradle = (ROOT / "androidApp/build.gradle.kts").read_text()
    block = re.search(r"ignoreAssetsPattern\s*=.*?listOf\((.*?)\)\.joinToString", gradle, re.S)
    unshipped = set(re.findall(r'"([^"]+)"', block.group(1))) if block else set()
    if not unshipped <= expected:
        raise ValueError("ignoreAssetsPattern names files the inventory does not list: " + str(unshipped - expected))
    for name, entry in manifest["assets"].items():
        if name in unshipped:
            continue
        sha = digest(android / name)
        if digest(ios / name) != sha:
            raise ValueError("Android/iOS asset mismatch: " + name)
        add(name, "file", sha, entry["license"], entry["provenance"],
            [str((android / name).relative_to(ROOT)), str((ios / name).relative_to(ROOT))])
    for path, entry in manifest["shared"].items():
        add(Path(path).name, "file", digest(ROOT / path), entry["license"], entry["provenance"], [path])
    # Linked into the native libraries of both apps; the toolchain version is pinned in one place per platform.
    rust = {re.search(pattern, (ROOT / path).read_text(), re.M).group(1) for path, pattern in (
        ("core/inference/ios/build-rust.sh", r"^toolchain=(\S+)$"),
        ("core/audio-dsp/src/main/cpp/desktop_codecs.cmake", r"LJ_RUST_TOOLCHAIN (\S+)\)"))}
    if len(rust) != 1:
        raise ValueError("The two platforms name different Rust toolchains: " + str(rust))
    version = rust.pop()
    components.append({"bom-ref": "latentjam-bundled:rust-std", "type": "library", "name": "Rust standard library",
                       "version": version, "licenses": [{"expression": "MIT OR Apache-2.0"}],
                       "description": "Statically linked into the native libraries. https://github.com/rust-lang/rust/tree/" + version})
    added.append("latentjam-bundled:rust-std")
    # Connect additions to the application root instead of listing disconnected components.
    application = bom["metadata"]["component"]
    application["type"] = "application"
    application["name"] = "LatentJam"
    application["version"] = re.search(r'versionName = "([^"]+)"',
        (ROOT / "androidApp/build.gradle.kts").read_text()).group(1)
    application.pop("purl", None) # The aggregation project's placeholder coordinates are not an artifact.
    lock = (ROOT / "iosApp/Podfile.lock").read_text()
    if "onnxruntime" in lock.lower() or "onnxruntime" in json.dumps(bom).lower():
        raise ValueError("Unexpected legacy inference dependency in Podfile.lock or CycloneDX")
    local = re.search(r"^  - LatentJamInference \(([^)]+)\)$", lock, re.M)
    if not local or '    :path: "../core/inference"' not in lock:
        raise ValueError("Expected the local LatentJamInference CocoaPod")
    version = local.group(1)
    ref = "pkg:cocoapods/LatentJamInference@" + version
    components.append({"bom-ref": ref, "type": "library", "name": "LatentJamInference",
        "version": version, "purl": ref, "licenses": [{"expression": "Apache-2.0 AND MIT AND Zlib"}],
        "properties": [{"name": "latentjam:lockfile-sha256", "value": digest(ROOT / "iosApp/Podfile.lock")}],
        "description": "Local iOS static framework built from core/inference."})
    added.append(ref)
    root = application.get("bom-ref")
    if not root:
        raise ValueError("SBOM has no application component reference")
    dependencies = bom.setdefault("dependencies", [])
    edge = next((d for d in dependencies if d["ref"] == root), None)
    if edge is None:
        edge = {"ref": root, "dependsOn": []}
        dependencies.append(edge)
    edge.setdefault("dependsOn", []).extend(added)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(bom, indent=2) + "\n")

if __name__ == "__main__":
    main()

