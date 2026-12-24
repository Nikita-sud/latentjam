#!/usr/bin/env python3
"""Build the standalone GitHub Pages site using only public, allowlisted assets."""

import html
import json
from pathlib import Path
import re
import shutil

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "website"
OUTPUT = ROOT / "build" / "site"

# Album, artist, the page colour while it plays, and the accent. In the order of the wall.
COVERS = (
    ("night-current", "Night Current", "Lumen Ferry", "#112536", "#72d5cd"),
    ("neon-postcards", "Neon Postcards", "Velvet Antenna", "#1d1238", "#ff8fa5"),
    ("second-breakfast", "Second Breakfast", "Copper Kettle Club", "#33251a", "#f0b27a"),
    ("longwave", "Longwave", "Saltwater Radio", "#0c3a3a", "#f4d35e"),
    ("cold-swim", "Cold Swim", "Polar Lido", "#12394a", "#9adcec"),
    ("last-stop-harbour", "Last Stop, Harbour", "The Late Trams", "#17394a", "#f2b84b"),
    ("extra-lives", "Extra Lives", "Plum Arcade", "#3a1440", "#7de2d1"),
    ("golden-hours", "Golden Hours", "Juniper Signal", "#45251a", "#f0c09a"),
    ("understory", "Understory", "Marrow & Fern", "#10291f", "#a9d893"),
    ("rings", "Rings", "Paper Cassini", "#0c1a2e", "#e8c79a"),
    ("kitchen-floor", "Kitchen Floor", "Rust & Honey", "#20393c", "#efb35a"),
    ("field-notes", "Field Notes", "Static Meadow", "#33284a", "#f0b7b3"),
    ("concrete-garden", "Concrete Garden", "North Stairwell", "#22242a", "#ff8d7a"),
    ("soft-geometry", "Soft Geometry", "Aster Loom", "#172827", "#efb86c"),
    ("low-water", "Low Water", "Ember Canal", "#46202b", "#ffd9a0"),
    ("quiet-orbit", "Quiet Orbit", "Sora Atlas", "#352945", "#dfc6f4"),
    ("windfall", "Windfall", "Glass Orchard", "#2a3820", "#eac06a"),
    ("short-orbit", "Short Orbit", "Tin Comet", "#16181f", "#f7a83b"),
    ("paperwork", "Paperwork", "Kite Bureau", "#1f3347", "#f2c14e"),
    ("balcony", "Balcony", "Mirador Unit", "#2b2e44", "#f6bfa0"),
    ("route-9", "Route 9", "Nightbus Choir", "#191b2b", "#f8d047"),
    ("lamplight", "Lamplight", "Moth Parade", "#23303b", "#f7e3a1"),
    ("slow-mail", "Slow Mail", "Cedar Telegraph", "#2b3f35", "#ecdcb9"),
    ("even-numbers", "Even Numbers", "Hollow Metronome", "#352d49", "#f0a184"),
)

# Name in website/media, alternative text, and whether the first screen shows it.
SHOTS = {
    "desktop-library": ("LatentJam on a computer: the For You page with rows of albums, and beside it the SMART queue that started from Blue Hour.", True),
    "desktop-player": ("The full player on a computer: the Blue Hour cover and controls on the left, timed lyrics on the right.", False),
    "phone-player": ("The player on a phone: Blue Hour by Lumen Ferry, with SMART shuffle on.", True),
    "phone-queue": ("The queue SMART made from Blue Hour: songs by Lumen Ferry, Sora Atlas, Paper Cassini and Hollow Metronome.", False),
    "phone-for-you": ("The For You page on a phone, with a song never played before, afternoon songs and mixes.", False),
    "phone-lyrics": ("Lyrics on a phone, with the line being sung highlighted.", False),
    "phone-map": ("The map: dots for songs, gathered into named regions, with buttons to play a region or start SMART from it.", False),
}


