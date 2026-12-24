#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0

"""Extend the fictional demo library from 4 to 24 albums for screenshots.

Runs generate_demo_library.py first, then adds twenty more invented artists with original vector
covers. So that the map and the SMART queue in the pictures come from the app's analysis of real
music, every song's sound is a thirty-second clip the project generated earlier with Lyria 3,
repeated to the song's length. demo_sound_sources.json maps titles to clips. The clips are not in
the repository and the pictures do not contain them.

Requires numpy, Pillow, ffmpeg (libmp3lame) and rsvg-convert, and the folder with the clips.
python3 tools/readme/generate_demo_catalogue.py --clips DIR --output-dir /tmp/latentjam-readme-demo
"""
import argparse
import concurrent.futures
import json
import random
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image

SR = 44100
SOURCES = json.loads(Path(__file__).with_name("demo_sound_sources.json").read_text())


# ---------------------------------------------------------------- covers
def circle(x, y, r, fill="none", extra=""):
    return f'<circle cx="{x}" cy="{y}" r="{r}" fill="{fill}" {extra}/>'


def rect(x, y, w, h, fill, extra=""):
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}" {extra}/>'


def path(d, fill="none", stroke="none", width=0, extra=""):
    return f'<path d="{d}" fill="{fill}" stroke="{stroke}" stroke-width="{width}" {extra}/>'


def neon(a, b, c):
    bars = "".join(rect(0, 330 + i * 26, 600, 4 + i * 2, a) for i in range(10))
    return circle(300, 300, 170, b) + bars + path("M0 330H600", stroke=c, width=5)


def kettle(a, b, c):
    return (path("M170 260h260l36 210H134z", a) + path("M190 260a110 110 0 0 1 220 0z", b)
            + path("M452 320q70-10 84-80", stroke=a, width=30, extra='stroke-linecap="round"')
            + path("M220 170q80-90 160 0", stroke=c, width=14) + circle(300, 140, 14, c))


def ferns(a, b, c):
    out = ""
    for x, h, col in ((150, 380, a), (300, 440, b), (450, 340, c)):
        out += path(f"M{x} 600V{600 - h}", stroke=col, width=8)
        for i in range(9):
            y, s = 580 - i * h / 9.5, 95 - i * 8
            out += path(f"M{x} {y}q{s * .6} {-s * .1} {s} {-s * .7}q{-s * .8} {-s * .1} {-s} {s * .7}z", col)
            out += path(f"M{x} {y}q{-s * .6} {-s * .1} {-s} {-s * .7}q{s * .8} {-s * .1} {s} {s * .7}z", col)
    return out


def blocks(a, b, c):
    rng = random.Random(4)
    return "".join(rect(60 * i, 60 * j, 60, 60, rng.choice([a, a, b, c, "none"]))
                   for i in range(10) for j in range(3, 10))


def harbour(a, b, c):
    return (rect(0, 400, 600, 200, a) + rect(110, 230, 380, 170, b, 'rx="26"')
            + "".join(rect(140 + i * 86, 262, 62, 58, c, 'rx="8"') for i in range(4))
            + circle(190, 412, 26, c) + circle(410, 412, 26, c) + path("M0 200H600", stroke=c, width=4))


def rings(a, b, c):
    return "".join(circle(600, 600, 90 + i * 62, "none", f'stroke="{[a, b, c][i % 3]}" stroke-width="{34 - i * 2}"')
                   for i in range(9))


def moths(a, b, c):
    out = circle(300, 330, 120, c)
    for x, y, s in ((170, 230, 1), (430, 210, .8), (300, 460, 1.3), (120, 470, .7), (490, 430, .9)):
        out += (f'<g transform="translate({x} {y}) scale({s})">' + path("M0 0Q-80-70-84 4Q-60 50 0 14z", a)
                + path("M0 0Q80-70 84 4Q60 50 0 14z", b) + "</g>")
    return out


def orchard(a, b, c):
    out = ""
    for i in range(4):
        for j in range(3):
            x, y = 105 + i * 130, 215 + j * 130
            out += circle(x, y, 46, [a, b, c][(i + j) % 3]) + path(f"M{x} {y - 46}q4-22 22-26", stroke=a, width=5)
    return out


