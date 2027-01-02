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
        source = (build.SITE / "index.html").read_text()
        self.pages = {code: build.render(source, self.data, code) for code, *_ in build.LANGUAGES}

    def each(self):
        for code, page in self.pages.items():
            with self.subTest(language=code):
                yield code, page

    def test_every_download_is_a_plain_link(self):
        for _, page in self.each():
            for name, file in self.data["files"].items():
                self.assertRegex(page, rf'data-file="{name}"[^>]*>\s*<a class="file" href="{re.escape(file["url"])}"')

    def test_nothing_is_left_unfilled(self):
        for _, page in self.each():
            self.assertNotRegex(re.sub(r"<script.*?</script>", "", page, flags=re.S), r"[{}]|<a>")

    def test_translations_keep_links_numbers_and_code(self):
        for code, _ in self.each():
            self.assertEqual([], build.text_problems(code))

    def test_every_text_is_used(self):
        page = (build.SITE / "index.html").read_text()
        code = page + (build.SITE / "script.js").read_text() + (build.TOOL.read_text())
        unused = [key for key in build.read_text("en") if key not in code and not key.startswith(("no-", "shot-"))]
        self.assertEqual([], unused)

    def test_script_finds_its_texts(self):
        script, picker = ((build.SITE / name).read_text() for name in ("script.js", "pick-download.js"))
        text = build.read_text("en")
        self.assertEqual([], [key for key in re.findall(r'"(js-[\w-]+)"', script) if key not in text])
        reasons = set(re.findall(r'reason: "([\w-]+)"', picker)) - {"unknown"}
        self.assertEqual(reasons, {key[3:] for key in text if key.startswith("no-")})

    def test_loads_nothing_from_other_sites(self):
        for _, page in self.each():
            loads = re.findall(r'(?:src|srcset)="([^"]+)"', page)
            loads += re.findall(r'<link rel="(?:stylesheet|preload|icon)"[^>]*href="([^"]+)"', page)
            self.assertTrue(loads)
            self.assertEqual([], [url for url in loads if "//" in url or not url.startswith("/")])
        styles = re.findall(r'url\("?([^")]+)', (build.SITE / "styles.css").read_text())
        self.assertEqual([], [url for url in styles if "//" in url])

    def test_links_inside_the_page_lead_somewhere(self):
        script = (build.SITE / "script.js").read_text()
        for _, page in self.each():
            ids = set(re.findall(r'\bid="([^"]+)"', page))
            targets = re.findall(r'href="#([^"]+)"', page) + re.findall(r'"#([\w-]+)"', script)
            self.assertEqual([], [t for t in targets if t not in ids])

    def test_languages_point_at_each_other(self):
        for code, page in self.each():
            for other, tag, _ in build.LANGUAGES:
                self.assertIn(f'hreflang="{tag}" href="{build.ADDRESS}{build.folder(other)}"', page)
                self.assertIn(f'<a href="/{build.folder(other)}" hreflang="{tag}"', page)
            self.assertIn(f'<link rel="canonical" href="{build.ADDRESS}{build.folder(code)}">', page)

    def test_own_font_has_the_letters_it_is_used_for(self):
        ranges = re.search(r"unicode-range: ([^;]+);", (build.SITE / "styles.css").read_text())[1]
        more = set()
        for part in ranges.split(", "):
            first, _, last = part[2:].partition("-")
            more |= set(range(int(first, 16), int(last or first, 16) + 1))
        latin = set(range(0x100)) | {0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026}
        symbols = {0x2318, 0x202F}  # the Mac's command key and a thin space, which any system font has
        for code, *_ in build.LANGUAGES:
            if code in ("ar", "he", "hi", "ja", "ko", "zh"):
                continue
            with self.subTest(language=code):
                used = {ord(letter) for value in build.read_text(code).values() for letter in value}
                self.assertEqual(set(), used - latin - symbols - more)
                if code not in build.MORE_LETTERS:
                    self.assertLessEqual(used - latin - symbols, {0x201A, 0x201E, 0x152, 0x153, 0x202F})

    def test_says_what_is_true_of_the_released_versions(self):
        self.assertIn("alpha", self.data["desktop"]["version"])
        self.assertFalse(self.data["phone"]["version"].startswith("0."),
                         "The page says that 1.0.0 is out: run tools/site_releases.py once it is")


if __name__ == "__main__":
    unittest.main()
