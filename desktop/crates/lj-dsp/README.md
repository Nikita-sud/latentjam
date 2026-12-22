# lj-dsp

The app's own audio cores, rewritten in Rust for the desktop. There is no C in the build: `std`
only, `#![forbid(unsafe_code)]`.

- `equalizer`: a port of `core/audio-dsp/src/main/cpp/lj_equalizer.cpp` / `.h`. It has 10 bands,
  a bass shelf, an output level ("pre-amp") with ramps, settle, snap and start level, a look-ahead
  limiter, a restart fade, a PCM16 path with TPDF dither, and the Media3-style drain/continue.
- `biquad`: the parts of Signalsmith DSP's `BiquadStatic<double>` that the equalizer uses.
- `loudness`: a port of `lj_loudness.cpp` / `.h`, which gives a track's integrated LUFS and true
  peak in dBTP.
- `ebur128`: the parts of libebur128 1.2.6 that `lj_loudness` uses:
  - K-weighting;
  - 400 ms blocks with 75 % overlap;
  - the 0.1 LU histogram;
  - absolute and relative gating, and integrated loudness;
  - sample peak, and the 49-tap true-peak interpolator;
  - `DUAL_MONO`.

The results are the C++'s to the bit. See "Verification" for what was compared and how.

## API

```rust
use lj_dsp::{EqSettings, Equalizer, EqControl, LoudnessMeter, frequency_response};

let mut eq = Equalizer::new(48_000, 2).unwrap();      // 1..=768000 Hz, 1..=32 channels
eq.set_settings(&EqSettings { enabled: true, levels: [0; 10], bass: 0, preamp: -600 });
eq.reset();                                           // as the app does after the first settings
let control: EqControl = eq.control();                // Send + Clone: settings from another thread
eq.process_f32(&mut interleaved);                     // in place, fixed delay = latency_frames()
let n = eq.render_s16_to_f32(&pcm16_in, &mut f32_out); // Media3 path: trims the priming delay
let m = eq.drain_f32(&mut f32_out[n * 2..]);          // end of stream: pending frames out

let mut meter = LoudnessMeter::new(44_100, 2).unwrap(); // 8..192 kHz, 1 or 2 channels
for chunk in pcm.chunks(4096 * 2) { if !meter.add(chunk) { /* corrupt: give up */ } }
let result = meter.finish();                          // Some(Loudness { lufs, true_peak_dbtp })
```

Each Rust call is the C function of the same name:

| C++ | Rust |
| --- | --- |
| `lj_eq_create` | `Equalizer::new` |
| `lj_eq_set_settings` | `set_settings(&EqSettings)` |
| `lj_eq_settle_preamp`, `lj_eq_snap_preamp` | `settle_preamp`, `snap_preamp` |
| `lj_eq_reset`, `lj_eq_fade_in`, `lj_eq_start_level` | `reset`, `fade_in`, `start_level` |
| `lj_eq_latency_frames`, `lj_eq_channel_count` | `latency_frames`, `channels` |
| `lj_eq_current_level`, `lj_eq_rising_level` | `current_level`, `rising_level` |
| `lj_eq_pending_raise_level`, `lj_eq_take_peak_level` | `pending_raise_level`, `take_peak_level` |
| `lj_eq_level_ahead`, `lj_eq_take_meter_gain` | `level_ahead`, `take_meter_gain` |
| `lj_eq_process_f32`, `lj_eq_process_planar` | `process_f32`, `process_planar` |
| `lj_eq_render_s16`, `lj_eq_render_s16_to_f32` | `render_s16`, `render_s16_to_f32` |
| `lj_eq_pending_frames`, `lj_eq_drain_s16`, `lj_eq_drain_f32` | `pending_frames`, `drain_s16`, `drain_f32` |
| `lj_eq_frequency_response` | `frequency_response` |
| `lj_loudness_create`, `lj_loudness_add`, `lj_loudness_finish` | `LoudnessMeter::new`, `add`, `finish` |

`destroy` is `Drop`. The units are the C++'s: band levels and pre-amp in millibels, bass 0..1000.

`EqControl` takes the any-thread and producer calls: settings, settle, snap and the meter gain. As
in the C++, the tone travels in a lock-free triple buffer and the level in atomics. Only the
settings producer locks a mutex, which the C++ leaves to the caller ("serialized producer"); the
render path takes no lock.

Where the C++ trusts its caller, the Rust is defensive and never panics:

- Slice lengths decide the frame count, and a trailing partial frame is left alone.
- An output too small for `render_*` makes it do nothing and return 0.
- `process_planar` needs at least `channels` planes.

`LoudnessMeter::add_all` splits any length into the app's 4096-frame chunks, with the same result.

## Behaviour notes for the playback port

