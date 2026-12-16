# Building and checking the Rust desktop app on Linux, from any machine

A Docker container with a Rust toolchain, a virtual screen and a sound device that plays into
nothing. The app (`desktop/`, a Cargo workspace outside the Gradle build) is built and run in it as
on a Linux desktop; screenshots show the window and a recording of the null sink shows what was
played. Nothing is heard on the host. The host's own Rust is not used.

What this does not show: a real sound card, PipeWire, a GPU (Vulkan runs in software through Mesa's
lavapipe here), x86-64 when the host is an ARM machine.

## Files

- `Dockerfile`: Ubuntu 24.04, rustup stable (+ clippy, rustfmt, the Windows and macOS std
  libraries for `cargo check`), X11/Wayland/ALSA build headers, Xvfb, openbox, PulseAudio,
  D-Bus + xdg-desktop-portal(-gtk) for the folder dialog, ffmpeg (only to make test files).
- `start-session.sh`: starts Xvfb `:99`, openbox, a D-Bus session and PulseAudio with only a null
  sink `auto_null`; writes `~/session.env` that later shells source.
- `make-test-music.sh`: seven 20-second tagged sine tones, one per format, each at its own pitch
  (mp3 660 Hz with Cyrillic tags, flac 440 with Japanese tags, AAC-LC m4a 330, Vorbis 550,
  Opus 880, WAV 770, ALAC m4a 990).
- `play-scenario.sh`: records the null sink while clicking through play / pause / resume / next /
  a failing file / a natural track end / previous, with an `aplay` reference tone first.
- `segments.py`: splits a recording into runs of one pitch (or silence), 50 ms steps.
- `make-gapless-music.sh`: gapless pairs (one sine cut at sample 110431 and encoded as two files,
  in FLAC, MP3, AAC, Vorbis, Opus and ALAC, one pitch each) and a 20 s seek file whose pitch steps
  up 50 Hz each second. Run after `DURATION=4 make-test-music.sh` for short tones.
- `player-scenario.sh`: records the null sink while the player plays the whole list in order (the
  tones, then the gapless pairs), seeks in the seek file, pauses and resumes.
- `joins.py`: fits a sine to every 5 ms of each gapless pair's pitch in a recording; a gap or a
  click at the cut shows as a window that does not fit.
- `measure.sh`: `mem <pid>` (RSS/PSS from smaps_rollup), `cpu <pid> [s]`, `cold_start`.

## Build the image and start the container

```sh
docker build -t latentjam-desktop-check tools/desktop/linux-check
docker run -d --name ljrust --shm-size=512m \
    -v "$PWD/desktop:/work/desktop" \
    -v /some/host/folder:/shots \
    -v lj-cargo-registry:/opt/cargo/registry -v lj-target:/work/target \
    latentjam-desktop-check
for f in start-session.sh make-test-music.sh play-scenario.sh measure.sh; do
    docker cp tools/desktop/linux-check/$f ljrust:/home/listener/
done
```

Cargo's registry and target folder live in the two named volumes, not on the host file system.
`/shots` is where screenshots and recordings go.

## Build, test, lint (in the container)

```sh
docker exec -w /work/desktop ljrust cargo build --release        # binary: /work/target/release/latentjam
docker exec -w /work/desktop ljrust cargo test --workspace
docker exec -w /work/desktop ljrust cargo clippy --workspace --all-targets -- -D warnings
docker exec -w /work/desktop ljrust cargo fmt --all -- --check
docker exec -w /work/desktop ljrust cargo check --workspace --target x86_64-pc-windows-msvc
docker exec -w /work/desktop ljrust cargo check --workspace --target aarch64-apple-darwin
# decode + tag-read every test file without any sound device:
docker exec -w /work/desktop -e LJ_TEST_MUSIC=/home/listener/Music ljrust \
    cargo test -p lj-audio --test decode_folder -- --ignored --nocapture
# licence list and texts (THIRD-PARTY-LICENSES.md, THIRD-PARTY-NOTICES.txt), after any Cargo.lock change;
# --check compares instead of writing, as CI does:
docker exec -w /work/desktop ljrust python3 tools/third_party_licenses.py
```

`cargo build --target …` for Windows and macOS stops at the linker (no MSVC `link.exe`, no Apple
SDK in the container); `cargo check` and `cargo clippy` pass.

## Run the app

