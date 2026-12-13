// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Test-only reference: runs Apple's ALAC decoder (the repository's vendored copy,
// core/audio-dsp/src/main/cpp/vendor/alac, Apache-2.0) over packets written by lj-codec-alac's
// test encoder, so the Rust decoder can be compared with Apple's on bitstream features no
// packaged encoder writes. Built by build.sh; used by the unit test
// `apple_reference_agrees` when LJ_ALAC_APPLE_REF names the binary.
//
// Usage: alac_ref COOKIE PACKETS OUT
//   PACKETS: repeated [u32 little-endian size][packet bytes]
//   OUT: per packet [u32 little-endian frames] then the PCM Apple's decoder writes
//        (16-bit: int16; 20/24-bit: 3 bytes; 32-bit: int32; little-endian, interleaved,
//        bitstream channel order). A packet Apple rejects gives frames 0xFFFFFFFF.

#include "ALACDecoder.h"
#include "ALACBitUtilities.h"

#include <cstdint>
#include <cstdio>
#include <vector>

static std::vector<uint8_t> slurp(const char *path) {
    std::vector<uint8_t> v;
    FILE *f = fopen(path, "rb");
    if (!f) return v;
    uint8_t buf[65536];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, f)) > 0) v.insert(v.end(), buf, buf + n);
    fclose(f);
    return v;
}

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    std::vector<uint8_t> cookie = slurp(argv[1]);
    std::vector<uint8_t> packets = slurp(argv[2]);
    cookie.resize(cookie.size() < 64 ? 64 : cookie.size(), 0);
    ALACDecoder dec;
    if (dec.Init(cookie.data(), (uint32_t)cookie.size()) != 0) return 3;
    const ALACSpecificConfig &c = dec.mConfig;
    uint32_t bps = c.bitDepth == 16 ? 2 : c.bitDepth == 32 ? 4 : 3;
    FILE *out = fopen(argv[3], "wb");
    if (!out) return 4;
    size_t at = 0;
    std::vector<uint8_t> pcm((size_t)c.frameLength * c.numChannels * bps);
    while (at + 4 <= packets.size()) {
        uint32_t size = packets[at] | packets[at + 1] << 8 | packets[at + 2] << 16 | (uint32_t)packets[at + 3] << 24;
        at += 4;
        if (at + size > packets.size()) return 5;
        // Zero slack behind the packet, as the app's JNI wrapper gives it.
        std::vector<uint8_t> in(packets.begin() + at, packets.begin() + at + size);
        in.resize((size_t)size * 2 + (size_t)c.frameLength * c.numChannels * 4 + 1024, 0);
        at += size;
        BitBuffer bits;
        BitBufferInit(&bits, in.data(), size);
        uint32_t frames = 0;
        std::fill(pcm.begin(), pcm.end(), 0);
        int32_t st = dec.Decode(&bits, pcm.data(), c.frameLength, c.numChannels, &frames);
        uint32_t f = st == 0 ? frames : 0xFFFFFFFFu;
        uint8_t h[4] = {(uint8_t)f, (uint8_t)(f >> 8), (uint8_t)(f >> 16), (uint8_t)(f >> 24)};
        fwrite(h, 1, 4, out);
        if (st == 0) fwrite(pcm.data(), 1, (size_t)frames * c.numChannels * bps, out);
    }
    fclose(out);
    return 0;
}