- **Real time.** `process_*`, `render_*` and `drain_*` allocate nothing and take no lock. This is
  by construction: they use only preallocated buffers and stack arrays. No counting allocator was
  run, because that needs `unsafe`.
- **Denormals.** The C++ renders under FPU flush-to-zero (`ScopedDenormals`, lj_equalizer.cpp:27-36).
  Safe Rust cannot set FPCR/MXCSR, so the port flushes in software:
  - wherever an `f32` enters or leaves the `f64` processing (`src/ftz.rs`);
  - per operation inside a biquad, once its operands become tiny enough that a subnormal is
    possible (`Biquad::process`);
  - in the crossfade expression.

  Subnormal inputs read as zero, outputs are never subnormal, and the sign of zero follows the C++.
- **Bypass cost.** The C++ keeps its fixed delay in bypass, so it always runs every frame through
  the limiter's peak tracking. The Rust adds an *idle shortcut* that changes no output bit. It
  applies when there is no tone (or a flat one), the level is unity, no fade is running, the
  limiter has been at rest for a full window, and the samples are finite, normal or zero, and
  within [-1, 1]. In that case a frame only moves through the delay line, and the peak deque, the
  envelope and the sums are skipped. Any other frame takes the full path. The tests run both ways
  against the C++.
- The limiter's `-0.5 dBFS` ceiling applies only when there is a tone. A bypassed stream is
  limited at 0 dBFS (lj_equalizer.cpp:294).

## How the app uses the equalizer and the loudness meter

This was surveyed from the Kotlin and Obj-C++ callers. Paths are under `core/playback/src` unless
another root is given.

### Equalizer on Android

- It runs as a Media3 `BaseAudioProcessor`, `EqualizerAudioProcessor`
  (androidMain/.../EqualizerAudioProcessor.kt:40). It is the last stage, after the crossfade
  processor (:215-217).
- It is always in the chain, and offload/passthrough is disabled so edits always apply (:33-38,
  :195-203).
- Input is PCM16 only, 1..32 channels, up to 768 kHz (:79-83).
- Output is float through `processPcm16ToFloat` (:153). PCM16 output (`processPcm16`) is the
  fallback when the route does not allow float (:85).
- A new core is built in `onFlush` at the stream's rate and channel count (:107-108). On an
  automatic track change with the same format, the same core is kept and the old stream is drained
  (:97, :162-178).
- `update`, i.e. `set_settings`, runs on every block (:147) and is skipped when nothing changed
  (NativeEqualizer.android.kt:38).
- Ranges are enforced by `sanitized()` (commonMain/.../SoftwareEqualizer.kt:18-23, constants :66-72):
  - bands -1500..1500 mB at 31, 62, 125, 250, 500, 1k, 2k, 4k, 8k and 16k Hz;
  - bass 0..1000;
  - pre-amp -3000..0 mB. It is capped at 0 because "a boost would only feed the limiter (and
    contradict normalization)" (:70).

  The pre-amp applies with the tone off too, and it is stored per output route
  (Equalizer.kt:83-87).
- Presets (SoftwareEqualizer.kt:73-79), in mB, with 31 Hz first:

  | Preset | Band levels (mB) |
  | --- | --- |
  | Flat | 0 0 0 0 0 0 0 0 0 0 |
  | Bass | 700 600 450 250 0 0 0 0 0 0 |
  | Treble | 0 0 0 0 0 100 250 450 600 700 |
  | Vocal | -200 -150 0 200 400 500 400 200 0 -100 |
  | Electronic | 500 350 100 0 -150 100 300 450 500 350 |

  Choosing a preset sets `enabled = true` and `bass = 0`, and keeps the pre-amp (:25-28).
- The other entry points:
  - `startLevel`: a new core carries the level the old one reached (`rising_level` / `level`),
    so a 1 s rise is not restarted (EqualizerAudioProcessor.kt:101-107, :131-136).
  - `fadeIn`: after a seek or restart (:95, :109).
  - `settlePreamp`: when the level is lowered before anything has rendered
    (NativeEqualizer.android.kt:43, :52-68).
  - `levelAhead(2*frames)` before render, `takePeakLevel` after, and `takeGain` per block: these
    feed the level meter (EqualizerAudioProcessor.kt:150, :159, :177, :185-189). The UI shows the
    limiter's reduction as -20·log10(gain) (EqualizerMeter.kt:155).
  - `response`: the UI curve, 121 log-spaced points from 20 Hz to min(20 kHz, 0.49·fs), at the
    stream's rate or 48000 (EqualizerFrequencyResponse.kt:25-41).

### Equalizer on iOS

- It is an `AUAudioUnit` on non-interleaved Float32 using `lj_eq_process_planar`
  (core/audio-dsp/src/main/cpp/lj_equalizer_ios.mm:145).