```sh
docker exec ljrust bash ~/start-session.sh          # once per container start
docker exec ljrust bash ~/make-test-music.sh        # ~/Music
docker exec ljrust bash -c '. ~/session.env; cd ~; nohup /work/target/release/latentjam > /tmp/app.log 2>&1 &'
```

The app prints what it does to stderr (`/tmp/app.log` above), for example
`[library] scan done: 7 files, 7 from cache, 0 tags read, …` on a start that reused the cache.

Every later `docker exec` that touches the screen, sound or D-Bus starts with `. ~/session.env`.
The container's PID 1 is `sleep`, so killed apps stay as zombies; use `pgrep -nx latentjam` for
the live one.

## Look, click, add a folder

```sh
docker exec ljrust bash -c '. ~/session.env; import -window root /shots/window.png'
docker exec ljrust bash -c '. ~/session.env; xdotool mousemove 820 84 click 1'      # "Add folder"
# The portal opens GTK's folder chooser titled "Add music folder". Type the path and press Return:
docker exec ljrust bash -c '. ~/session.env; W=$(xdotool search --name "Add music folder" | head -1);
    xdotool windowactivate --sync $W; xdotool key --window $W ctrl+l; sleep 0.5;
    xdotool type --delay 20 "/home/listener/Music/"; sleep 0.8; xdotool key Return'
```

With the window at its default place (x 400, y 37 on the 1280x1000 screen): list row N is at
y = 129 + 48·N; Prev / Play / Next are at (436, 932) / (507, 932) / (579, 932).

GTK's path entry completes names: for a folder whose subfolders share a prefix (e.g. `d00`…`d99`)
typing `…/Big/` gets `d` appended and selected. Press `Delete` before `Return`, or GTK may create
and return a folder named `d`.

## Listen (by recording)

```sh
docker exec ljrust bash ~/play-scenario.sh /shots/run      # writes run.wav, run.log, run-*.png
python3 tools/desktop/linux-check/segments.py /some/host/folder/run.wav   # runs of one pitch, 50 ms steps
```

By hand: `parecord -d auto_null.monitor --file-format=wav /shots/played.wav` (stop with
`pkill -INT parecord`). The first second or so of a parecord file can be missing, so compare the
app's start delay with the `aplay` reference tone in the same recording, not with absolute times.

## Switches the app reads

- `LATENTJAM_HOME=<dir>`: data in `<dir>/data`, cache in `<dir>/cache` instead of the XDG folders.
- `LATENTJAM_AUDIO_OUTPUT=null` or `wav:<path>`: no sound device; play in real time into nothing,
  or into a 16-bit WAV file (what the player renders, in blocks of 1024 frames; a stream opened
  again at the same format goes on in the same file).
- `LATENTJAM_OUTPUT_RATE=device` or `source`: keep the sound device at its own rate and resample
  in the app, or open it at the file's rate. Default: `source` on Linux (ALSA's default device is a
  sound server that converts by itself), `device` on macOS and Windows (asking for another rate
  there can switch the device for the whole system).
- `ICED_BACKEND=tiny-skia` (or `wgpu`): force the software renderer (or only the GPU one). By
  default iced tries wgpu first and falls back to tiny-skia.
- `LATENTJAM_THEME=dark`, `light` or `system`: the window's theme for this run, over the one saved in
  Settings (screenshots of both themes without clicking through Settings).
- `LATENTJAM_FRAMES=1`: once a second, on stderr, how many times the window was built and drawn
  (`[frames] 10 views, 10 draws`); one wheel step should cost one of each. `=2` also names every
  message, to find what asked for the others.

## Measuring

```sh
docker exec ljrust bash -c '. ~/session.env; . ~/measure.sh; cd ~; cold_start; sleep 3;
    P=$(pgrep -nx latentjam); mem $P; cpu $P 10'
```

`cold_start` polls for the mapped window every 10 ms (xdotool's own `--sync` polls only every
0.5 s, which made every start look like 0.52 s).

### Test harness window vs the designed window (2026-12-14)

