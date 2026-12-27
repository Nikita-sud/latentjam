#!/usr/bin/env python3
"""Build the standalone GitHub Pages site using only public, allowlisted assets."""

import html
import json
from pathlib import Path
import re
import shutil
import sys

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "website"
TOOL = Path(__file__)
OUTPUT = ROOT / "build" / "site"
ADDRESS = "https://latentjam.com/"
ISSUES = "https://github.com/Nikita-sud/latentjam/issues"

# File in website/text and folder on the site, language tag, own name. English lives at the root.
LANGUAGES = (
    ("en", "en", "English"), ("de", "de", "Deutsch"), ("es", "es", "Español"), ("fr", "fr", "Français"),
    ("id", "id", "Bahasa Indonesia"), ("it", "it", "Italiano"), ("pl", "pl", "Polski"), ("pt", "pt-BR", "Português"),
    ("ro", "ro", "Română"), ("tr", "tr", "Türkçe"), ("ru", "ru", "Русский"), ("uk", "uk", "Українська"),
    ("ar", "ar", "العربية"), ("he", "he", "עברית"), ("hi", "hi", "हिन्दी"), ("ja", "ja", "日本語"),
    ("ko", "ko", "한국어"), ("zh", "zh-Hans", "简体中文"),
)
RIGHT_TO_LEFT = ("ar", "he")
# Languages whose letters are in the second Roboto file; the others below Turkish use the system's font.
MORE_LETTERS = ("pl", "ro", "tr", "ru", "uk")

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

# Name in website/media, and whether the first screen shows it. The alternative text is "shot-…" in website/text.
SHOTS = {"desktop-library": True, "desktop-player": False, "phone-player": True, "phone-queue": False,
         "phone-for-you": False, "phone-lyrics": False, "phone-map": False}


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


def shot(name, text):
    alt, first = text[f"shot-{name}"], SHOTS[name]
    device = name.split("-")[0]
    picture = SITE / "media" / f"{name}.webp"
    if not picture.exists():
        return (f'<div class="shot {device} missing" id="shot-{name}"><p>Screenshot of the '
                f'{"desktop program" if device == "desktop" else "phone app"} goes here</p></div>')
    width, height = webp_size(picture)
    loading = 'fetchpriority="high"' if first else 'loading="lazy"'
    return (f'<img class="shot {device}" id="shot-{name}" src="/assets/{name}.webp" width="{width}" height="{height}" '
            f'alt="{html.escape(alt)}" {loading}>')


def covers(text):
    buttons = []
    for index, (name, album, artist, field, ink) in enumerate(COVERS):
        label = html.escape(text["cover"].format(album=album, artist=artist))
        buttons.append(f'<label><input type="radio" name="record" data-field="{field}" data-ink="{ink}"{" checked" if index == 0 else ""}>'
                       f'<img src="/assets/covers/{name}.webp" width="320" height="320" alt="{label}" loading="lazy"></label>')
    return "".join(buttons)


def read_text(code):
    return json.loads((SITE / "text" / f"{code}.json").read_text())


def text_problems(code):
    """What a translation got wrong that a machine can see."""
    english, text, problems = read_text("en"), read_text(code), []
    if list(text) != list(english):
        problems.append(f"keys differ or are in another order: {sorted(set(english) ^ set(text))}")
    for key in english.keys() & text.keys():
        if key == "translation-note" and not text[key]:
            continue  # a native speaker has read this language
        def parts(value):
            # Tags, places to fill in, code and version-like numbers have to survive.
            return (sorted(re.findall(r"</?\w+>|\{\w+\}|<code>[^<]*</code>", value)),
                    sorted(set(re.findall(r"(?!\d+\.000\b)\b\d+\.\d+(?:\.\d+)?|\b(?:x64|arm64|armv7|1809|M1|M3U|MP3|FLAC|SMART|ALSA)\b", value, re.A))))
        if parts(text[key]) != parts(english[key]):
            problems.append(f"{key}: {parts(english[key])} became {parts(text[key])}")
        if key.startswith(("js-", "no-", "shot-", "offer", "about", "size", "cover", "yours")) and re.search("[<&]", text[key]):
            problems.append(f"{key} is shown as plain text and can't hold markup")
        if re.search(r"&(?!amp;)|<(?!/?(?:a|b|code)>)", text[key]):
            problems.append(f"{key}: only <a>, <b>, <code> and &amp; are allowed")
        if '"' in text[key]:
            problems.append(f"{key}: use the language's own quotation marks, not the straight ones")
        if not text[key].strip():
            problems.append(f"{key} is empty")
    return problems


def folder(code):
    return "" if code == "en" else f"{code}/"


