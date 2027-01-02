#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run iOS tests, inspect a linked app, or smoke-test its three local models."""
import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import tempfile
import time

def run(*args):
    return subprocess.check_output(args, text=True)

def fetch_gradle(attempts=3):
    """The wrapper's one-shot download from services.gradle.org breaks on macOS runners now and then
    (TLS "Broken pipe" before any build step); retry it alone instead of failing the whole job."""
    for attempt in range(1, attempts + 1):
        if subprocess.run(["./gradlew", "--version"]).returncode == 0:
            return
        if attempt < attempts:
            time.sleep(20 * attempt)
    raise SystemExit("Could not download the Gradle distribution.")

def verify_binary(app):
    """Inspect the linked code, including the executable's debug dylib when Xcode splits it."""
    info = plistlib.loads((app / "Info.plist").read_bytes())
    binary = app / info["CFBundleExecutable"]
    source = Path(__file__).resolve().parents[2] / "iosApp/iosApp/ml"
    assets = {p.name: p for p in app.rglob("*.onnx")}
    required = {"mnv4_audio.onnx", "text_encoder.onnx", "universal_semantic_head.onnx"}
    if set(assets) != required or any(assets[n].read_bytes() != (source / n).read_bytes() for n in required):
        raise RuntimeError("The linked app must contain the three bundled inference graphs.")
    images = [binary, *app.rglob("*.dylib")]
    for framework in app.rglob("*.framework"):
        image = framework / framework.stem
        if image.is_file():
            images.append(image)
    forbidden = ("onnxruntime", "ortgetapibase", "ljregisterortops", "latentjamortops")
    if any(name in f.name.lower() for f in app.rglob("*") for name in forbidden):
        raise RuntimeError("Unexpected external inference runtime in app resources")
    symbols = set()
    for image in images:
        links = run("xcrun", "otool", "-L", str(image))
        names = run("xcrun", "nm", str(image))
        # Stripped distribution archives hold local symbols only in the matching dSYM.
        debug = app.parent / (app.name + ".dSYM") / "Contents/Resources/DWARF" / image.name
        if image == binary and debug.exists() and "_lj_infer_" not in names:
            def uuids(file):
                return set(re.findall(r"UUID: ([0-9A-Fa-f-]+)", run("xcrun", "dwarfdump", "--uuid", str(file))))
            ids = uuids(image)
            if not ids or ids != uuids(debug):
                raise RuntimeError(f"Mismatched debug symbols for {image.name}")
            names += run("xcrun", "nm", str(debug))
        if any(x in (links + names).lower() for x in forbidden):
            raise RuntimeError(f"Unexpected external inference runtime in {image.name}")
        symbols.update(re.findall(r" [tT] _lj_infer_([a-z_]+)$", names, re.MULTILINE))
    missing = {"open", "audio", "text", "semantic", "close"} - symbols
    if missing:
        raise RuntimeError(f"Missing linked inference symbols {sorted(missing)}")
    print("Verified linked inference symbols in " + ", ".join(p.name for p in images), flush=True)
    return info["CFBundleIdentifier"]


def smoke(app, devices):
    """Use a disposable simulator. Never overwrite another build or read a user's music library."""
    bundle = verify_binary(app)
    available = [(runtime, d["deviceTypeIdentifier"]) for runtime, group in devices.items()
                 if ".iOS-" in runtime for d in group
                 if ".iPhone-" in d.get("deviceTypeIdentifier", "")]
    if not available:
        raise SystemExit("An iPhone simulator runtime is required.")
    runtime, kind = max(available, key=lambda r: tuple(map(int, r[0].split("-")[1:])))
    sim = ["xcrun", "simctl"]
    device = run(*sim, "create", "LatentJam-inference-smoke", kind, runtime).strip()
    try:
        subprocess.run([*sim, "bootstatus", device, "-b"], check=True, timeout=240)
        subprocess.run([*sim, "install", device, str(app)], check=True, timeout=120)
        groups = json.loads(run(*sim, "list", "devices", "-j"))["devices"]
        data = next(Path(d["dataPath"]) for rows in groups.values() for d in rows if d["udid"] == device)
        # simctl may interpret absolute redirection paths relative to the simulated root.
        def read_log(path):
            for candidate in (data / path.relative_to("/"), path):
                if candidate.is_file():
                    return candidate.read_text(errors="replace")
            return ""

        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder).absolute() / "stdout.txt"
            err = log.with_name("stderr.txt")
            subprocess.run([*sim, "launch", f"--stdout={log}", f"--stderr={err}", device, bundle],
                           check=True, timeout=90, env={**os.environ, "SIMCTL_CHILD_LATENTJAM_SMART_SMOKE": "1"})
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                output = read_log(log)
                if "[SMART_SMOKE] ok audio=384 text=384 semantics=27" in output:
                    print("\n".join(line for line in output.splitlines() if "[SMART_SMOKE]" in line))
                    return
                if "[SMART_SMOKE] failed" in output:
                    break
                time.sleep(1)
            print(output[-2000:])
            print(read_log(err)[-2000:])
            raise RuntimeError("iOS SMART smoke did not finish successfully.")
    finally:
        subprocess.run([*sim, "shutdown", device], check=False, timeout=90)
        subprocess.run([*sim, "delete", device], check=True, timeout=90)


def main():
    if platform.machine() != "arm64":
        raise SystemExit("Use an arm64 macOS runner; the project does not target Intel simulators.")
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--binary", type=Path, help="Inspect a linked .app and its bundled graphs without launching it")
    mode.add_argument("--smoke", type=Path, help="Launch a linked arm64 simulator .app and test the three graphs")
    args = parser.parse_args()
    if args.binary:
        return verify_binary(args.binary.resolve())
    devices = json.loads(run("xcrun", "simctl", "list", "devices", "available", "-j"))
    if args.smoke:
        return smoke(args.smoke.resolve(), devices["devices"])
    candidates = [d for runtime, items in devices["devices"].items() if "iOS" in runtime
                  for d in items if d["state"] == "Booted" or d["name"].startswith("iPhone")]
    if not candidates:
        raise SystemExit("An installed iOS simulator runtime is required.")
    device = next((d for d in candidates if d["state"] == "Booted"), candidates[0])
    if device["state"] != "Booted":
        subprocess.run(["xcrun", "simctl", "boot", device["udid"]], check=True)
    subprocess.run(["xcrun", "simctl", "bootstatus", device["udid"], "-b"], check=True)
    fetch_gradle()
    modules = ["core:smart", "core:library", "core:playback", "core:history", "composeApp"]
    subprocess.run(["./gradlew", "--max-workers=1",
                    "-Pkotlin.native.jvmArgs=-Xmx4g",
                    "-I", "tools/ci/ios-tests.init.gradle",
                    "-Platentjam.simulatorId=" + device["udid"],
                    *[":" + m + ":iosSimulatorArm64Test" for m in modules]], check=True)

if __name__ == "__main__":
    main()