def comet(a, b, c):
    return ("".join(path(f"M{-60 + i * 30} {640 - i * 4}L{392 + i * 7} {192 + i * 7}", stroke=[a, b, c][i % 3], width=20)
                    for i in range(7)) + circle(430, 210, 84, c))


def waves(a, b, c):
    return "".join(path(f"M0 {200 + i * 34}" + "".join(f"q37.5 {-54 + i * 4} 75 0t75 0" for _ in range(4)),
                        stroke=[a, b, c][i % 3], width=12) for i in range(12))


def kite(a, b, c):
    return (path("M300 130L440 300L300 300z", a) + path("M300 130L160 300L300 300z", b) + path("M160 300L300 500L300 300z", c)
            + path("M440 300L300 500L300 300z", b, extra='opacity=".6"') + path("M300 500q60 40 0 70t0 60", stroke=a, width=6))


def canal(a, b, c):
    return (path("M0 180H600V600H0z", a) + path("M240 180L360 180L560 600L40 600z", b)
            + "".join(rect(290 - i * 24, 230 + i * 58, 20 + i * 48, 12 + i * 2, c, 'rx="7"') for i in range(6)))


def meadow(a, b, c):
    rng = random.Random(13)
    out = rect(0, 380, 600, 220, a)
    for _ in range(90):
        x, h = rng.randrange(0, 600), rng.randrange(80, 330)
        out += path(f"M{x} 600q{rng.randrange(-30, 30)} {-h / 2} {rng.randrange(-20, 20)} {-h}", stroke=rng.choice([b, c]), width=4)
    return out


def route(a, b, c):
    return (path("M80 640V420Q80 330 170 330H400Q500 330 500 230V150", stroke=a, width=54)
            + path("M80 640V420Q80 330 170 330H400Q500 330 500 230V150", stroke=b, width=6, extra='stroke-dasharray="26 22"')
            + circle(500, 150, 44, c))