def languages(current, text):
    items = []
    for code, tag, name in LANGUAGES:
        other = read_text(code)
        here = ' aria-current="true"' if code == current else ""
        items.append(f'<li><a href="/{folder(code)}" hreflang="{tag}" lang="{tag}" data-language="{code}"{here} '
                     f'data-offer="{html.escape(other["offer"])}" data-close="{html.escape(other["offer-close"])}">{name}</a></li>')
    name = next(name for code, _, name in LANGUAGES if code == current)
    globe = ('<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/>'
             '<path d="M3.5 9h17M3.5 15h17"/></svg>')
    return (f'<details class="languages" id="languages"><summary aria-label="{html.escape(text["language"])}: {name}">{globe}'
            f'<span>{current.upper()}</span></summary><ul>{"".join(items)}</ul></details>')


def render(page, releases, code="en"):
    text = read_text(code)
    phone, desktop = releases["phone"], releases["desktop"]
    tag = next(tag for name, tag, _ in LANGUAGES if name == code)
    script = {key: value for key, value in text.items() if key.startswith(("js-", "no-")) or key == "yours"}
    foreign = code != "en"
    values = {
        "lang": tag, "dir": "rtl" if code in RIGHT_TO_LEFT else "ltr", "address": ADDRESS + folder(code),
        "alternates": "\n  ".join([f'<link rel="alternate" hreflang="{other}" href="{ADDRESS}{folder(name)}">' for name, other, _ in LANGUAGES]
                                  + [f'<link rel="alternate" hreflang="x-default" href="{ADDRESS}">']),
        "more-letters": ('<link rel="preload" href="/assets/Roboto-more.woff2" as="font" type="font/woff2" crossorigin>\n  '
                         if code in MORE_LETTERS else ""),
        "languages": languages(code, text), "covers": covers(text),
        "shots-language": f' {text["shots-language"]}' if foreign else "",
        "translation-note": (f'    <p>{text["translation-note"].replace("<a>", f"""<a href="{ISSUES}">""")}</p>\n' if foreign and text["translation-note"] else ""),
        "texts": json.dumps(script, ensure_ascii=False).replace("<", "\\u003c"),
        "phone.version": phone["version"], "phone.page": phone["page"],
        "desktop.version": desktop["version"], "desktop.page": desktop["page"],
    }
    values |= {f"shot:{name}": shot(name, text) for name in SHOTS}
    for name, file in releases["files"].items():
        size = text["size"].format(n=f"{file['bytes'] / 1e6:.0f}")
        values[f"{name}.url"], values[f"{name}.size"] = file["url"], f'<bdi class="nobr">{size}</bdi>'
        version = (phone if name in ("android-arm64", "android-armv7", "iphone") else desktop)["version"]
        if code in RIGHT_TO_LEFT:
            version = f"\u2066{version}\u2069"  # or "0.1.0-alpha.2" is drawn back to front
        about = html.escape(text["about"].format(version=version, size=size))
        page = page.replace(f'<li data-file="{name}">', f'<li data-file="{name}" data-about="{about}">')

    def phrase(key, *given):
        """A text, with its links and its version number filled in."""
        result, links = text[key], []
        for item in given:
            if item.endswith(".version"):
                result = result.replace("{version}", f'<span class="version">{values[item]}</span>')
            else:
                links.append(values.get(item, item))
        for address in links:
            result = result.replace("<a>", f'<a href="{address}">', 1)
        return result

    def value(match):
        if match[1].startswith("t:"):
            return phrase(*match[1][2:].split("|"))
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
    page = (SITE / "index.html").read_text()
    for code, *_ in LANGUAGES:
        if problems := text_problems(code):
            raise SystemExit(f"website/text/{code}.json: " + "; ".join(problems))
        (OUTPUT / folder(code)).mkdir(exist_ok=True)
        (OUTPUT / folder(code) / "index.html").write_text(render(page, releases, code))
    for name in ("styles.css", "script.js", "pick-download.js", "pick-language.js", "altstore.json"):
        shutil.copyfile(SITE / name, OUTPUT / name)
    shutil.copyfile(ROOT / "branding" / "logo.svg", assets / "logo.svg")
    for name in ("favicon.ico", "icon-192.png", "apple-touch-icon.png"):  # at the root, where search engines look
        shutil.copyfile(SITE / "icons" / name, OUTPUT / name)
    for name in ("Roboto-latin.woff2", "Roboto-more.woff2", "Roboto-OFL.txt"):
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
    if "--check-text" in sys.argv:
        found = text_problems(sys.argv[-1])
        sys.exit("\n".join(found) if found else print("Text is complete"))
    if main() and "--release" in sys.argv:
        sys.exit("Not published: the page still has empty places for screenshots.")
