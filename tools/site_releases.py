#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Write website/releases.json: the versions, sizes and links that latentjam.com offers.

  site_releases.py           take the newest phone and desktop releases from GitHub
  site_releases.py --check   change nothing; exit 1 when the file is behind GitHub

The phone app is the newest full release tagged v*, the desktop app the newest release tagged
desktop-v*, pre-releases included. A release that lacks one of the expected files is an error.
"""
import argparse
import json
import os
import re
import sys
import urllib.request
from pathlib import Path

API = "https://api.github.com/repos/Nikita-sud/latentjam/releases?per_page=100"
TARGET = Path(__file__).resolve().parents[1] / "website" / "releases.json"
PHONE = {"android-arm64": "-arm64.apk", "android-armv7": "-armv7.apk", "iphone": "-unsigned.ipa"}
DESKTOP = {"windows-x64": "-windows-x64-setup.exe", "windows-arm64": "-windows-arm64-setup.exe",
           "macos-arm64": "-macos-arm64.dmg", "linux-x64": "-linux-x86_64.tar.gz"}


def fetch():
    request = urllib.request.Request(API, headers={"Accept": "application/vnd.github+json"})
    if os.environ.get("GITHUB_TOKEN"):
        request.add_header("Authorization", f"Bearer {os.environ['GITHUB_TOKEN']}")
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def newest(releases, pattern, prereleases):
    fitting = [r for r in releases if re.match(pattern, r["tag_name"]) and not r["draft"]
               and (prereleases or not r["prerelease"])]
    if not fitting:
        raise ValueError(f"No published release matches {pattern}")
    return max(fitting, key=lambda r: r["published_at"])


def files(release, wanted):
    found = {}
    for key, suffix in wanted.items():
        assets = [a for a in release["assets"] if a["name"].endswith(suffix)]
        if len(assets) != 1:
            raise ValueError(f"{release['tag_name']}: expected one file ending in {suffix}, found {len(assets)}")
        found[key] = {"url": assets[0]["browser_download_url"], "bytes": assets[0]["size"]}
    return found


def describe(releases):
    phone = newest(releases, r"v\d", prereleases=False)
    desktop = newest(releases, r"desktop-v\d", prereleases=True)

    def entry(release, prefix):
        return {"version": release["tag_name"].removeprefix(prefix), "page": release["html_url"],
                "date": release["published_at"][:10]}
    return {"phone": entry(phone, "v"), "desktop": entry(desktop, "desktop-v"),
            "files": {**files(phone, PHONE), **files(desktop, DESKTOP)}}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    current = json.loads(TARGET.read_text()) if TARGET.exists() else None
    latest = describe(fetch())
    if args.check:
        if current != latest:
            sys.exit("website/releases.json is behind GitHub. Run tools/site_releases.py, read website/README.md "
                     "(Releases) for what else to look at, commit, and publish again.")
        print("website/releases.json matches GitHub.")
        return
    TARGET.write_text(json.dumps(latest, indent=2) + "\n")
    print(f"Phone {latest['phone']['version']}, desktop {latest['desktop']['version']} -> {TARGET}")


if __name__ == "__main__":
    main()
