# lj-codec-opus

Opus decoder for the LatentJam desktop app. It is a Rust port of the libopus reference decoder
(RFC 6716 with the RFC 8251 updates), plus an Ogg Opus reader (RFC 7845) written for this
crate. There is no C in the build, and it depends only on `std`, `lj-core` and `lj-codecs`. Its
own code has no `unsafe` (`#![deny(unsafe_code)]`); the one kind there is comes from the macro
`lj_codecs::widest!`, which calls loops compiled for AVX2 after asking the processor for it.

## Source of the port

- libopus **1.3.1**, https://downloads.xiph.org/releases/opus/opus-1.3.1.tar.gz
  sha256 `65b58e1e25b2a114157014736a3d9dfeaad8d41be1c8179866f144a2fb44ff9d`. This matches
  the published https://downloads.xiph.org/releases/opus/SHA256SUMS.txt. 1.3.1 already
  includes the RFC 8251 decoder changes.
- The licence is BSD 3-Clause. Its text is in `COPYING.libopus`. Each derived module names the
  libopus files it comes from and their copyright lines.
- The port follows the **float** build, without `FIXED_POINT`, `FLOAT_APPROX`, custom modes or
  DRED. SILK is integer code in libopus and stays integer here. CELT and the Opus layer are
  float code, and the port keeps the C order of operations. Rust never fuses `a*b+c` into an
  FMA, so the output is bit for bit equal to libopus built with `-ffp-contract=off` and
  without intrinsics (see "Bit-exactness").

What it does:

- Packet parsing for all 32 TOC configurations, frame-count codes 0 to 3, padding and
  self-delimited framing.
- SILK (NB/MB/WB, mono/stereo, 10/20/40/60 ms), hybrid, and CELT (2.5 to 20 ms, all
  bandwidths).
- Mode switching with redundancy frames and fades.
- The SILK resampler, so output at 48/24/16/12/8 kHz.
- Output gain, packet loss concealment (SILK, CELT, hybrid) and in-band FEC.
- Multistream, so Ogg mapping families 0, 1 (up to 8 channels) and 255.
- Decoder only: there is no encoder.

The Ogg layer (`src/ogg/`) is LatentJam's own code, built on `lj_codecs::ogg::PageReader`. It
was written from RFC 7845. libopusfile served only as a behaviour reference and as the test
oracle. No other Opus or Ogg decoder implementation was read.

## Output

`open(path)` / `OpusFactory` recognise a file by its content, never by its name. They give an
`lj_core::Decoder` with interleaved `f32` that is **always at 48 kHz**: Opus's natural rate,
and the app resamples at the output anyway. The output is not clipped.

- The channel order for families 0 and 1 is the usual interleave order (Vorbis order mapped
  for 3, 5, 6, 7 and 8 channels). Family 255 keeps the stream order.
- `duration_ms` is exact. It is computed from granule positions with pre-skip and end
  trimming applied.
- The OpusHead output gain (Q7.8 dB) is applied by the decoder, as RFC 7845 says.
- OpusTags is skipped.

These cases are handled:

- **Chained streams.** A link whose channel count differs from the first one is reported once
  as an error when playback reaches it.
- **Streams that start mid-way.** The first granule is non-zero.
- **Pages cut at the end.**
- **Lost pages.** The missing duration is concealed with PLC. Where the packet after the hole
  carries in-band FEC, its last packet's worth comes from that FEC, as `opus_demo` does. The
  timeline keeps its length. A hole longer than 10 s is treated as damage and resynchronised.

## Seeking

`seek(ms)` lands on exactly the requested 48 kHz sample, and the tests check this. Decoding
restarts at least 80 ms (3840 samples, RFC 7845 section 4.6) before the target and runs up to
it.

The output after a seek is **not guaranteed** to be bit-identical to a straight decode. The
decoder's state (CELT energy prediction, SILK and filter memories) is rebuilt from 80 ms of
history instead of the whole file. Targets within the first 80 ms of a link decode from the
link start, so those seeks are exact.

On the test corpus, 4,484 of 4,495 seeks were bit-identical to a straight decode. In the other
11, the difference over the first 100 ms after the target was at most 3.4e-3, and the SNR was
at least 46.1 dB. The test bound is 0.25.

## Tests

The crate's own tests do not need any external data:

