#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Inspect the packaged native payload, DEX and page alignment in APKs or a Play bundle."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import zipfile

REQUIRED_LIBRARIES = {"liblj_infer.so", "libljmap.so", "liblj_equalizer.so"}
# ELF class and e_machine for the ABIs produced by the app.
ELF_ABI = {"armeabi-v7a": (1, 40), "arm64-v8a": (2, 183), "x86": (1, 3), "x86_64": (2, 62)}
JNI_METHODS = [b"Java_io_github_nikitasud_latentjam_smart_InferenceNative_" + name + b"\0"
               for name in (b"open", b"audio", b"text", b"semantic", b"close")]
FORBIDDEN = (b"libonnxruntime", b"libljq4.so", b"OrtGetApiBase", b"Lai/onnxruntime/", b"ai.onnxruntime.")


def check_elf(name, data, abi):
    if abi not in ELF_ABI:
        raise ValueError(f"{name}: unknown Android ABI")
    elf_class, machine = ELF_ABI[abi]
    if (len(data) < 52 or data[:6] != b"\x7fELF" + bytes([elf_class, 1])
            or struct.unpack_from("<H", data, 18)[0] != machine):
        raise ValueError(f"{name}: expected little-endian {abi} ELF")
    if elf_class != 2:
        return
    if len(data) < 64:
        raise ValueError(f"{name}: truncated ELF header")
    offset = struct.unpack_from("<Q", data, 32)[0]
    size, count = struct.unpack_from("<HH", data, 54)
    if size < 56 or offset + size * count > len(data):
        raise ValueError(f"{name}: invalid program headers")
    loads = 0
    for i in range(count):
        header = offset + i * size
        kind = struct.unpack_from("<I", data, header)[0]
        if kind == 1:
            loads += 1
            file_offset, address = struct.unpack_from("<QQ", data, header + 8)
            alignment = struct.unpack_from("<Q", data, header + 48)[0]
            if alignment < 16384 or file_offset % 16384 != address % 16384:
                raise ValueError(f"{name}: LOAD segment not 16 KiB aligned")
    if not loads:
        raise ValueError(f"{name}: no LOAD segments")


def inspect(path):
    bundle = path.suffix == ".aab"
    root = "base/lib/" if bundle else "lib/"
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    result = {"apk": path.name, "bytes": path.stat().st_size,
              "sha256": digest.hexdigest(), "native": []}
    with zipfile.ZipFile(path) as apk, path.open("rb") as raw:
        names = set(apk.namelist())
        if len(names) != len(apk.namelist()):
            raise ValueError(f"{path}: duplicate ZIP members")
        for name in sorted(names):
            if "onnxruntime" in name.lower() or name.endswith("/libljq4.so"):
                raise ValueError(f"{path}: legacy runtime packaged at {name}")
            if not name.endswith((".so", ".dex")):
                continue
            data = apk.read(name)
            if any(marker in data for marker in FORBIDDEN):
                raise ValueError(f"{path}: legacy runtime reference in {name}")
            if not name.endswith(".so"):
                continue
            # All native dependencies are required in the base module, also for bundles.
            if not name.startswith(root) or len(name[len(root):].split("/")) != 2:
                raise ValueError(f"{path}: unexpected native path {name}")
            abi, library = name[len(root):].split("/")
            check_elf(name, data, abi)
            if library == "liblj_infer.so" and not all(symbol in data for symbol in JNI_METHODS):
                raise ValueError(f"{name}: incomplete inference JNI interface")
            info = apk.getinfo(name)
            # Only APKs are mapped directly. Bundletool aligns the generated APKs when it splits the AAB.
            if not bundle and ELF_ABI[abi][0] == 2 and info.compress_type == zipfile.ZIP_STORED:
                raw.seek(info.header_offset + 26)
                name_len, extra_len = struct.unpack("<HH", raw.read(4))
                if (info.header_offset + 30 + name_len + extra_len) % 16384:
                    raise ValueError(f"{name}: APK data not 16 KiB aligned")
            result["native"].append({"path": name, "bytes": info.file_size,
                                    "sha256": hashlib.sha256(data).hexdigest()})
        abis = {lib["path"].split("/")[-2] for lib in result["native"]}
        for abi in abis:
            packaged = {item["path"].split("/")[-1] for item in result["native"]
                        if item["path"].startswith(f"{root}{abi}/")}
            missing = REQUIRED_LIBRARIES - packaged
            if missing:
                raise ValueError(f"{path}: {abi} lacks {', '.join(sorted(missing))}")
        result["abis"] = sorted(abis)
    if not result["native"]:
        raise ValueError(f"{path}: no native libraries")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="APK directory, single APK or Play bundle")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--abis", nargs="+", help="Required ABI set across all APKs or the bundle")
    args = parser.parse_args()
    apks = [args.source] if args.source.is_file() else sorted(args.source.glob("*.apk"))
    if not apks:
        raise SystemExit("No APKs found")
    report = [inspect(p) for p in apks]
    if args.abis and {abi for item in report for abi in item["abis"]} != set(args.abis):
        raise SystemExit("Packaged ABI set differs from --abis")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    for item in report:
        print(item["apk"], item["bytes"], item["sha256"])


if __name__ == "__main__":
    main()
