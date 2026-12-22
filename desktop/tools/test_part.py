# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""One part of the workspace's tests, with the memory and the disk they left free.

    python tools/test_part.py PART [cargo test's options]        (in desktop/)

PART is `system` (the packages whose tests use the system itself: windows, the Recycle Bin, the
registry, the sound devices), `files` (those that write and read many files) or `rest` (every other
package and the documentation tests). The three together are `cargo test --workspace`, each test
once: a package named in no part is in `rest`.

GitHub lost three Windows machines in the middle of the tests in runs 50961783680, 51007613551 and
51039214598, and a lost machine keeps no log, only the times of its steps. The parts are steps of
their own to tell where it was, and what the green runs print tells how near they come to the
machine's limits.

Choosing packages with cargo's `-p` would build them again with other features. So cargo is asked
for all of them each time and starts every test program through this script (its `runner`), which
does not start those of the other parts: cargo's "Running" line with nothing after it is one of
these.
"""

import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

PARTS = {
    "system": {"latentjam", "lj-platform", "lj-audio"},
    "files": {"lj-tags", "lj-history", "lj-backup", "lj-library", "lj-listens"},
}
MIB = 1 << 20


def part_of(package):
    return next((part for part, packages in PARTS.items() if package in packages), "rest")


def free_memory():
    """Bytes of memory free, and bytes more that the system would promise; None: not known here."""
    if sys.platform == "win32":

        class Status(ctypes.Structure):
            _fields_ = [("length", ctypes.c_uint32), ("load", ctypes.c_uint32)] + [
                (name, ctypes.c_uint64)
                for name in ("total", "free", "total_page", "free_page", "a", "b", "c")
            ]

        status = Status(length=ctypes.sizeof(Status))
        if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
            return status.free, status.free_page
    elif sys.platform == "linux":
        with open("/proc/meminfo") as f:
            sizes = dict(line.split(":") for line in f)
        size = lambda name: int(sizes[name].split()[0]) * 1024
        return size("MemAvailable"), size("MemAvailable") + size("SwapFree")
    return None


def told(memory):
    if memory is None:
        return "free memory not known on this system"
    return f"{memory[0] // MIB} MiB of memory free, {memory[1] // MIB} with the page file"


def disk():
    return f"{shutil.disk_usage('.').free // (1 << 30)} GiB of disk free"


def peak_memory(process):
    """The most memory the ended `process` itself held at once, in bytes, or None."""
    if sys.platform == "win32":

        class Counters(ctypes.Structure):
            _fields_ = [("size", ctypes.c_uint32), ("faults", ctypes.c_uint32)] + [
                (name, ctypes.c_size_t) for name in ("peak", "now", "a", "b", "c", "d", "e", "f")
            ]

        counters = Counters(size=ctypes.sizeof(Counters))
        ask = ctypes.windll.kernel32.K32GetProcessMemoryInfo
        ask.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32]
        if ask(int(process._handle), ctypes.byref(counters), counters.size):
            return counters.peak
        return None
    import resource

    peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    return peak if sys.platform == "darwin" else peak * 1024


def run(program):
    """cargo's runner: starts the test program `program` if its package is in this part."""
    package = os.environ.get("CARGO_PKG_NAME", "")
    if part_of(package) != os.environ["LJ_TEST_PART"]:
        return 0
    least = [free_memory()]
    ended = threading.Event()

    def watch():
        while not ended.wait(0.5):
            now = free_memory()
            if now is not None:
                least[0] = tuple(map(min, least[0], now))

    if least[0] is not None:
        threading.Thread(target=watch, daemon=True).start()
    began = time.monotonic()
    # Named, so that Windows hands exactly these on.
    process = subprocess.Popen(program, stdout=sys.stdout, stderr=sys.stderr)
    code = process.wait()
    ended.set()
    line = {
        "name": f"{package} {os.path.basename(program[0]).rsplit('-', 1)[0]}",
        "seconds": time.monotonic() - began,
        "peak": peak_memory(process),
        "least": least[0],
    }
    with open(os.environ["LJ_TEST_REPORT"], "a", encoding="utf-8") as f:
        f.write(json.dumps(line) + "\n")
    # A signal's number is negative here; cargo is to see a failure all the same.
    return code if code >= 0 else 128 - code


def report(path):
    with open(path, encoding="utf-8") as f:
        lines = [json.loads(line) for line in f]
    print(f"{len(lines)} test programs were started")
    watched = [line for line in lines if line["least"]]
    if watched:
        for i, what in enumerate(["memory", "memory with the page file"]):
            low = min(watched, key=lambda line: line["least"][i])
            print(f"least {what} free: {low['least'][i] // MIB} MiB, during {low['name']}")
    print("the most memory in one program (what it starts is not in it), and its time:")
    for line in sorted(lines, key=lambda line: -(line["peak"] or 0))[:8]:
        print(f"  {(line['peak'] or 0) // MIB:6} MiB {line['seconds']:6.1f} s  {line['name']}")


def main(part, options):
    if part != "rest" and part not in PARTS:
        sys.exit(f"no part {part}: system, files or rest")
    print(f"before: {told(free_memory())}, {disk()}", flush=True)
    version = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
    runner = json.dumps([sys.executable, "-I", "-S", os.path.abspath(__file__), "--run"])
    handle, path = tempfile.mkstemp(suffix=".jsonl")
    os.close(handle)
    env = dict(os.environ, LJ_TEST_PART=part, LJ_TEST_REPORT=path)
    cargo = ["cargo", "test", "--workspace"]
    tests = [*cargo, "--tests", "--config", f"target.{host}.runner={runner}", *options]
    code = subprocess.run(tests, env=env).returncode
    if part == "rest":
        code = subprocess.run([*cargo, "--doc", *options]).returncode or code
    sys.stderr.flush()
    report(path)
    os.remove(path)
    print(f"after: {told(free_memory())}, {disk()}", flush=True)
    return code


if __name__ == "__main__":
    if sys.argv[1:2] == ["--run"]:
        sys.exit(run(sys.argv[2:]))
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1], sys.argv[2:]))