- range decoder, packet parser, soft clip
- head parsing
- SILK and CELT unit tests
- random garbage packets through `OpusDecoder` and `MultistreamDecoder` at every rate

The tests that need more are ignored; run them with `-- --ignored` and the variable that names their
files. `desktop/tools/outside-file-tests.sh` makes the corpus and runs all of them that need no
reference decoder.

| Variable | What it enables |
|---|---|
| `LJ_OPUS_VECTORS=dir[:dir]` | `tests/vectors.rs`: decodes every official test vector at 48/24/16/12/8 kHz, mono and stereo, and checks the decoder's final range against the encoder's value stored in the `.bit` file on every packet. |
| `LJ_OPUS_FIXTURES=dir` | `tests/fixtures.rs`: the generated corpus (see below). Bit-exact against libopusfile over the reference decoder (only when the corpus was made with `LJ_OPUS_REF`); close to the libopus inside ffmpeg; lengths, durations against ffprobe, seeking, chains, lost pages (concealment bit-exact against the reference), thousands of damaged variants (`LJ_OPUS_DAMAGE_PER_FILE`, default 40 per file), and speed. |
| `LJ_SILK_TRACE_LIST`, `LJ_CELT_TRACE_LIST` | Layer-by-layer comparison against traces of the reference `silk_Decode` and `celt_decode_with_ec`, written by `tests/run-traces.sh`. |

Test tooling, which is not part of the build:

- `tests/make-fixtures.sh` builds the corpus with ffmpeg (libopus) and opusenc, used only as
  external programs. Its two small C reference programs link against the reference libopus.
- `tests/ref/build.sh` builds the reference decoder (libopus, and libopusfile over it) from source
  trees on the machine, on Linux and macOS; `LJ_OPUS_REF` names its folder.
- `tests/oggtool.py` rewrites Ogg pages: drop, cut, shift, gain, and `.bit` export.
- `tests/run-conformance.sh` runs the official conformance procedure and the bit-exact runs.
- `tests/run-traces.sh` runs the SILK and CELT layer traces.
- `examples/opus_demo.rs` is a decode-only clone of libopus's `opus_demo` (`-d`, `-f32`,
  `-inbandfec`, `-lossevery`, `-lossburst`, `-ranges`, `-gain`).

### Re-running everything

Run everything inside the Docker image `latentjam-desktop-check`. Downloads go to the
container's `/tmp`, never to the host, and nothing downloaded is committed.

