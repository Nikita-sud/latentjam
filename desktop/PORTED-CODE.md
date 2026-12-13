# Code in the desktop app that is ported from other projects

The crates below are Rust written for LatentJam (Apache-2.0), but parts of them are ports of other
projects' code. Each such module names its origin at the top; the licence texts that must travel
with the app are listed here. `THIRD-PARTY-LICENSES.md` covers the crates that are linked as they are.

| Crate | Ported from | Licence | Notice kept in |
| --- | --- | --- | --- |
| `lj-codec-alac` | Apple Lossless Audio Codec sources, © 2011 Apple Inc. | Apache-2.0 | crate README, module headers |
| `lj-codec-opus` | libopus 1.3.1, © Xiph.Org Foundation, Skype Limited, Octasic, Jean-Marc Valin, Timothy B. Terriberry, CSIRO, Gregory Maxwell, Mark Borgerding, Erik de Castro Lopo | BSD-3-Clause | `COPYING.libopus`, module headers |
| `lj-dsp` (filters) | Signalsmith Audio DSP library, © Geraint Luff / Signalsmith Audio Ltd. | MIT | crate README, module header |
| `lj-dsp` (loudness) | libebur128 1.2.6, © 2011 Jan Kokemüller | MIT | crate README, module header |
| `lj-map` | qdtsne and knncolle, © Aaron Lun | MIT | crate README, module headers |
| `lj-map` (`tsne/sptree.rs`, `tsne/status.rs`) | qdtsne `SPTree.hpp`, `Status.hpp`, © 2014 Laurens van der Maaten (Delft University of Technology) | BSD-4-Clause | crate README, module headers |
| `lj-map` (`nth_element.rs`) | libc++ 18, the LLVM Project | Apache-2.0 WITH LLVM-exception | module header |
| `lj-infer` (`ops/q4.rs`) | LatentJam's own `ljq4.cc` | Apache-2.0 | — |
| `lj-codec-aac`, `lj-tags` | LatentJam's own C++ and Kotlin | Apache-2.0 | — |

The BSD-4-Clause files carry an advertising clause: "This product includes software developed by the
Delft University of Technology." The phone apps ship the same code with the same notice
(`MAP-NATIVE-NOTICES.txt`).

The decoders for MPEG audio, Vorbis, FLAC, WAV and AIFF, the MP4 reader and the inference engine
are written from the format specifications and port no third-party code.