Same container, same 10,000-track library (1 s MP3 files with tags, an embedded JPEG cover in
every 500th, plus one 90 s file that plays during "playing"; the scan cache wiped first), window
1280×800. "Old" is the plain test window before the design (the previous commit's `lj-ui`), "new"
the designed one. Idle: 20 s after start, then 10 s. Scrolling: 100 wheel steps over the list in
10 s. Playing: the 90 s file through the null sink. wgpu here is software Vulkan (Mesa lavapipe),
so its CPU numbers are the CPU drawing the whole window on every change; a real GPU was not
measured.

| Measure (10,000 tracks) | tiny-skia old | tiny-skia new | wgpu (lavapipe) old | wgpu (lavapipe) new |
|---|---|---|---|---|
| Window mapped after start | 0.041 s | 0.039–0.057 s | 0.085 s | 0.165 s |
| RSS idle | 30–50 MiB | 44–60 MiB | 159 MiB | 224 MiB |
| RSS playing | 55–75 MiB | 69–97 MiB | 218 MiB | 248 MiB |
| CPU idle / paused | 0.1 % / 0.0 % | 0.0–0.1 % / 0.0 % | 0.1 % / 0.0 % | 0.0 % / 0.0 % |
| CPU playing (state twice a second) | 1.2–3.0 % | 1.6–2.4 % | 3.0 % | 11.8 % |
| CPU while scrolling | 4.3 % | 37 % | 8.5 % | 68 % |

Release binary (Linux aarch64): 8,439,736 B old, 9,947,144 B new (Roboto 489 KB, icons 30 KB,
JPEG/PNG decoders).

Scrolling costs what the software renderer draws: a profile (`perf`, tiny-skia, scrolling) is
almost all tiny-skia's pipeline: solid fills 34 %, the header's colour wash gradient 20 %,
premultiply 12 %, clip masks 9 %; building the view is about 0.06 ms. The old window had neither
the wash nor row backgrounds. Drawing the window background twice (window clear plus a full-window
container fill) cost a third of it and is gone (58 % → 37 %).

### Scrolling cost, second round (2026-12-14)

Same container and library; 100 wheel steps down then up at 10 steps a second, then playing,
toggling the queue panel 10 times, typing a search (350 ms a key) and resizing between
1180×760 and 1280×800, 10 s each. CPU % of one core, mean of three runs (single runs for the
steps in between).

| Change (cumulative) | tiny-skia scroll | wgpu (lavapipe) scroll | frames a second while scrolling |
|---|---|---|---|
| before | 37.8 % | 48.2 % | 23 draws, 16 views |
| wash as solid bands, not a gradient layer | 14.4 % | 41.7 % | 20 / 17 |
| a hover found while drawing asks no second frame | 15.2 % | 32.9 % | 16 / 16 |
| no message per file without a cover | 15.3 % | 24.5 % | 10 / 10 |
| tiny-skia and iced_tiny_skia at opt-level 3 | 10.9 % | 25.2 % | 10 / 10 |

| Measure (3 runs) | tiny-skia before | tiny-skia after | wgpu before | wgpu after |
|---|---|---|---|---|
| idle | 0.0 % | 0.0 % | 0.0–0.1 % | 0.0–0.1 % |
| scrolling down / up | 36.8 / 39.2 % | 11.0 / 10.8 % | 48.4 / 45.8 % | 25.3 / 25.1 % |
| playing | 0.9 % | 0.8 % | 7.4 % | 6.2 % |
| queue panel | 8.6 % | 4.3 % | 3.7 % | 3.2 % |
| typing a search | 6.4 % | 3.1 % | 12.4 % | 9.6 % |
| resizing | 12.7 % | 4.6 % | 19.7 % | 19.9 % |

What a scroll step repainted: the damaged list area, and with it the whole 220 px colour wash,
which was a `stack` layer under the page holding a linear gradient: tiny-skia evaluates a
gradient per pixel through a full-window clip mask, three quarters of the CPU (`perf`). The wash
is now drawn as one solid band per step of 1/255 of opacity, in the page's own layer
(`ui/widgets/wash.rs`): tiny-skia max channel difference 1 against the gradient; wgpu, whose
gradient is interpolated on the GPU, differs by up to 5 inside the wash. A wheel step also cost
two frames: rows asked for a redraw when the list moved under the pointer (the frame being drawn
already shows it), and every row without a cover sent a message. What is left under tiny-skia is
fills and masks, and glyph hinting: iced_tiny_skia 0.14.1 does not cache glyphs with an empty
image (spaces), so every space on screen is hinted again each frame (~80 a frame; a one-line fix
in that crate measured 15.3 → 11.8 %, not applied here: it is upstream code).
