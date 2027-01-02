# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""The F-Droid prebuild lines are frozen into every future build block: they must keep working with build.sh."""
import os
import re
import subprocess
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def frozen_prebuild_lines():
    return re.findall(r"^\s+prebuild: (.+)$", (HERE / "fdroid/recipe.yml").read_text(), re.M)


def run_line(line, home):
    env = dict(os.environ, LATENTJAM_DRY_RUN="1", HOME=str(home))
    return subprocess.run(["bash", "-e", "-c", line], cwd=ROOT / "androidApp", env=env, capture_output=True, text=True)


class FrozenPrebuildTest(unittest.TestCase):
    def test_four_lines_one_per_abi(self):
        lines = frozen_prebuild_lines()
        self.assertEqual([re.search(r"fdroid-prebuild (\S+)", l).group(1) for l in lines],
                         ["armeabi-v7a", "arm64-v8a", "x86", "x86_64"])

    def test_every_frozen_line_runs(self):
        for line in frozen_prebuild_lines():
            with self.subTest(line=line):
                result = run_line(line, "/home/vagrant")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("sdkmanager cmake;3.22.1", result.stderr)
                targets = {"armeabi-v7a": "armv7-linux-androideabi", "arm64-v8a": "aarch64-linux-android",
                           "x86": "i686-linux-android", "x86_64": "x86_64-linux-android"}
                abi = line.rsplit(" ", 1)[1]
                version = build_sh_constant("RUST_TOOLCHAIN")
                self.assertIn(f"rustup toolchain install {version} --profile minimal --target {targets[abi]}",
                              result.stderr)
                self.assertNotIn("git clone", result.stderr)

    def test_unknown_abi_and_wrong_arguments_fail(self):
        for line in ["bash ../tools/release/build.sh fdroid-prebuild mips",
                     "bash ../tools/release/build.sh fdroid-prebuild",
                     "bash ../tools/release/build.sh fdroid-prebuild x86 /extra"]:
            with self.subTest(line=line):
                self.assertNotEqual(run_line(line, "/tmp").returncode, 0)


def build_sh_constant(name):
    return re.search(rf"^{name}=(\S+)$", (HERE / "build.sh").read_text(), re.M).group(1)


def build_sh(*arguments):
    env = dict(os.environ, LATENTJAM_DRY_RUN="1", ANDROID_HOME=str(ROOT))
    return subprocess.run(["bash", str(HERE / "build.sh"), *arguments], cwd=ROOT, env=env, capture_output=True,
                          text=True)


class ToolchainTest(unittest.TestCase):
    def test_fdroid_uses_the_same_rust_toolchain_as_gradle(self):
        version = build_sh_constant("RUST_TOOLCHAIN")
        inference = (ROOT / "core/inference/src/main/cpp/CMakeLists.txt").read_text()
        analysis = (ROOT / "core/audio-dsp/src/main/cpp/desktop_codecs.cmake").read_text()
        self.assertIn(f"set(toolchain {version})", inference)
        self.assertIn(f"set(LJ_RUST_TOOLCHAIN {version})", analysis)
        for src in (inference, analysis):
            self.assertIn("--frozen", src)

    def test_local_release_uses_the_in_tree_engine(self):
        for verb, task in (("android", "assembleRelease"), ("bundle", "bundleRelease")):
            result = build_sh(verb)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f":androidApp:{task}", result.stderr)
            self.assertIn("-Platentjam.desktopCodecs=ON", result.stderr)
            self.assertIn("-Platentjam.unsigned=true", result.stderr)
            self.assertNotIn("git clone", result.stderr)


if __name__ == "__main__":
    unittest.main()