def webp_size(path):
    data = path.read_bytes()[:30]
    if data[12:16] == b"VP8 ":
        return int.from_bytes(data[26:28], "little") & 0x3FFF, int.from_bytes(data[28:30], "little") & 0x3FFF
    if data[12:16] == b"VP8L":
        bits = int.from_bytes(data[21:25], "little")
        return (bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1
    if data[12:16] == b"VP8X":
        return int.from_bytes(data[24:27], "little") + 1, int.from_bytes(data[27:30], "little") + 1
    raise SystemExit(f"Not a WebP picture: {path}")


def shot(name):
    alt, first = SHOTS[name]
    device = name.split("-")[0]
    picture = SITE / "media" / f"{name}.webp"
    if not picture.exists():
        return (f'<div class="shot {device} missing" id="shot-{name}"><p>Screenshot of the '
                f'{"desktop program" if device == "desktop" else "phone app"} goes here</p></div>')
    width, height = webp_size(picture)
    loading = 'fetchpriority="high"' if first else 'loading="lazy"'
    return (f'<img class="shot {device}" id="shot-{name}" src="assets/{name}.webp" width="{width}" height="{height}" '
            f'alt="{html.escape(alt)}" {loading}>')


def covers():
    buttons = []
    for index, (name, album, artist, field, ink) in enumerate(COVERS):
        label = html.escape(f"{album} by {artist}")
        buttons.append(f'<label><input type="radio" name="record" data-field="{field}" data-ink="{ink}"{" checked" if index == 0 else ""}>'
                       f'<img src="assets/covers/{name}.webp" width="320" height="320" alt="{label}" loading="lazy"></label>')
    return "".join(buttons)


def render(page, releases):
    values = {"covers": covers(), "phone.version": releases["phone"]["version"], "phone.page": releases["phone"]["page"],
              "desktop.version": releases["desktop"]["version"], "desktop.page": releases["desktop"]["page"]}
    values |= {f"shot:{name}": shot(name) for name in SHOTS}
    for name, file in releases["files"].items():
        size = f"{file['bytes'] / 1e6:.0f}&nbsp;MB"
        values[f"{name}.url"], values[f"{name}.size"] = file["url"], size
        version = releases["phone" if name in ("android-arm64", "android-armv7", "iphone") else "desktop"]["version"]
        page = page.replace(f'<li data-file="{name}">', f'<li data-file="{name}" data-about="Version {version}, {size}.">')

    def value(match):
        if match[1] not in values:
            raise SystemExit(f"index.html asks for an unknown value: {match[1]}")
        return values[match[1]]
    return re.sub(r"\{\{([^}]+)\}\}", value, page)


def main():
    if OUTPUT.is_symlink():
        raise SystemExit(f"Refusing to build through a symbolic link: {OUTPUT}")
    if OUTPUT.exists():
        shutil.rmtree(OUTPUT)
    assets = OUTPUT / "assets"
    (assets / "covers").mkdir(parents=True)
    releases = json.loads((SITE / "releases.json").read_text())
    (OUTPUT / "index.html").write_text(render((SITE / "index.html").read_text(), releases))
    for name in ("styles.css", "script.js", "pick-download.js", "altstore.json"):
        shutil.copyfile(SITE / name, OUTPUT / name)
    shutil.copyfile(ROOT / "branding" / "logo.svg", assets / "logo.svg")
    for name in ("Roboto-latin.woff2", "Roboto-OFL.txt"):
        shutil.copyfile(SITE / "fonts" / name, assets / name)
    for name, *_ in COVERS:
        shutil.copyfile(SITE / "covers" / f"{name}.webp", assets / "covers" / f"{name}.webp")
    shutil.copyfile(SITE / "covers" / "records.jpg", assets / "records.jpg")
    missing = []
    for name in SHOTS:
        picture = SITE / "media" / f"{name}.webp"
        if picture.exists():
            shutil.copyfile(picture, assets / picture.name)
        else:
            missing.append(name)
    (OUTPUT / ".nojekyll").touch()
    print(f"Site ready: {OUTPUT}")
    if missing:
        print("DRAFT, screenshots missing: " + ", ".join(missing))
    return missing


if __name__ == "__main__":
    import sys
    if main() and "--release" in sys.argv:
        sys.exit("Not published: the page still has empty places for screenshots.")
