// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// The reference program of the Rust port: the phone app's C++ AAC decoder (lj_aac.h and its three
// .cpp files, copied next to this file by tests/ref/build.sh, never linked into the crate) run over a
// packet file the Rust tests write.
//   lj_aac_ref in.ljap out.f32
// in.ljap: "LJAP", u32 LE length of the AudioSpecificConfig, its bytes, then records of a u32 LE
// length and that many bytes of one access unit; the length 0xFFFFFFFF stands for reset() instead.
// out.f32: for every access unit, frameSamples() * channels() interleaved little-endian floats, as
// decode() leaves them (silence for a damaged one), exactly like the phone's lj_aac_tool.
// Prints "rate channels frames errors".
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <vector>

#include "lj_aac.h"

static bool readU32(std::FILE *f, uint32_t *v) {
    uint8_t b[4];
    if (std::fread(b, 1, 4, f) != 4) return false;
    *v = b[0] | (b[1] << 8) | (b[2] << 16) | (static_cast<uint32_t>(b[3]) << 24);
    return true;
}

int main(int argc, char **argv) {
    if (argc < 3) { std::fprintf(stderr, "usage: lj_aac_ref in.ljap out.f32\n"); return 2; }
    std::FILE *in = std::fopen(argv[1], "rb");
    if (!in) { std::perror(argv[1]); return 2; }
    char magic[4];
    uint32_t ascLength;
    if (std::fread(magic, 1, 4, in) != 4 || std::memcmp(magic, "LJAP", 4) != 0 || !readU32(in, &ascLength) ||
        ascLength > 4096) {
        std::fprintf(stderr, "not a packet file\n");
        return 2;
    }
    std::vector<uint8_t> asc(ascLength);
    if (std::fread(asc.data(), 1, ascLength, in) != ascLength) { std::fprintf(stderr, "cut off\n"); return 2; }
    ljaac::Decoder decoder;
    if (!decoder.configure(asc.data(), asc.size())) { std::fprintf(stderr, "configuration refused\n"); return 3; }
    std::FILE *out = std::fopen(argv[2], "wb");
    if (!out) { std::perror(argv[2]); return 2; }
    std::vector<float> pcm(2048 * 2);
    std::vector<uint8_t> packet;
    long frames = 0, errors = 0;
    uint32_t length;
    while (readU32(in, &length)) {
        if (length == 0xFFFFFFFFu) { decoder.reset(); continue; }
        packet.resize(length);
        if (length && std::fread(packet.data(), 1, length, in) != length) { std::fprintf(stderr, "cut off\n"); return 2; }
        const int samples = decoder.decode(packet.data(), packet.size(), pcm.data());
        if (samples < 0) ++errors;
        std::fwrite(pcm.data(), sizeof(float), static_cast<size_t>(decoder.frameSamples()) * decoder.channels(), out);
        ++frames;
    }
    std::fclose(in);
    std::fclose(out);
    std::printf("%d %d %ld %ld\n", decoder.sampleRate(), decoder.channels(), frames, errors);
    return 0;
}
