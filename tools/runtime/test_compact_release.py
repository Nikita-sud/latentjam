#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Reject modified compact runtime inputs or artifacts before publication."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import warnings
import zipfile

spec = importlib.util.spec_from_file_location("compact_release", Path(__file__).with_name("build_compact_release.py"))
compact = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compact)


class CompactReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.assets = self.root / "androidApp/src/main/assets/ml"
        self.assets.mkdir(parents=True)
        self.models = {}
        for name in ("mnv4_audio.onnx", "text_encoder.onnx", "universal_semantic_head.onnx"):
            (self.assets / name).write_text(name)
            self.models[name] = compact.sha(self.assets / name)
        self.pins = self.root / "tools/runtime/models.json"
        self.pins.parent.mkdir(parents=True)
        self.pins.write_text(json.dumps(self.models))
        self.lock = self.root / "core/inference/rust/Cargo.lock"
        self.lock.parent.mkdir(parents=True)
        self.lock.write_text('version = 4\n[[package]]\nname = "lj-infer"\nversion = "1.0.0"\n')
        self.native = {abi: {"sha256": hashlib.sha256(abi.encode()).hexdigest()} for abi in compact.ABIS}
        self.apk = self.root / "app.apk"

    def package(self, abi, *, binary=True, payload=None, extra=None):
        with zipfile.ZipFile(self.apk, "w") as z:
            for f in self.assets.glob("*.onnx"):
                z.write(f, "assets/ml/" + f.name)
            if binary:
                z.writestr(f"lib/{abi}/liblj_infer.so", payload if payload is not None else abi)
            if extra:
                z.writestr(extra, "untrusted")

    def verify(self, abi="arm64-v8a"):
        compact.verify_runtime(self.apk, abi, self.native, self.models)

    def test_split_abis_and_all_model_hashes(self):
        self.assertEqual(self.models, compact.validate_candidate(self.root)["models"])
        for abi in compact.ABIS:
            self.package(abi)
            self.verify(abi)

    def test_added_or_removed_model_fails_even_if_pin_list_was_edited(self):
        for name in ("extra.onnx", "text_encoder.onnx"):
            if name in self.models:
                del self.models[name]
                (self.assets / name).unlink()
            else:
                (self.assets / name).write_text("extra")
                self.models[name] = compact.sha(self.assets / name)
            self.pins.write_text(json.dumps(self.models))
            with self.assertRaisesRegex(ValueError, "model set"):
                compact.validate_candidate(self.root)
            self.models.pop("extra.onnx", None)
            (self.assets / "extra.onnx").unlink(missing_ok=True)

    def test_modified_model_fails_before_build(self):
        (self.assets / "text_encoder.onnx").write_text("other")
        with self.assertRaisesRegex(ValueError, "hashes"):
            compact.validate_candidate(self.root)

    def test_external_crate_is_rejected(self):
        with self.lock.open("a") as stream:
            stream.write('source = "registry+https://example.invalid/index"\n')
        with self.assertRaisesRegex(ValueError, "in-tree Cargo"):
            compact.validate_candidate(self.root)

    def test_modified_packaged_engine_fails(self):
        for abi in compact.ABIS:
            self.package(abi, payload="other")
            with self.assertRaisesRegex(ValueError, "differs from the local build"):
                self.verify(abi)

    def test_modified_or_missing_packaged_model_fails(self):
        text = self.assets / "text_encoder.onnx"
        text.write_text("stale")
        for _ in range(2):
            self.package("arm64-v8a")
            with self.assertRaisesRegex(ValueError, "Packaged model"):
                self.verify()
            text.unlink(missing_ok=True)

    def test_missing_packaged_engine_fails(self):
        self.package("arm64-v8a", binary=False, extra="lib/arm64-v8a/libljmap.so")
        with self.assertRaisesRegex(ValueError, "Packaged engine"):
            self.verify()

    def test_duplicate_entries_fail(self):
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", UserWarning)
            self.package("arm64-v8a", extra="lib/arm64-v8a/liblj_infer.so")
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            self.verify()

    def test_wrong_packaged_abi_fails(self):
        self.package("x86_64")
        with self.assertRaisesRegex(ValueError, "Expected one"):
            self.verify()

    def test_multiple_packaged_abis_fail(self):
        self.package("arm64-v8a", extra="lib/x86_64/libljmap.so")
        with self.assertRaisesRegex(ValueError, "Expected one"):
            self.verify()

    def test_dirty_source_must_be_explicit(self):
        with self.assertRaisesRegex(ValueError, "local changes"):
            compact.validate_source({"status": "M sample"})
        compact.validate_source({"status": "M sample"}, allow_dirty=True)
        compact.validate_source({"status": ""})

    def test_strip_tool_must_come_from_matching_ndk(self):
        for module in ("audio-dsp", "map-native", "inference"):
            gradle = self.root / "core" / module / "build.gradle.kts"
            gradle.parent.mkdir(exist_ok=True)
            gradle.write_text('ndkVersion = "28.2"')
        tool = self.root / "ndk/bin/llvm-strip"
        tool.parent.mkdir(parents=True)
        tool.touch()
        properties = self.root / "ndk/source.properties"
        properties.write_text("Pkg.Revision = 27.1\n")
        with self.assertRaisesRegex(ValueError, "app's NDK"):
            compact.validate_strip_tool(self.root, tool)
        properties.write_text("Pkg.Revision = 28.2\n")
        self.assertEqual("28.2", compact.validate_strip_tool(self.root, tool))
        gradle.write_text('ndkVersion = "27.1"')
        with self.assertRaisesRegex(ValueError, "different NDK"):
            compact.validate_strip_tool(self.root, tool)

    def stripped(self, script):
        tool = self.root / "llvm-strip"
        tool.write_text('#!/bin/sh\nif [ "$1" = --version ]; then echo pinned; exit 0; fi\n' + script + '\n')
        tool.chmod(0o755)
        source = self.root / "core/inference/build/intermediates/merged_native_libs/release/mergeReleaseNativeLibs/out/lib"
        for abi in compact.ABIS:
            binary = source / abi / "liblj_infer.so"
            binary.parent.mkdir(parents=True)
            binary.write_text(abi + "-debug")
        result = compact.packaged_native(self.root, tool)["native"]
        for abi in compact.ABIS:
            self.assertEqual(abi + "-debug", (source / abi / "liblj_infer.so").read_text())
        return result

    def test_stripped_bytes_for_all_abis_and_originals_intact(self):
        result = self.stripped('sed "s/-debug//" "$4" >"$3"')
        for abi, info in result.items():
            self.assertEqual(self.native[abi]["sha256"], info["sha256"])

    def test_oversized_runtime_fails(self):
        with self.assertRaisesRegex(ValueError, "no longer smaller"):
            self.stripped('dd if=/dev/zero of="$3" bs=1 count=1 seek=11278567 2>/dev/null')


if __name__ == "__main__":
    unittest.main()
