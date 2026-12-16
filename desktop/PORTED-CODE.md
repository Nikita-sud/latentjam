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
| `lj-smart` (`kt/fdlibm.rs`: `pow`, `expm1`, `tanh`) | fdlibm's C sources as in FreeBSD's msun: `e_pow.c` © 2004, `s_expm1.c` and `s_tanh.c` © 1993 Sun Microsystems, Inc. | fdlibm's notice (free use, notice preserved) | module header |
| `lj-map` (`kt/fdlibm.rs`: `exp`, `log`; `lj-smart` re-exports `log`) | fdlibm's C sources as in FreeBSD's msun: `e_exp.c` © 2004, `e_log.c` © 1993 Sun Microsystems, Inc. | fdlibm's notice (free use, notice preserved) | module header |
| `lj-infer` (`ops/mathfn.rs`: `erf`, `logistic`, softmax exponential) | ONNX Runtime's MLAS kernels, © Microsoft Corporation | MIT | module header |
| `lj-infer` (`ops/mathfn.rs`: `log`, `log_slice`) | range reduction from Julien Pommier's `sse_mathfun.h` (`log_ps`), © 2007 Julien Pommier; the rational approximation and its constants are our own (see below) | zlib | module header |
| `lj-codec-aac`, `lj-tags` | LatentJam's own C++ and Kotlin | Apache-2.0 | — |

The BSD-4-Clause files carry an advertising clause: "This product includes software developed by the
Delft University of Technology." The phone apps ship the same code with the same notice
(`MAP-NATIVE-NOTICES.txt`).

The fdlibm functions are written from fdlibm's C sources, not from the JDK's Java port of them
(`java.lang.FdLibm`, GPL-2.0 with the Classpath exception); a JDK is only run, to record the values
the tests compare with. Its notice reads: "Permission to use, copy, modify, and distribute this
software is freely granted, provided that this notice is preserved."

`lj-infer`'s `log` gives the bits ONNX Runtime 1.26 gives, but is not a port of the runtime's code (which
comes from Eigen, MPL-2.0; the earlier port of it was removed). It was written from Pommier's zlib-licensed
`sse_mathfun.h` (the range reduction to [sqrt(1/2), sqrt(2)) and the `SQRTHF` constant), the textbook
Padé [3/3] form of log(1 + t), and measurements: three coefficients were fitted by least squares to the
removed implementation's outputs, run as a black box, and then searched over neighbouring f32 values until
the results agreed on all 2^32 inputs. The zlib notice is kept in the module header.

The decoders for MPEG audio, Vorbis, FLAC, WAV and AIFF, the MP4 reader and the inference engine
are written from the format specifications and port no third-party code, apart from the inference
engine's maths functions above.