def arcade(a, b, c):
    rows = ["01110001110", "11111011111", "11111111111", "11111111111", "01111111110", "00111111100", "00011111000", "00001110000", "00000100000"]
    return "".join(rect(80 + x * 40, 180 + y * 40, 40, 40, [a, b, c][(x + y) // 7])
                   for y, row in enumerate(rows) for x, bit in enumerate(row) if bit == "1")


def mail(a, b, c):
    return (rect(90, 220, 420, 280, a, 'rx="10"') + path("M90 230L300 390L510 230", stroke=b, width=14)
            + rect(410, 250, 70, 84, c) + "".join(path(f"M330 {262 + i * 18}h64", stroke=b, width=5) for i in range(4)))


def balcony(a, b, c):
    return (circle(410, 230, 96, c) + path("M90 600V300a110 110 0 0 1 220 0V600z", a)
            + "".join(rect(30 + i * 62, 460, 14, 140, b) for i in range(10)) + rect(0, 446, 600, 18, b))


def metronome(a, b, c):
    return (path("M230 160H370L450 520H150z", a) + path("M300 470L420 170", stroke=b, width=12) + circle(384, 260, 28, c)
            + "".join(path(f"M{280 - i * 4} {230 + i * 44}H{320 + i * 4}", stroke=b, width=5) for i in range(5)))


def tiles(a, b, c):
    out = ""
    for i in range(6):
        for j in range(5):
            x, y = i * 100, 150 + j * 100
            out += path(f"M{x} {y}h100v100z" if (i + j) % 2 else f"M{x} {y}v100h100z", [a, b, c][(i * 2 + j) % 3])
    return out


def lido(a, b, c):
    return (rect(70, 170, 460, 370, a, 'rx="60"')
            + "".join(path(f"M110 {232 + i * 62}q48-28 95 0t95 0t95 0t95 0", stroke=b, width=8) for i in range(5))
            + circle(420, 356, 34, c) + path("M250 380L392 362", stroke=c, width=24, extra='stroke-linecap="round"'))


# artist, album, genre, year, cover, background, three inks, songs
ALBUMS = [
    ("Velvet Antenna", "Neon Postcards", "Synthwave", 2024, neon, "#1d1238", ("#1d1238", "#ff5d7d", "#ffc15e"),
     ["Arcade Weather", "Neon Postcards", "Chrome Sunday", "Boulevard Ghosts",
      "Rear Projection", "Laser Lunch", "Motel Pool", "Tape Glow"]),
    ("Copper Kettle Club", "Second Breakfast", "Folk", 2019, kettle, "#f3ddb5", ("#b5482c", "#d9793f", "#33483e"),
     ["Second Breakfast", "Marmalade", "Porch Light", "Uneven Table",
      "Burnt Toast", "Two Sugars", "Garden Gate", "Wool Socks"]),
    ("Marrow & Fern", "Understory", "Acoustic", 2021, ferns, "#10291f", ("#4f9a62", "#8cc27a", "#d8dd8f"),
     ["Understory", "Soft Bark", "Creekside", "Moss Calendar"]),
    ("North Stairwell", "Concrete Garden", "Techno", 2025, blocks, "#d7d3cb", ("#22242a", "#7d8088", "#e2472f"),
     ["Concrete Garden", "Fluorescent", "Third Basement", "Handrail"]),
    ("The Late Trams", "Last Stop, Harbour", "Indie Rock", 2018, harbour, "#f2b84b", ("#1f4a5c", "#d8432f", "#fbf0d6"),
     ["Last Stop, Harbour", "Rain Delay", "Seven Minutes Late", "Window Seat",
      "Platform Change", "Ticket for One", "Night Depot", "Mind the Rain"]),
    ("Paper Cassini", "Rings", "Ambient", 2020, rings, "#0c1a2e", ("#2f5d8f", "#e8c79a", "#7fb1d6"),
     ["Rings", "Cloud Tops", "Signal Fade", "Far Side",
      "Moonlet", "Gap Year", "Ice Season", "Long Exposure"]),
    ("Moth Parade", "Lamplight", "Jazz", 2017, moths, "#23303b", ("#c98f5a", "#e5c08a", "#f7e3a1"),
     ["Lamplight", "Dust Waltz", "Porcelain", "After the Porch"]),
    ("Glass Orchard", "Windfall", "Classical", 2016, orchard, "#e6ecd9", ("#5b7a3b", "#c7502e", "#e4a93c"),
     ["Windfall", "Small Fugue", "Orchard at Six", "Ladder",
      "First Frost", "Beekeeper", "Low Branches", "Cider Press"]),
    ("Tin Comet", "Short Orbit", "Rock", 2022, comet, "#16181f", ("#f05a28", "#f7a83b", "#fbe9c6"),
     ["Short Orbit", "Tin Comet", "Burn Rate", "Hard Landing",
      "Launch Window", "Loose Bolt", "Re-entry", "Scorch Mark"]),
    ("Saltwater Radio", "Longwave", "Dub", 2015, waves, "#0f4a4a", ("#f4d35e", "#ee6c4d", "#9fd8cb"),
     ["Longwave", "Tidal Band", "Buoy", "Shortwave Reply",
      "Foghorn", "Harbour Static", "Lighthouse Hours", "Salt Line"]),
    ("Kite Bureau", "Paperwork", "Lo-fi Hip Hop", 2023, kite, "#cfe0e8", ("#e2604a", "#2d4a68", "#f2c14e"),
     ["Paperwork", "Coffee Ring", "Out of Office", "Stapler",
      "Lunch Break", "Lost Memo", "Carbon Copy", "Friday Cardigan"]),
    ("Ember Canal", "Low Water", "Soul", 2014, canal, "#e9a15b", ("#6d2f3f", "#b0413e", "#ffd9a0"),
     ["Low Water", "Slow Ferry", "Copper Sky", "Hold the Lock"]),
    ("Static Meadow", "Field Notes", "Shoegaze", 2021, meadow, "#f0b7b3", ("#7a5c93", "#4b3b6b", "#f7e2d0"),
     ["Field Notes", "Pollen", "Overgrown", "Soft Static"]),
    ("Nightbus Choir", "Route 9", "Drum & Bass", 2024, route, "#191b2b", ("#4a54d6", "#f5f1e3", "#f8d047"),
     ["Route 9", "Top Deck", "Request Stop", "Terminus",
      "Last Seat", "Exact Change", "Depot Lights", "Wrong Side of Town"]),
    ("Plum Arcade", "Extra Lives", "Chiptune", 2022, arcade, "#3a1440", ("#ff8fb1", "#ffd166", "#7de2d1"),
     ["Extra Lives", "Continue?", "Bonus Stage", "High Score",
      "Coin Slot", "Warp Zone", "Pixel Picnic", "Save Point"]),
    ("Cedar Telegraph", "Slow Mail", "Post-Rock", 2019, mail, "#3f5a4d", ("#ecdcb9", "#9a4a34", "#d98e4a"),
     ["Slow Mail", "Forwarding Address", "Airmail Blue", "Return to Sender"]),
    ("Mirador Unit", "Balcony", "Bossa Nova", 2013, balcony, "#f6cfa0", ("#e07a5f", "#3d405b", "#f2e6c9"),
     ["Balcony", "Tangerine", "Tiled Floor", "Half Past Warm"]),
    ("Hollow Metronome", "Even Numbers", "New Age", 2020, metronome, "#ddd6e8", ("#4a3f63", "#f1ecdf", "#d9643a"),
     ["Two", "Four", "Six", "Eight"]),
    ("Rust & Honey", "Kitchen Floor", "Funk", 2016, tiles, "#f7ead0", ("#c8502b", "#e9a13b", "#2f5d62"),
     ["Kitchen Floor", "Loose Tile", "Honey Jar", "Sunday Shoes",
      "Screen Door", "Bubblegum Bridge", "Summer Tenant", "Spare Key"]),
    ("Polar Lido", "Cold Swim", "House", 2025, lido, "#f1efe9", ("#2c8fb0", "#c9ecf2", "#f0653a"),
     ["Cold Swim", "Deep End", "Towel Weather", "Lane Four"]),
]


# ---------------------------------------------------------------- sound
def lay_out(clip, seconds):
    """A clip of about thirty seconds, repeated with crossfades until the song has its length."""
    pcm = subprocess.run(["ffmpeg", "-v", "error", "-i", str(clip), "-f", "f32le", "-ac", "1", "-ar", str(SR), "-"],
                         check=True, capture_output=True).stdout
    sound = np.frombuffer(pcm, "<f4")
    fade = SR
    if len(sound) < 15 * SR:
        raise ValueError(f"{clip} holds {len(sound) / SR:.1f} s of sound")
    piece = sound.copy()
    piece[:fade] *= np.linspace(0, 1, fade)
    piece[-fade:] *= np.linspace(1, 0, fade)
    total = int(seconds * SR)
    out = np.zeros(total + len(piece))
    for start in range(0, total, len(piece) - fade):
        out[start:start + len(piece)] += piece
    out = out[:total]
    return (out / max(1e-6, np.abs(out).max()) * .9 * 32767).astype("<i2").tobytes()


def draw_cover(folder, album):
    artist, title, _, _, art, bg, inks, _ = album
    r, g, b = (int(bg[i:i + 2], 16) for i in (1, 3, 5))
    ink = "#141414" if .299 * r + .587 * g + .114 * b > 140 else "#f5efe2"
    text = "".join(f'<text x="44" y="{y}" font-family="Helvetica,Arial,sans-serif" font-size="{s}" font-weight="{w}" fill="{ink}">{v.replace("&", "&amp;")}</text>'
                   for y, s, w, v in ((78, 34, 700, artist), (110, 21, 400, title)))
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="600" height="600" viewBox="0 0 600 600"><rect width="600" height="600" fill="{bg}"/>{art(*inks)}{text}</svg>'
    base = folder / title.replace("?", "")
    base.with_suffix(".svg").write_text(svg)
    subprocess.run(["rsvg-convert", "-o", str(base.with_suffix(".png")), str(base.with_suffix(".svg"))], check=True)
    Image.open(base.with_suffix(".png")).convert("RGB").save(base.with_suffix(".jpg"), quality=90, optimize=True)
    return base.with_suffix(".jpg")


def clip_for(clips, title):
    return clips / SOURCES[title]


def make_song(job):
    root, clips, index, number, cover = job
    artist, album, genre, year, _, _, _, songs = ALBUMS[index]
    title = songs[number - 1]
    seed = 1000 * (index + 1) + number
    duration = random.Random(seed).randrange(148, 292)
    output = root / "Music" / artist / album.replace("?", "") / f"{number:02d} - {title.replace('?', '')}.mp3"
    output.parent.mkdir(parents=True, exist_ok=True)
    tags = dict(title=title, artist=artist, album_artist=artist, album=album, genre=genre, date=year, track=f"{number}/{len(songs)}", language="eng",
                comment="LatentJam screenshot library. Fictional release.")
    command = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-f", "s16le", "-ar", str(SR), "-ac", "1", "-i", "-", "-i", str(cover),
               "-map", "0:a", "-map", "1:v", "-c:a", "libmp3lame", "-b:a", "80k", "-c:v", "copy", "-id3v2_version", "3"]
    for key, value in tags.items():
        command += ["-metadata", f"{key}={value}"]
    command += ["-metadata:s:v", "title=Album cover", "-metadata:s:v", "comment=Cover (front)", str(output)]
    subprocess.run(command, input=lay_out(clip_for(clips, title), duration), check=True)
    return dict(title=title, artist=artist, album=album, genre=genre, year=year, track=number, durationMs=duration * 1000, filename=output.name,
                relativePath=str(output.relative_to(root / "Music")), path=str(output), coverPath=str(cover), timedLyrics=False, fictional=True)


def replace_sound(job):
    """A clip behind the ID3 tag the first generator wrote (cover and lyric frames included)."""
    clips, track = job
    output = Path(track["path"])
    data = output.read_bytes()
    tag = data[:10 + sum(value << (7 * (3 - i)) for i, value in enumerate(data[6:10]))]
    command = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "s16le", "-ar", str(SR), "-ac", "1", "-i", "-",
               "-c:a", "libmp3lame", "-b:a", "80k", "-id3v2_version", "0", "-f", "mp3", "-"]
    pcm = lay_out(clip_for(clips, track["title"]), track["durationMs"] / 1000)
    output.write_bytes(tag + subprocess.run(command, input=pcm, check=True, capture_output=True).stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clips", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, default=Path("/tmp/latentjam-readme-demo"))
    args = parser.parse_args()
    root, clips = args.output_dir.expanduser().resolve(), args.clips.expanduser().resolve()
    subprocess.run([sys.executable, str(Path(__file__).with_name("generate_demo_library.py")), "--output-dir", str(root)], check=True)
    covers = [draw_cover(root / "Artwork", album) for album in ALBUMS]
    manifest = json.loads((root / "manifest.json").read_text())
    jobs = [(root, clips, i, n, covers[i]) for i, album in enumerate(ALBUMS) for n in range(1, len(album[7]) + 1)]
    with concurrent.futures.ProcessPoolExecutor(max_workers=6) as pool:
        added = pool.map(make_song, jobs)
        list(pool.map(replace_sound, [(clips, track) for track in manifest]))
        added = list(added)
    # Mixed across artists: seed_demo_history.py favours the songs that come first.
    lead, rest = manifest[:6], manifest[6:] + added
    random.Random(5).shuffle(rest)
    (root / "manifest.json").write_text(json.dumps(lead + rest, indent=2) + "\n")
    (root / "README.txt").write_text(__doc__)
    titles = [track["title"] for track in lead + rest]
    if len(set(titles)) != len(titles):
        raise ValueError("Song titles must be unique")
    print(f"{len(titles)} songs, {len(ALBUMS) + 4} albums in {root}")


if __name__ == "__main__":
    main()
