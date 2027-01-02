<p align="center">
  <img src="branding/logo.svg" width="120" alt="LatentJam logo">
</p>

<h1 align="center">LatentJam</h1>

<p align="center">
  <b>A music player that knows what your library <i>sounds</i> like.</b><br>
  Free and offline, for the songs already on your phone: no account, no streaming, no network.
</p>

<p align="center">
  <a href="https://github.com/Nikita-sud/latentjam/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/Nikita-sud/latentjam?style=flat-square&color=2E7D32"></a>
  <a href="https://play.google.com/store/apps/details?id=io.github.nikitasud.latentjam.kmp"><img alt="Google Play" src="https://img.shields.io/badge/Google%20Play-install-01875F?style=flat-square&logo=googleplay&logoColor=white"></a>
  <a href="https://f-droid.org/packages/io.github.nikitasud.latentjam.kmp/"><img alt="F-Droid" src="https://img.shields.io/f-droid/v/io.github.nikitasud.latentjam.kmp?style=flat-square&color=1976D2&logo=fdroid&logoColor=white"></a>
  <a href="https://github.com/Nikita-sud/latentjam/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Nikita-sud/latentjam/total?style=flat-square&color=00695C&label=downloads"></a>
  <a href="https://github.com/Nikita-sud/latentjam/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/Nikita-sud/latentjam?style=flat-square&color=F9A825"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platform-Android%207%2B%20%7C%20iOS%2015.1%2B-1450A8?style=flat-square">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-Apache%202.0-8E24AA.svg?style=flat-square"></a>
  <a href="https://github.com/sponsors/Nikita-sud"><img alt="Sponsor" src="https://img.shields.io/badge/sponsor-%E2%9D%A4-EA4AAA?style=flat-square&logo=githubsponsors&logoColor=white"></a>
  <a href="https://paypal.me/NichitaBulgaru"><img alt="PayPal" src="https://img.shields.io/badge/PayPal-donate-003087?style=flat-square&logo=paypal&logoColor=white"></a>
  <a href="https://ko-fi.com/latentjam"><img alt="Ko-fi" src="https://img.shields.io/badge/Ko--fi-support-FF5E5B?style=flat-square&logo=kofi&logoColor=white"></a>
</p>

<p align="center">
  <b><a href="https://play.google.com/store/apps/details?id=io.github.nikitasud.latentjam.kmp">Google Play</a></b> ·
  <b><a href="https://github.com/Nikita-sud/latentjam/releases/latest">Android APK</a></b> ·
  <b><a href="https://f-droid.org/packages/io.github.nikitasud.latentjam.kmp/">F-Droid</a></b> ·
  <b><a href="#install">iPhone (sideload, not on the App Store)</a></b> ·
  <b><a href="https://github.com/Nikita-sud/latentjam/releases/tag/desktop-v0.1.0-alpha.2">Desktop (alpha)</a></b><br>
  <sub>No account · no analytics · no ads · no internet permission on Android · <a href="#support">Support</a> · <a href="PRIVACY.md">Privacy</a> · <a href="#install">Install guide</a></sub>
</p>

---

Shuffle on a local player is a dice roll. Pick a song in LatentJam and **SMART**, its shuffle, queues
up others from your own library that sound like they belong next to it. **For You** brings back the
records you own and forgot. Edit your tags, follow synced lyrics, see your library as a map. The
models that listen to your music run on the phone itself, so nothing about your listening ever
leaves it.

<p align="center">
  <img src="docs/media/walkthrough.gif" width="270" alt="LatentJam: opening the player and following synchronised lyrics">
</p>

<p align="center"><a href="docs/media/player-demo.mp4">Player & lyrics · 25 seconds</a> · <a href="docs/media/walkthrough.mp4">Explore the app · 46 seconds</a></p>

<p align="center">
  <img src="docs/media/player.png" width="170" alt="Now playing in SMART mode">&nbsp;&nbsp;
  <img src="docs/media/for-you.png" width="170" alt="For You page">&nbsp;&nbsp;
  <img src="docs/media/lyrics.png" width="170" alt="Synchronised lyrics with tap-to-seek">&nbsp;&nbsp;
  <img src="docs/media/playlists.png" width="170" alt="Favourite, recent and personal playlists">
</p>