```sh
docker run -d --name ljopus -v <repo>:/work -v lj-target:/work/target latentjam-desktop-check sleep infinity
docker exec -it ljopus bash
apt-get update && apt-get install -y ffmpeg opus-tools libopusfile-dev python3 gcc make autoconf automake libtool

# Sources and vectors (checksums above and below)
mkdir -p /tmp/ref && cd /tmp/ref
curl -LO https://downloads.xiph.org/releases/opus/opus-1.3.1.tar.gz
echo "65b58e1e25b2a114157014736a3d9dfeaad8d41be1c8179866f144a2fb44ff9d  opus-1.3.1.tar.gz" | sha256sum -c
curl -LO https://opus-codec.org/static/testvectors/opus_testvectors.tar.gz
curl -LO https://opus-codec.org/static/testvectors/opus_testvectors-rfc8251.tar.gz
sha256sum opus_testvectors*.tar.gz
#   94ac78ca4f74c4e43bc9fe4ec1ad0aa36f38ab90f45b0727c40dd1e96096e767  opus_testvectors.tar.gz
#   6b26a22f9ba87b2b836906a9bb7afec5f8e54d49553b1200382520ee6fedfa55  opus_testvectors-rfc8251.tar.gz
tar xzf opus_testvectors.tar.gz                                    # -> opus_testvectors/
mkdir v8251 && tar xzf opus_testvectors-rfc8251.tar.gz -C v8251    # -> v8251/opus_newvectors/

# Reference builds (untar twice: a cp -r loses the mtimes and autotools then re-runs aclocal)
mkdir a b && tar xzf opus-1.3.1.tar.gz -C a && tar xzf opus-1.3.1.tar.gz -C b
mv a/opus-1.3.1 ref-nofma && mv b/opus-1.3.1 ref-default
(cd ref-nofma && ./configure --disable-doc --disable-intrinsics CFLAGS="-O2 -ffp-contract=off" && make -j && make opus_demo opus_compare)
(cd ref-default && ./configure --disable-doc && make -j && make opus_demo opus_compare)
gcc -O2 -o /tmp/ref/opus_compare ref-default/src/opus_compare.c -lm

# Workspace (if the whole workspace does not load, a mirror with lj-core, lj-codecs and
# this crate works the same)
cd /work/desktop && export CARGO_TARGET_DIR=/work/target/opus
cargo build --release -p lj-codec-opus --example opus_demo
cp $CARGO_TARGET_DIR/release/examples/opus_demo /tmp/rust_opus_demo

# Corpus (about 160 files, 220 MB, 15 s)
LJ_OPUS_FIXTURES=/tmp/ljopus LJ_OPUS_REF=/tmp/ref/ref-nofma bash crates/lj-codec-opus/tests/make-fixtures.sh
# A refdemo linked against the default-flags build, for the FMA comparison
gcc -O2 -I/tmp/ref/ref-default/include -o /tmp/refdemo_default /tmp/ljopus/.tools/refdemo.c /tmp/ref/ref-default/.libs/libopus.a -lm

# Conformance + bit-exactness (2-3 min on 16 cores)
DEMO=/tmp/rust_opus_demo LJ_OPUS_REF=/tmp/ref/ref-nofma LJ_OPUS_REF_DEFAULT=/tmp/ref/ref-default \
REFDEMO_DEFAULT=/tmp/refdemo_default OPUS_COMPARE=/tmp/ref/opus_compare \
LJ_OPUS_VECTORS=/tmp/ref/v8251/opus_newvectors:/tmp/ref/opus_testvectors LJ_OPUS_FIXTURES=/tmp/ljopus \
  bash crates/lj-codec-opus/tests/run-conformance.sh /tmp/confout

# SILK / CELT layer traces
LJ_OPUS_REF=/tmp/ref/ref-nofma CRATE=/work/desktop/crates/lj-codec-opus \
  bash crates/lj-codec-opus/tests/run-traces.sh /tmp/trw /tmp/ref/v8251/opus_newvectors/*.bit /tmp/ljopus/*.opus.bit

# Rust tests, release and debug
export LJ_OPUS_VECTORS=/tmp/ref/v8251/opus_newvectors:/tmp/ref/opus_testvectors LJ_OPUS_FIXTURES=/tmp/ljopus
cargo test --release -p lj-codec-opus -- --include-ignored --skip matches_reference_traces
cargo test -p lj-codec-opus -- --include-ignored --skip matches_reference_traces
cargo test --release -p lj-codec-opus --test fixtures -- --ignored --nocapture speed
cargo clippy -p lj-codec-opus --all-targets -- -D warnings && cargo fmt -p lj-codec-opus -- --check
```

## Bit-exactness

Against libopus 1.3.1 built with `--disable-intrinsics CFLAGS="-O2 -ffp-contract=off"`, the
output is identical byte for byte, in both s16 and f32. This holds with packet loss, FEC and
gain, at every rate, mono and stereo, and for both the official vectors and the corpus.
`run-conformance.sh` measures this.

Against libopus's default build (aarch64 gcc 13 with `-O2`, `-ffp-contract=fast` and NEON
intrinsics; `FLOAT_APPROX` is off), the CELT float maths differs by FMA rounding:

- Without loss, samples differ by at most about 3e-7 on the vectors and 1.6e-4 on the corpus.
- With loss, concealment diverges further. The CELT pitch search picks a different lag from
  slightly different correlations. This is still an equally valid concealment.

The official conformance test passes either way, with the same quality figures to within
0.1.

`celt_exp2` uses `(float)exp(double)`, as libopus does with libm. Rust's `f64::exp` calls the
platform libm, which is glibc in the test container, so it is the same function as the
reference's. That glibc result differs from correct rounding on 2 of the 2.2 billion inputs
`celt_exp2` can see. Another platform's libm (for example macOS) could round those few inputs
the other way, which would make tiny differences there. This was not measured on macOS.

## Wanted additions to lj-codecs

`src/ogg/oggin.rs` is a copy of `lj-codec-vorbis/src/oggin.rs`, kept because this crate may
depend only on lj-core and lj-codecs. `lj_codecs::ogg::PacketReader` stops at the first link
and does not say which packet ended an end-of-stream page. If lj-codecs offered a packet reader
that follows chained links and reports EOS, gaps and the page offset of each packet, both
crates could drop their copies.
