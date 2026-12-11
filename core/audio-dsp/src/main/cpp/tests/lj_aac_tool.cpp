/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Host tool for the AAC decoder: decodes an ADTS file to interleaved 32-bit float PCM, so that tools/aac/compare.py
// can hold it against ffmpeg's decode of the same file.
//   lj_aac_tool in.aac out.f32 [audio-specific-config-hex]
// Prints "rate channels frames errors".
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#include "../aac/lj_aac.h"

int main(int argc, char **argv) {
    if (argc < 3) { std::fprintf(stderr, "usage: lj_aac_tool in.aac out.f32 [asc-hex]\n"); return 2; }
    std::FILE *in = std::fopen(argv[1], "rb");
    if (!in) { std::perror(argv[1]); return 2; }
    std::vector<uint8_t> data;
    uint8_t chunk[65536];
    size_t got;
    while ((got = std::fread(chunk, 1, sizeof(chunk), in)) > 0) data.insert(data.end(), chunk, chunk + got);
    std::fclose(in);
    std::FILE *out = std::fopen(argv[2], "wb");
    if (!out) { std::perror(argv[2]); return 2; }

    ljaac::Decoder decoder;
    bool configured = false;
    if (argc > 3) {
        std::vector<uint8_t> asc;
        for (size_t i = 0; i + 1 < std::strlen(argv[3]); i += 2) {
            char byte[3] = {argv[3][i], argv[3][i + 1], 0};
            asc.push_back(static_cast<uint8_t>(std::strtol(byte, nullptr, 16)));
        }
        if (!decoder.configure(asc.data(), asc.size())) { std::fprintf(stderr, "configuration refused\n"); return 3; }
        configured = true;
    }
    std::vector<float> pcm(2048 * 2);
    long frames = 0, errors = 0;
    size_t at = 0;
    while (at + 7 <= data.size()) {
        const uint8_t *h = data.data() + at;
        if (h[0] != 0xff || (h[1] & 0xf0) != 0xf0) { ++at; continue; }
        const int protectionAbsent = h[1] & 1;
        const int profile = (h[2] >> 6) & 3, rateIndex = (h[2] >> 2) & 15;
        const int channelConfiguration = ((h[2] & 1) << 2) | ((h[3] >> 6) & 3);
        const size_t length = (static_cast<size_t>(h[3] & 3) << 11) | (static_cast<size_t>(h[4]) << 3) | (h[5] >> 5);
        const size_t header = protectionAbsent ? 7 : 9;
        if (length < header || at + length > data.size()) break;
        if (!configured) {
            const int objectType = profile + 1;
            const uint8_t asc[2] = {static_cast<uint8_t>((objectType << 3) | (rateIndex >> 1)),
                static_cast<uint8_t>(((rateIndex & 1) << 7) | (channelConfiguration << 3))};
            if (!decoder.configure(asc, 2)) { std::fprintf(stderr, "configuration refused\n"); return 3; }
            configured = true;
        }
        const int samples = decoder.decode(h + header, length - header, pcm.data());
        if (samples < 0) ++errors;
        std::fwrite(pcm.data(), sizeof(float), static_cast<size_t>(decoder.frameSamples()) * decoder.channels(), out);
        ++frames;
        at += length;
    }
    std::fclose(out);
    std::printf("%d %d %ld %ld\n", decoder.sampleRate(), decoder.channels(), frames, errors);
    return 0;
}