<p align="center"><sub>Android screens from version 0.5 (tag editing and other newer features aren't pictured) with a fictional demo library: invented artists, original artwork and timed demo lyrics. More screens, both themes and the library map are in <a href="docs/media/README.md">docs/media</a>.</sub></p>

## Install

> Tag editing writes to your real files, so back up the music you care about before a big edit. SMART
> gets noticeably better once the first background analysis has finished; 1.0.0 has a new sound model,
> so it analyses the whole library once more after the update. Found a bug?
> [Open an issue](https://github.com/Nikita-sud/latentjam/issues).

**Which one?** On Android, Google Play is the easiest: it picks the right build for your phone and
updates the app for you. F-Droid updates it too, but can be a release behind. The APK from the
Releases page needs no store, and you update it yourself. On iPhone, sideload the IPA.
On a computer, there is an early alpha for macOS, Windows and Linux (last item below).

- **[Google Play](https://play.google.com/store/apps/details?id=io.github.nikitasud.latentjam.kmp)** —
  install it like any other app. Requires **Android 7.0+**. If you already have the GitHub or F-Droid
  version, export your data and uninstall it first (see *Switching* below): the Play version is
  signed with a different key and can't install over it.
- **Android APK** — from the [Releases page](https://github.com/Nikita-sud/latentjam/releases/latest),
  download `LatentJam-vX.Y.Z-arm64.apk` (about 28 MB; fits almost any phone from the last decade).
  Old 32-bit phones need the `armv7` APK (about 25 MB). Open it on the phone, allow installing
  unknown apps and tap through Play Protect's warning. Requires **Android 7.0+**. Version 1.0.0 is
  signed with a new key and can't install over an APK from here up to 0.9.10: export your data and
  uninstall that one first (see *Switching* below).
- **[F-Droid](https://f-droid.org/packages/io.github.nikitasud.latentjam.kmp/)** builds LatentJam
  from this source on its own schedule, so it can trail the newest release here; it builds one APK
  per processor type.
- **iPhone IPA** — not on the App Store or TestFlight. The IPA (about 39 MB) is **unsigned**: install
  it with AltStore Classic, SideStore or Sideloadly, which re-sign it with your Apple ID; with a free
  Apple ID the install must be refreshed every 7 days. Requires **iOS 15.1+**. To get new versions in
  AltStore Classic or SideStore, add this source (Sources → +):
  `https://raw.githubusercontent.com/Nikita-sud/latentjam/main/website/altstore.json`. It points at
  the same IPAs as the Releases page. AltStore PAL (the EU marketplace) installs only apps
  notarized by Apple, so LatentJam is not available there. Music comes from files
  you import through the Files app and from songs downloaded to your Music library. Protected Apple
  Music downloads play and are searchable but can't be analysed by sound, so SMART, the map and the
  mixes work best with imported files or DRM-free purchases.
- **Desktop (alpha)** — an early alpha for **macOS** (Apple silicon, macOS 14.2+), **Windows** (x64 and
  arm64) and **Linux** (x86-64) is on its own
  [release page](https://github.com/Nikita-sud/latentjam/releases/tag/desktop-v0.1.0-alpha.2). It is a separate
  application written in Rust that plays the music files on your computer and builds SMART queues
  from them; its source is on the
  [`feat/desktop-linux`](https://github.com/Nikita-sud/latentjam/tree/feat/desktop-linux/desktop) branch,
  not yet on `main`. It passes its automated tests on all three systems, but nobody has run it by
  hand on Windows or Linux yet. The packages are unsigned, so macOS and Windows show a warning; the
  release page says how to get past it. It does not update itself.

**Where your music comes from on Android:** LatentJam plays what Android's own media index knows
about; there is no manual "add folder" yet. If songs are missing, try Settings → Library → Refresh
library: it first asks Android to index music it has not indexed yet, on the phone and on SD cards.
If songs are still missing, look for a hidden `.nomedia` file in their folder, which tells Android
to skip it. Settings → Library → Music sources picks which folders appear.

**Updating:** Google Play and F-Droid update the app for you. Otherwise install the new APK over the old one (your
library, history and settings stay), or sideload the new IPA (with the source above, AltStore
Classic and SideStore show it as an update). The app never goes online, so it can't
announce new versions: watch this repository for releases (Watch → Custom → Releases).

<details>
<summary>Switching between F-Droid, the GitHub APKs and Google Play</summary>

All three are signed with different keys and can't update each other. Neither can a GitHub APK from
1.0.0 on update one up to 0.9.10. Export your data (Settings → Local
backup), uninstall, install the other one, then restore. The backup carries your playlists
(including manual order, addition order and *Keep together in SMART*), your favourites in their order, listening history, recent
searches, hidden tracks, the tracks and artists you told SMART not to recommend, the duplicate
finder's decisions (the copies you marked *Not duplicates*), and your settings. Your current queue
and the equaliser's current setting are not part of it. Two things from the equaliser are: the
presets you saved, with the names you gave them, and your output levels, with the names of their
outputs. The song analysis isn't included either and runs again.
Restore with the same version or a newer one: an older version refuses a newer backup whole rather
than restore half of it, so if the install you switch to is behind (F-Droid builds a release some
days after it appears here), wait for its update first.

</details>

**First launch:** LatentJam asks for access to your music (notifications are optional, for analysis
progress; saving edited tags asks for permission to change those files; see [PRIVACY.md](PRIVACY.md)).
It then analyses your songs on the phone and shows a progress count; you can play music meanwhile.
SMART improves as more of the library is done and never falls back to a random shuffle. On iPhone,
analysis runs only while the app is open (plus a short grace period after you leave it), so leave it open
a while at first.

## Features

- 🎧 **SMART shuffle** — tap the shuffle button until it shows SMART, then pick any song. The queue
  that follows stays close to that song's sound and mood and moves gently from track to track. Start
  from an obscure record and you stay in that corner of your library instead of sliding toward your
  most-played songs. It notices what you skip during a session; any track or artist can be marked
  *Don't recommend* (Settings lists your exclusions), and a playlist can be *kept together in SMART*.
- ✨ **For You** — rediscovery, not discovery: you already own everything here. One confident pick,
  then rows such as songs you left unfinished, favourites gone quiet, what you play at this time of
  day, **mixes** of your library grouped by sound and a **sonic journey** from one track to a distant
  one. A never-played pick you pass over rests for a few days.
- 🏷️ **Tags read properly** — albums sort by their original release year (a 2011 remaster of a 1973
  album reads 1973), names garbled by a wrong charset ("GrÃ¼ÃŸe") show as "Grüße" again without
  retagging, and every genre and credited artist of a track is kept.
- ✏️ **Edit your tags** — one song, a whole album, an artist or any selection, in MP3, FLAC, M4A,
  Ogg and Opus: title, artists, album, album artist, genre, year, track and disc numbers (with
  totals), lyrics and cover. The audio is never touched, and a save cut off by a crash or a full
  disk ends as the original file or the edited one, never a mix. On iOS, songs you imported can be
  edited; Music-library songs are read-only.
- 🎤 **Lyrics** — embedded in MP3, FLAC, M4A, Ogg and Opus files, or from a `.lrc` file named like
  the song (on Android, allow its folder under Settings → Library; on iOS, put it beside the song in
  LatentJam's Imported folder). Timed lyrics follow the song, and a tap on a line seeks there.
- 🔎 **Search that ranks like you expect** — titles first, then artist, album, genre, lyrics and
  finally what the words mean, so a query in one language can still find tags in another. Word order
  doesn't matter (`eminem mockingbird`), years and decades narrow results (`80s`), a typo or the wrong
  keyboard layout still finds the song, and фонк finds *phonk*, all on the phone. On Android,
  **By sound** finds songs by a description of how they sound (`calm piano`).
- 🗺️ **A map of your library** — songs that sound alike sit together, so your genres appear as
  islands you can tap through, and any track can show where it lives. Add it as a page under
  Settings → Pages.
- 🎚️ **A real player underneath**
  - The player slides up over your library; the cover flips to show the track's details, and the
    seek bar previews the lyric line as you scrub.
  - An editable queue that survives restarts; playlists with M3U import/export, drag-to-reorder and
    their own sort order; album, artist and genre browsing (a genre opens on its artists, then their
    albums), and folders as a tree or a flat list.
  - Fades on pause and track changes, an optional crossfade of up to 12 s,
    volume normalisation, an equaliser, a sleep timer.
  - A duplicate finder that recognises the same recording saved twice even when the tags differ,
    and tells you which copy to keep.
  - Local backup and restore.
  - Playlists, favourites and listening history kept the same on several devices through a folder that
    you sync yourself (Syncthing, a cable). It is off until you choose a folder, and the
    [files](docs/folder-sync-format.md) are not encrypted.
- ⚙️ **Make it yours** — in **Settings → Pages**, show, hide and reorder pages, pick the one to open
  on, and add the **Statistics** dashboard (listening time, habits, first listens, top tracks and
  artists; also under Settings → Statistics).
- 📱 **On Android** — three home-screen widgets that wear the playing track's colour, a Quick
  Settings tile, Android Auto, and headphone or system media buttons that pick the last queue back
  up without opening the app. An audio file opened from a file manager or another app plays even
  when it is not in your library, and **Add to library** in its menu saves a copy.
- 🌍 **18 languages** — including Russian, Romanian, Arabic and Hebrew (right-to-left), Chinese,
  Japanese and Korean, with correct plural forms.

iOS has everything above except the Android extras; crossfade, the equaliser and volume normalisation work on imported
files, not on Music-library items (see [the platform table](#one-engine-two-platforms)).

## How SMART works

Every track is described by its sound, its tags and what is known about its artist. SMART picks the
next song by weighing those against what you have just played and the track you started from. All of
it is computed on the device:

| Signal | Dimensions | Where it comes from |
|---|---:|---|
| **Audio embedding** | 384 | fp_window MobileNetV4 on raw waveforms, with quantization-aware training and LatentJam's native kernel for 4-bit projections |
| **Metadata embedding** | 384 | A 4 MB text encoder trained to reproduce MiniLM's sentence vectors (with search phrases in twenty languages), over trusted `genre; artist; original year; language` tags |
| **Artist knowledge** | 384 | What an offline teacher wrote about the 350k MusicBrainz and Wikidata artists the name index knows (its 190k confident answers are kept, about 20 bytes each); a small adapter guesses it for the rest |

**Retrieval.** Two rankings are interleaved into one 100-track candidate pool: audio close to the
track you picked, and what is known about the seed's artist (from the knowledge pack, or guessed
from its tags by the adapter when the pack doesn't know them). No hand-tuned weight sits between
them. Songs from a playlist you marked *Keep together in SMART* are added if retrieval missed them.

**No scoring network.** Until 0.8.0 a learned state encoder read your recent plays and a frozen
scorer network voted on the pool. 0.9.0 dropped both: in blind comparisons on public libraries the
queues without them were as good, and plans are built several times faster.

**The queue.** A scoring chain balances local coherence (closeness to the previous pick) against a
steady pull back toward the track you chose, and uses pool-relative semantic scores so niche corners
of a library stay intact. A small learned queue theme adds songs that belong
with the track you chose and gives them a bounded bonus; the walk carries on across top-ups. Metadata rules nudge repeated
artists down instead of banning them (each further song by one artist in a row must fit better by
more; Settings → SMART engine → Artist variety), suppress duplicate titles, other versions of a song
included, and keep one very dense cluster (cinematic and anime soundtracks) from crowding the queue.
Playlists marked *Keep together in SMART* earn points, not reserved slots: their songs join the
candidates and get a soft, bounded bonus next to the song you started from and next to each other,
with or without *Learn from my habits*; with nothing marked the queue is exactly as before. The finished queue is
ordered into gentle transitions.

**Messy tags.** Track *titles* are excluded from the embedding, so a filename like `Hard Techno Mix`
can't inject a genre claim. The language word comes from the file's tag, then from the language the
artist pack says they sing in, then from the script of the title, never from its words. A track with
no year carries its artist's decade.

**Tuning.** Every model SMART uses is frozen and *objective*: SMART ranks by what the music is.
*Learn from my habits* only decides between songs that fit equally well. Listening history is used on
the device, **never trained on and never uploaded**. The chain's constants are chosen by replaying
simulated listeners through the full chain and by blind judges, not by hand.

**Cold start.** The audio index builds in small persisted batches spread over the whole library.
Until it covers enough of the library, SMART builds the queue from the trusted metadata vectors
(genre, artist, year) rather than the audio ones — a real local ranking, never a random shuffle. It
abstains only when there is no trustworthy metadata to rank at all.

**What ships.** The app ships three ONNX graphs. The audio encoder analyzes windows of each track during
indexing. The metadata encoder runs at indexing and for search queries. A small semantic head turns
audio embeddings into the genre-family scores the map and the mixes use. The model bundle (graphs,
vocabulary, the artist index and the knowledge pack) is about 20 MB on both Android and iOS. There
is no precomputed per-track catalogue: an imported track takes exactly the same local path as
everything else.

## One engine, two platforms

The intelligence, SMART included, lives in shared Kotlin; each platform supplies only the native
seams.

| | Android | iOS |
|---|:---:|:---:|
| On-device ONNX inference | lj-infer (JNI) | lj-infer (C API, Swift host) |
| Audio decode for indexing | Desktop analysis codecs on ARM64, app decoders and MediaCodec | AVAudioFile / AVAudioConverter |
| Library source | MediaStore | Files import · Music library |
| Playback | Media3 (ExoPlayer) | AVAudioEngine (imported files) · MPMusicPlayerController (Music library) |
| Tag editing (MP3 · FLAC · M4A · Ogg · Opus) | ✓ | ✓ (imported files; Music library is read-only) |
| Equaliser | system effect | own AVAudioEngine graph (imported files) |
| Crossfade · volume normalisation | ✓ | ✓ (imported files) |
| Widgets · QS tile · Android Auto | ✓ | n/a |

## Building

```bash
# Android (debug)
./gradlew :androidApp:assembleDebug

# Android (release: R8-minified, per-ABI splits under androidApp/build/outputs/apk/release/)
./gradlew :androidApp:assembleRelease

# iOS (from the Xcode workspace, after one pod install)
cd iosApp && pod install
xcodebuild -workspace iosApp.xcworkspace -scheme iosApp -sdk iphonesimulator build
```

- [lj-infer](core/inference/README.md) is built from source with Rust 1.98.0. Install the targets for the platforms you build.

  ```bash
  rustup toolchain install 1.98.0 --profile minimal --target aarch64-linux-android,armv7-linux-androideabi,i686-linux-android,x86_64-linux-android
  rustup target add --toolchain 1.98.0 aarch64-apple-ios aarch64-apple-ios-sim
  ```

- Android ARM64 supports extra [analysis decoders](core/audio-dsp/desktop-codecs/README.md).
  Use `-Platentjam.desktopCodecs=OFF` to test platform decoding. Inference stays available.
- **JDK 17+** and the Android SDK; the first build pulls a large Kotlin/Native toolchain. Xcode's
  Gradle phase looks for the JDK on `PATH` plus `/opt/homebrew/opt/openjdk@21/bin`.
- **16 GB of RAM**: Gradle and Kotlin/Native get 8 GiB heaps.
- The Gradle daemon is disabled in `gradle.properties`, so every run starts cold.
- CocoaPods builds the local LatentJamInference and LatentJamMap pods for the iOS host.
- A release build fails when a method of its DEX needs more than 255 registers: R8 mis-encodes such
  a method and the app would not start. It needs python3 and the SDK's `dexdump`; see
  [tools/README.md](tools/README.md).

## Project layout

```
core/smart      similarity engine, SMART chain, tokenizer, MusicBrainz index
core/inference  on-device inference for audio, text and semantic scores on Android and iOS
core/library    library scanning, tag reading + crash-safe writing (FLAC/Ogg/MP4/ID3),
                lyrics (embedded + .lrc), playlists, catalogue grouping
core/playback   Media3 / AVAudioEngine playback, queue, equaliser
core/history    listening events, aggregates, For You impressions
composeApp      all UI, shared verbatim by both platforms
androidApp      packaging shell (see below)
iosApp          Xcode project + thin Swift host
build-logic     the build's own Gradle plugin: the Kotlin/Native name check
docs            design notes and validation records
fastlane        store listing and per-release changelogs (read by F-Droid)
branding        logo
tools           one-off scripts, research harnesses and release checks
```

`androidApp` holds no Kotlin on purpose. AGP 9 won't combine `com.android.application` with the
Kotlin Multiplatform plugin or with `kotlin-android`, so all code, `MainActivity` included, lives in
`composeApp` (an Android library) and `androidApp` only packages it.

## Contributing

Issues and pull requests are welcome; please run the host tests before opening a PR:

```bash
./gradlew testAndroidHostTest
```

They first run `checkNativeIdentifiers`, which catches test names Kotlin/Native rejects but the JVM
accepts (its own tests: `./gradlew :build-logic:test`).

<details>
<summary>Optional checks with fixtures</summary>

Each skips unless its fixture is present, so the default run stays fast and offline.

- **SMART parity** replays the reference implementation's own recorded model outputs through this
  port and asserts the resulting queues match *exactly*. Point `SMART_PARITY_FIXTURE` at a fixture
  made by `tools/export_parity_fixture.py --scorer semtext1344` (generating one needs the
  maintainer's offline data and the 0.8.0 state and scorer nets, which the app no longer ships).
- **Chain and For You simulations** replay recorded outputs and synthetic listeners through the full
  chain; they are how the recommender's constants are chosen and defended. They need
  `SMART_PARITY_FIXTURE` and `SMART_SIM_INPUT`.
- **Real files** check codecs against actual music, because synthetic fixtures only prove a codec
  matches one reading of the spec. Point `TAG_REAL_FILES` at a folder of mixed files (every codec,
  read and edit, never modified) and `TAG_REAL_FILES_OUT` at a scratch folder (adds the crash-safe
  write; copies land there), `ID3_REAL_FILES` at `.mp3`s (ID3 reader) and `REAL_AUDIO_FILE` at one
  track (embedded lyrics).

Gradle doesn't track these variables, so add `--rerun` to the test task, e.g.
`TAG_REAL_FILES=~/Music TAG_REAL_FILES_OUT=/tmp/lj-tags ./gradlew :core:library:testAndroidHostTest --rerun`.

</details>

## Support

LatentJam is free and has no paid tier: no account, no ads, no analytics. You can support it through
**[GitHub Sponsors](https://github.com/sponsors/Nikita-sud)**, **[Ko-fi](https://ko-fi.com/latentjam)** or
**[PayPal](https://paypal.me/NichitaBulgaru)**.
Donations go towards an App Store release and keep the project going. Stars, issues and pull
requests help just as much — see [Contributing](#contributing).

Thank you to everyone who already supports LatentJam — see [SUPPORTERS.md](SUPPORTERS.md).

## Credits

LatentJam builds on:

- **[MobileNetV4](https://arxiv.org/abs/2404.10518)** — the audio encoder's architecture
- **[EfficientAT](https://github.com/fschmid56/EfficientAT)** — the MN10 teacher for audio and semantic scores
- **[PE-AV Large](https://huggingface.co/facebook/pe-av-large)** and **[CLAP2-L](https://huggingface.co/laion/clap2-large-audioxl-s1B)** — additional teachers for fp_window
- **[MiniLM](https://arxiv.org/abs/2002.10957)** — the teacher behind the text embeddings and the knowledge pack
- **[MusicBrainz](https://musicbrainz.org/)** and **[Wikidata](https://www.wikidata.org/)** — the CC0 artist data behind smart search and the knowledge pack
- **[DeepSeek](https://www.deepseek.com/)** — the offline teacher whose artist descriptions the knowledge pack distills
- **[Compose Multiplatform](https://www.jetbrains.com/compose-multiplatform/)**, **[Koin](https://insert-koin.io/)**, **[Coil](https://coil-kt.github.io/coil/)**, **[Media3](https://developer.android.com/media/media3)**

## Licence

**Apache-2.0** — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

Bundled models under `androidApp/src/main/assets/ml/` (mirrored in `iosApp/iosApp/ml/`) are covered
by permissive licences documented in [LICENSE-MODEL.txt](androidApp/src/main/assets/ml/LICENSE-MODEL.txt).

The 2,703,575-byte fp_window encoder uses 4-bit projection blocks of 32 weights and INT8
weights for the other convolutions. Its separate FP32 head, retained from an earlier S384-C
export, maps 384 audio features to 27 routing scores learned from open training records, MN10 targets and FMA
genre tags. The [recording credits](androidApp/src/main/assets/ml/training-credits.tsv)
list sources and licences. Those sources retain their own terms. The original training
corpora of the teachers have not been independently cleared in full.

<p align="center"><sub>Everything runs on your device. Your taste stays there.</sub></p>
