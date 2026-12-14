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
# licence list:
docker exec -w /work/desktop ljrust sh -c 'python3 tools/third_party_licenses.py > THIRD-PARTY-LICENSES.md'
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

## Measuring

```sh
docker exec ljrust bash -c '. ~/session.env; . ~/measure.sh; cd ~; cold_start; sleep 3;
    P=$(pgrep -nx latentjam); mem $P; cpu $P 10'
```

`cold_start` polls for the mapped window every 10 ms (xdotool's own `--sync` polls only every
0.5 s, which made every start look like 0.52 s).
