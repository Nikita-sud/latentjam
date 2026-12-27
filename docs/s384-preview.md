# LatentJam 0.10.2 preview

This preview uses the 2,994,310-byte S384-C encoder. Starting from step 62,500, the student
matched its frozen FP32 outputs through 6,000 updates with quantized projection weights and
2,000 more with quantized activations and INT8 weights in the remaining convolutions. The
export uses 45 Q4 projections with 32 weights per block and 97 activation ranges.

The 27-score FP32 head retains the weights fitted on the earlier S384-C B32 export.
Audio and text each have 384 components. The app scores them in separate spaces.

## Installation and data

Build a separate ARM64 Android installation with the repository's local signing configuration.

```sh
./gradlew :androidApp:assembleRelease :core:smart:assembleAndroidDeviceTest \
  -Platentjam.preview=true -Platentjam.stockOrt=true
```

Choose the ARM64 release split from `androidApp/build/outputs/apk/release`. Building with an
injected IDE ABI can set `android:testOnly` and prevent normal installation. Verify the final manifest.

The preview ID is `io.github.nikitasud.latentjam.kmp.preview`. It has its own settings, index and
history. The usual IDs stay unchanged for builds without the preview flag. With the preview installed,
pass `-e preview true` to Android instrumentation to select its assets explicitly. For the iOS Simulator,
override `PRODUCT_BUNDLE_IDENTIFIER=io.github.nikitasud.latentjam.kmp.preview` in the local Xcode build.

The stock ONNX runtime is used for this preview. The reduced ARM64 build for 0.9.9 is pinned to the
previous graphs. Follow the [runtime procedure](../tools/runtime/README.md) before building a reduced
distribution. Test the exact APK on representative phones before promoting the models.

## Starting a SMART queue

In 0.10.2 the initial Engine B plan scores the same eligible pool using a separate comparison
for each available space. Audio similarity comes from the existing reference ranking. The
track-only text, credit-inclusive text and artist descriptor use their own centering and scale.
When the candidate meets the reference sound floor, the artist-free tags receive more of the
semantic weight because the theme already uses the artist descriptor. A bounded extra term
combines the standardized sound score and the text scores. Strong audio can contribute even
when the text scores are near their pool means.

The extra term requires enough valid text comparisons. Missing credits and untagged seed
tracks keep the fallback. Active marked groups take precedence. The reference and its small
credit-similarity cache change together when the walk moves to a different neighbourhood.
The first plan may change which tracks are selected. Top-ups retain the earlier scoring rule
even on a cold walk cache. Version 0.10.1 audio and metadata indexes remain valid.

On a fresh SMART playback request with Engine B active, the first and last picks in the
opening window stay in place. The smoothing pass can swap neighbours only when it reduces
transition cost and leaves both within one position of the planner's original rank.
This preserves the initial mix of audio, text and personal evidence. The rule does not
apply to top-ups, manual queue generation, or plans touching a marked playlist. An empty
walk cache alone does not imply fresh playback. Later plans still use the actual played order.

## Upgrade behavior

- An in-place upgrade builds a new audio index keyed by `s384-c62500-qat-b32-v2`.
  Both the A0 index and the first preview's `s384-c62500-b32-v1` index stay available for
  rollback until the user explicitly resets analysis. The two preview indexes have equal width
  but different vectors. A half-precision audio row occupies 768 bytes plus identity and storage overhead.
- The semantic head has its own version. Changing it invalidates cached energy scores independently of
  the encoder. The text model version stays unchanged. Explicit placeholder credits
  and genres are skipped during indexing. The two text indexes refresh only affected inputs.
- Map memory estimates use the selected vector width, including both blocks for fused rows.
- The local search fallback handles keyboard layout, edit errors and a limited set of English and
  Russian search phrases. It keeps the original query intact. A spelling tie suppresses recovery.
  Lookup of a common MusicBrainz alias is shared within one search.
- LJX4 stores the same ordered artist IDs as the previous alias file. See
  [the packer](../tools/research/pack_aliases_ljx4.py) and the exhaustive mapped-asset test.

For source attribution, training scope and caveats see [model notices](../androidApp/src/main/assets/ml/LICENSE-MODEL.txt)
and [recording credits](../androidApp/src/main/assets/ml/training-credits.tsv).
