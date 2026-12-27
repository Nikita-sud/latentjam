# The S384 sound model (since 1.0.0)

The app uses the 2,994,310-byte S384-C encoder. Starting from step 62,500, the student
matched its frozen FP32 outputs through 6,000 updates with quantized projection weights and
2,000 more with quantized activations and INT8 weights in the remaining convolutions. The
export uses 45 Q4 projections with 32 weights per block and 97 activation ranges.

The 27-score FP32 head retains the weights fitted on the earlier S384-C B32 export.
Audio and text each have 384 components. The app scores them in separate spaces.

## A separate test installation

`-Platentjam.preview=true` builds the app as `io.github.nikitasud.latentjam.kmp.preview`, with its own settings, index
and history beside the installed one. The usual IDs stay for builds without the flag. With it installed, pass
`-e preview true` to Android instrumentation to select its assets. For the iOS Simulator, override
`PRODUCT_BUNDLE_IDENTIFIER=io.github.nikitasud.latentjam.kmp.preview` in the local Xcode build. A build with an injected
IDE ABI can set `android:testOnly` and prevent normal installation: verify the final manifest.

The reduced ARM64 runtime runs these graphs too: see the [runtime procedure](../tools/runtime/README.md).

## Starting a SMART queue

The initial Engine B plan scores the same eligible pool using a separate comparison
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
even on a cold walk cache.

On a fresh SMART playback request with Engine B active, the first and last picks in the
opening window stay in place. A first smoothing pass can swap neighbours only when it reduces
transition cost and leaves both within one position of the planner's original rank. In a window
of eight or more, a second pass can reorder places 6 to 10 among themselves.
This preserves the initial mix of audio, text and personal evidence. The rule does not
apply to top-ups, manual queue generation, or plans touching a marked playlist. An empty
walk cache alone does not imply fresh playback. Later plans still use the actual played order.

## Upgrade behavior

- An upgrade analyses the library again into a new audio index keyed by `s384-c62500-qat-b32-v2`. The index and the energy
  scores of the earlier models are deleted when the first part of the new one has been saved, so an older version of the
  app analyses everything once more. A half-precision audio row occupies 768 bytes plus identity and storage overhead.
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
