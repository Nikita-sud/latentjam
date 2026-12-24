#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The site is filled from releases.json, and releases.json from the right GitHub releases."""
import importlib.util
import json
from pathlib import Path
import re
import unittest

TOOLS = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, TOOLS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


build, releases = load("build_site"), load("site_releases")


def release(tag, date, names, **extra):
    return {"tag_name": tag, "published_at": date, "draft": False, "prerelease": False, "html_url": f"https://x/{tag}",
            "assets": [{"name": n, "size": 1, "browser_download_url": f"https://x/{tag}/{n}"} for n in names], **extra}


PHONE = ["a-arm64.apk", "a-armv7.apk", "a-unsigned.ipa", "SHA256SUMS"]
DESKTOP = ["a-windows-x64-setup.exe", "a-windows-arm64-setup.exe", "a-macos-arm64.dmg", "a-linux-x86_64.tar.gz"]


class ReleasesTest(unittest.TestCase):
    def test_takes_the_newest_of_each_line(self):
        found = releases.describe([
            release("desktop-v0.1.0-alpha.2", "2026-12-23", DESKTOP, prerelease=True),
            release("desktop-v0.1.0-alpha.1", "2026-12-20", DESKTOP, prerelease=True),
            release("desktop-v0.2.0", "2026-12-30", DESKTOP, draft=True),
            release("v1.0.0-rc1", "2026-12-24", PHONE, prerelease=True),
            release("v0.9.9", "2026-12-20", PHONE), release("v0.9.8", "2026-12-10", PHONE)])
        self.assertEqual(("0.9.9", "0.1.0-alpha.2"), (found["phone"]["version"], found["desktop"]["version"]))
        self.assertEqual("https://x/desktop-v0.1.0-alpha.2/a-windows-arm64-setup.exe", found["files"]["windows-arm64"]["url"])

    def test_refuses_a_release_without_a_file(self):
        with self.assertRaisesRegex(ValueError, "windows-arm64"):
            releases.describe([release("v1.0.0", "2026-12-20", PHONE),
                               release("desktop-v1.0.0", "2026-12-20", [n for n in DESKTOP if "windows-arm64" not in n])])


class PageTest(unittest.TestCase):
    def setUp(self):
        self.data = json.loads((build.SITE / "releases.json").read_text())
        self.page = build.render((build.SITE / "index.html").read_text(), self.data)

    def test_every_download_is_a_plain_link(self):
        for name, file in self.data["files"].items():
            self.assertRegex(self.page, rf'data-file="{name}"[^>]*>\s*<a class="file" href="{re.escape(file["url"])}"')

    def test_nothing_is_left_unfilled(self):
        self.assertNotIn("{{", self.page)

    def test_loads_nothing_from_other_sites(self):
        loads = re.findall(r'(?:src|srcset)="([^"]+)"', self.page)
        loads += re.findall(r'<link rel="(?:stylesheet|preload|icon)"[^>]*href="([^"]+)"', self.page)
        loads += re.findall(r'url\("?([^")]+)', (build.SITE / "styles.css").read_text())
        self.assertTrue(loads)
        self.assertEqual([], [url for url in loads if "//" in url])

    def test_links_inside_the_page_lead_somewhere(self):
        ids = set(re.findall(r'\bid="([^"]+)"', self.page))
        script = (build.SITE / "script.js").read_text()
        targets = re.findall(r'href="#([^"]+)"', self.page) + re.findall(r'"#([\w-]+)"', script)
        self.assertEqual([], [t for t in targets if t not in ids])

    def test_says_alpha_and_beta_only_while_true(self):
        self.assertIn("alpha", self.data["desktop"]["version"])
        self.assertTrue(self.data["phone"]["version"].startswith("0."), "The page still calls the phone app a beta")


if __name__ == "__main__":
    unittest.main()