- After the EQ it applies an extra output gain: √2 for mono files, else 1 (:146-150).
- Settings are cached under a mutex and pushed when a core exists (:155-169). The level carries
  into a new core through `rising_level` / `pending_raise_level` → `start_level` (:96-110).
- On a route change, `snapPreamp` is used while stopped; `settlePreamp` is used while running or
  when the level is lowered (IosAudioEngine.kt:929, :949, :982).

### Loudness

- The meter runs lazily at playback, on the current track and then the next one in the queue.
  There is no library-wide backfill (composeApp/.../LoudnessNormalization.kt:213-216, :253-281).
- PCM is fed in 4096-frame chunks of interleaved float at the native rate, with no downmix
  (IntegratedLoudness.kt:39; AndroidIntegratedLoudnessMeter.kt:136, :184-198). Mono is measured
  as `DUAL_MONO` (lj_loudness.cpp:32).
- A scan that is incomplete, longer than 6 h of audio, or longer than 120 s of wall time is
  refused (IntegratedLoudness.kt:40-61).
- The gain is computed by `normalizationVolume()` (IntegratedLoudness.kt:23-27):
  `gainDb = min(0, -14 - LUFS, -1 - truePeakDbtp)`, converted to linear and clamped to 0..1.
  - The target is **-14 LUFS**.
  - The source true peak is kept at or below -1 dBTP.
  - It never boosts, and there is no limit on the cut.
  - A result counts only for LUFS -100..10 and dBTP -160..40 (:18-19).
- The gain is applied in `CrossfadeAudioProcessor.trackGains` with a 400 ms ramp
  (PlaybackController.android.kt:514-519; Crossfade.kt:22, :109), and on iOS through the deck's
  `player.volume`. It never goes through the EQ pre-amp. ReplayGain tags are not used.
- Results are cached as text under the setting `track_loudness_v1`, one line per track:
  `r128-vN|id|identity|lufs*100|dBTP*100…`. The values are truncated to Int.
- The identity prefix is `loudness-r128-v1-libebur128-1.2.6-hist` (LoudnessNormalization.kt:94-109,
  :171, :187-199). Because this port's numbers are bit-identical, rows measured by the C++ remain
  valid. A deliberate change of algorithm should bump that prefix.

## Verification

### Reference driver

`tests/ref/lj_dsp_ref.cpp` is test-only and never linked into the crate. It drives the real C++
sources, compiled with the flags of `core/audio-dsp/src/main/cpp/CMakeLists.txt:10`:
`-O3 -ffp-contract=off -fno-fast-math`. Contraction is off and fast-math is off. Rust does not
contract either, and no `mul_add` is used.

The driver runs a command script, and `tests/reference.rs` compares the two outputs field by field
(f32, f64, i16, i32), bit for bit:

```sh
docker exec -u root ljdsp1 sh -c 'apt-get install -y clang g++'
sh desktop/crates/lj-dsp/tests/ref/build.sh /tmp/ref-clang clang   # or gcc
LJ_DSP_REF=/tmp/ref-clang/lj_dsp_ref LJ_DSP_CASES=10 \
  cargo test -p lj-dsp --release --test reference -- --ignored --nocapture
LJ_DSP_SLOW=1 ...        # the same with the idle shortcut off
LJ_DSP_SEED=640 ...      # one equalizer session, printing its script
/tmp/ref-clang/lj_dsp_ref bench; cargo run --release -p lj-dsp --example speed
```

The comparison tests are ignored unless asked for, and fail without `LJ_DSP_REF`.

### Unit tests

The unit tests in `src/tests.rs` and in each module need no files. They cover:

- every case from `lj_equalizer_test.cpp` and `lj_loudness_test.cpp`;
- coefficients against the RBJ closed forms and the BS.1770 tables;
- band responses measured with sines against the UI curve;
- impulse responses, crossfades, NaN/Inf/subnormal input, silence and tail flushing, extreme
  gains, and 1..32 channels;
- the EBU Tech 3341 cases 1-5 at 8-192 kHz;
- block-size invariance, inter-sample peaks, and that the idle shortcut changes nothing.

### Platform caveat

Rust's `f64::sin`/`pow`/`tan`/… and the C++'s `std::sin`/… call the same platform libm. The
comparison above ran on Linux arm64 with glibc, where the results are bit-identical. On another
platform, both sides use that platform's libm: Apple's on macOS, Bionic on Android. The C++ on
Android may therefore itself differ from this container's C++ in the last bits.

## Licences

The crate is Apache-2.0. Two modules are derived from MIT-licensed code, whose notices follow.

`src/biquad.rs` is derived from Signalsmith DSP 1.7.0 `filters.h`:

```
MIT License

Copyright (c) 2021 Geraint Luff / Signalsmith Audio Ltd.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

`src/ebur128.rs` is derived from libebur128 1.2.6 `ebur128.c`:

```
MIT License

Copyright (c) 2011 Jan Kokemüller

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```
