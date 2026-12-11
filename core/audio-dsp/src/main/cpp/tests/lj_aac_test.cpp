/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Tests of the AAC decoder that need no audio file: frames written bit by bit for the tools real encoders seldom
// use, the configurations it must refuse, and damaged input. Whole files are held against ffmpeg's decode by
// tools/aac/compare.py and by the Android tests of core/playback.
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>

#include "../aac/lj_aac.h"

namespace {

int failures = 0;
#define CHECK(condition, ...) \
    do { if (!(condition)) { ++failures; std::printf("FAILED %s:%d: ", __FILE__, __LINE__); std::printf(__VA_ARGS__); std::printf("\n"); } } while (0)

struct BitWriter {
    std::vector<uint8_t> bytes;
    int used = 0;
    void put(uint32_t value, int count) {
        for (int i = count - 1; i >= 0; --i) {
            if (used % 8 == 0) bytes.push_back(0);
            if ((value >> i) & 1u) bytes.back() |= static_cast<uint8_t>(0x80 >> (used % 8));
            ++used;
        }
    }
};

const uint8_t kMono44[2] = {0x12, 0x08};    // AAC-LC, 44.1 kHz, one channel
const uint8_t kStereo44[2] = {0x12, 0x10};  // AAC-LC, 44.1 kHz, two channels

/** A long-window channel whose first [bands] scalefactor bands are all noise of one level. */
void noiseChannel(BitWriter &w, int globalGain, int noiseStart, int bands, bool withIcsInfo) {
    w.put(static_cast<uint32_t>(globalGain), 8);
    if (withIcsInfo) { w.put(0, 1); w.put(0, 2); w.put(0, 1); w.put(static_cast<uint32_t>(bands), 6); w.put(0, 1); }
    w.put(13, 4); w.put(static_cast<uint32_t>(bands), 5);  // one section, the noise codebook
    w.put(static_cast<uint32_t>(noiseStart), 9);           // the first noise level, 9 bits
    for (int i = 1; i < bands; ++i) w.put(0, 1);           // the same level again: the code of delta 0 is "0"
    w.put(0, 1); w.put(0, 1); w.put(0, 1);                 // no pulses, no noise shaping, no gain control
}

double rms(const float *samples, int count, int stride = 1, int offset = 0) {
    double sum = 0;
    for (int i = 0; i < count; ++i) sum += static_cast<double>(samples[i * stride + offset]) * samples[i * stride + offset];
    return std::sqrt(sum / count);
}

/** Decodes [frame] several times over and returns the level of the last, settled, frame. */
double settledLevel(const uint8_t *config, const std::vector<uint8_t> &frame, int channels, int channel) {
    ljaac::Decoder decoder;
    CHECK(decoder.configure(config, 2), "configuration refused");
    std::vector<float> pcm(2048 * 2);
    int samples = 0;
    for (int i = 0; i < 6; ++i) samples = decoder.decode(frame.data(), frame.size(), pcm.data());
    CHECK(samples == 1024, "decode returned %d", samples);
    return rms(pcm.data(), 1024, channels, channel);
}

void noiseSubstitutionFollowsItsLevel() {
    double level[2];
    for (int step = 0; step < 2; ++step) {
        BitWriter w;
        w.put(0, 3); w.put(0, 4);                       // single channel element
        noiseChannel(w, 120, 256 + 8 * step, 30, true); // noise level 30, then 38
        w.put(7, 3);
        level[step] = settledLevel(kMono44, w.bytes, 1, 0);
    }
    CHECK(level[0] > 1e-6 && level[0] < 1.0, "noise level %g", level[0]);
    // Eight steps of the level are 2^(8/4) in amplitude.
    CHECK(std::fabs(level[1] / level[0] - 4.0) < 0.2, "ratio %g", level[1] / level[0]);
}

void intensityStereoCopiesTheLeftChannelScaled() {
    // Left: noise. Right: every band intensity-coded with position 0 (the same level), then position 4 (half).
    double ratio[2];
    for (int step = 0; step < 2; ++step) {
        BitWriter w;
        w.put(1, 3); w.put(0, 4);       // channel pair element
        w.put(1, 1);                    // common window
        w.put(0, 1); w.put(0, 2); w.put(0, 1); w.put(30, 6); w.put(0, 1);
        w.put(0, 2);                    // no mid/side
        noiseChannel(w, 120, 256 + 30, 30, false);
        w.put(120, 8);
        w.put(15, 4); w.put(30, 5);     // one section, the in-phase intensity codebook
        // Positions are coded as differences. Position 4 is reached by four steps of +1 over the first bands:
        // "1010" is the codeword of +1, "0" of no change.
        for (int i = 0; i < 30; ++i) {
            if (step == 1 && i < 4) w.put(10, 4); else w.put(0, 1);
        }
        w.put(0, 1); w.put(0, 1); w.put(0, 1);
        w.put(7, 3);
        ljaac::Decoder decoder;
        CHECK(decoder.configure(kStereo44, 2), "configuration refused");
        std::vector<float> pcm(2048 * 2);
        int samples = 0;
        for (int i = 0; i < 6; ++i) samples = decoder.decode(w.bytes.data(), w.bytes.size(), pcm.data());
        CHECK(samples == 1024, "decode returned %d", samples);
        if (step == 0) {
            double difference = 0;
            for (int i = 0; i < 1024; ++i) difference += std::fabs(pcm[2 * i] - pcm[2 * i + 1]);
            CHECK(difference < 1e-4, "position 0 is not a copy: %g", difference);
        }
        ratio[step] = rms(pcm.data(), 1024, 2, 1) / rms(pcm.data(), 1024, 2, 0);
    }
    CHECK(std::fabs(ratio[0] - 1.0) < 1e-3, "ratio %g", ratio[0]);
    // Bands 0..3 step down to position 4, every band after them has it: 0.5^(4/4) of the left channel there.
    CHECK(ratio[1] > 0.45 && ratio[1] < 0.75, "ratio %g", ratio[1]);
}

void aFrameThatOverflowsIsSilenceAndLeavesNothingBehind() {
    // Valid syntax, impossible sound: the largest scalefactor, the largest coefficients and a noise shaping filter
    // of order 12 at its limit. The samples overflow; they must not reach the output or stay in any filter.
    BitWriter w;
    w.put(0, 3); w.put(0, 4);
    w.put(255, 8);
    w.put(0, 1); w.put(0, 2); w.put(0, 1); w.put(30, 6); w.put(0, 1);
    w.put(11, 4); w.put(30, 5);
    for (int i = 0; i < 30; ++i) w.put(0, 1);
    w.put(0, 1);                                            // no pulses
    w.put(1, 1);                                            // noise shaping:
    w.put(1, 2); w.put(1, 1); w.put(30, 6); w.put(12, 5);   // one filter, 4-bit coefficients, 30 bands, order 12
    w.put(0, 1); w.put(0, 1);
    for (int i = 0; i < 12; ++i) w.put(8, 4);               // every coefficient -8
    w.put(0, 1);                                            // no gain control
    for (int pair = 0; pair < 352 / 2; ++pair) {            // bands 0..29 at 44.1 kHz hold 352 coefficients
        w.put(4, 5);                                        // codebook 11: the pair (16, 16), both escapes
        w.put(0, 2);                                        // both positive
        for (int i = 0; i < 2; ++i) { w.put(0x1fe, 9); w.put(4095, 12); }  // escape: 2^12 + 4095 = 8191
    }
    w.put(7, 3);
    // A quiet noise frame before and after.
    BitWriter quiet;
    quiet.put(0, 3); quiet.put(0, 4);
    noiseChannel(quiet, 120, 256 + 30, 30, true);
    quiet.put(7, 3);
    for (const uint8_t *config : {kMono44}) {
        ljaac::Decoder decoder;
        CHECK(decoder.configure(config, 2), "configuration refused");
        std::vector<float> pcm(2048 * 2);
        for (int i = 0; i < 4; ++i) decoder.decode(quiet.bytes.data(), quiet.bytes.size(), pcm.data());
        const double before = rms(pcm.data(), 1024);
        const int hot = decoder.decode(w.bytes.data(), w.bytes.size(), pcm.data());
        CHECK(hot < 0, "the overflowing frame was accepted: %d", hot);
        for (int i = 0; i < 1024; ++i) if (pcm[i] != 0.0f) { CHECK(false, "the overflowing frame is not silence"); break; }
        for (int i = 0; i < 4; ++i) decoder.decode(quiet.bytes.data(), quiet.bytes.size(), pcm.data());
        const double after = rms(pcm.data(), 1024);
        CHECK(std::isfinite(after) && std::fabs(after / before - 1.0) < 0.2, "level before %g, after %g", before, after);
    }
}

void streamsOutsideTheDecoderAreRefused() {
    ljaac::Decoder decoder;
    const uint8_t surround[2] = {0x12, 0x30}, main[2] = {0x0a, 0x10}, short960[2] = {0x12, 0x14}, noRate[2] = {0x16, 0x90};
    CHECK(decoder.configure(kMono44, 2) && decoder.channels() == 1 && decoder.sampleRate() == 44100, "mono");
    CHECK(decoder.configure(kStereo44, 2) && decoder.channels() == 2 && decoder.frameSamples() == 1024, "stereo");
    CHECK(!decoder.configure(surround, 2), "5.1");
    CHECK(!decoder.configure(main, 2), "AAC Main");
    CHECK(!decoder.configure(short960, 2), "960-sample frames");
    CHECK(!decoder.configure(noRate, 2), "reserved sample rate");
    CHECK(!decoder.configure(kMono44, 0) && !decoder.configure(kMono44, 1), "truncated");
    std::vector<float> pcm(2048 * 2);
    CHECK(decoder.decode(kMono44, 2, pcm.data()) < 0, "decode without a configuration");
}

void damagedInputIsSilenceNotACrash() {
    // Deterministic noise: every kind of garbage, in every configuration, with resets in between.
    uint32_t seed = 47;
    auto next = [&seed]() { seed = seed * 1664525u + 1013904223u; return seed >> 8; };
    const uint8_t configs[][2] = {{0x12, 0x08}, {0x12, 0x10}, {0x13, 0x10}, {0x11, 0x90}, {0x15, 0x88}, {0x14, 0x08}};
    std::vector<float> pcm(2048 * 2);
    std::vector<uint8_t> frame;
    for (const auto &config : configs) {
        ljaac::Decoder decoder;
        if (!decoder.configure(config, 2)) continue;
        for (int round = 0; round < 20000; ++round) {
            frame.resize(1 + next() % 600);
            const uint32_t kind = next() % 4;
            for (auto &byte : frame) byte = kind == 0 ? 0xff : kind == 1 ? 0x00 : static_cast<uint8_t>(next());
            // Steer many frames into an element that parses: an element id and a plausible start.
            if (kind == 3) frame[0] = static_cast<uint8_t>((next() % 2 ? 0x20 : 0x00) | (frame[0] & 0x1f));
            const int samples = decoder.decode(frame.data(), frame.size(), pcm.data());
            const int count = decoder.frameSamples() * decoder.channels();
            if (samples < 0) {
                for (int i = 0; i < count; ++i) if (pcm[i] != 0.0f) { CHECK(false, "a damaged frame is not silence"); break; }
            } else {
                for (int i = 0; i < count; ++i) if (!std::isfinite(pcm[i])) { CHECK(false, "not a number"); break; }
            }
            if (next() % 97 == 0) decoder.reset();
        }
    }
}

}  // namespace

int main() {
    noiseSubstitutionFollowsItsLevel();
    intensityStereoCopiesTheLeftChannelScaled();
    aFrameThatOverflowsIsSilenceAndLeavesNothingBehind();
    streamsOutsideTheDecoderAreRefused();
    damagedInputIsSilenceNotACrash();
    if (failures) { std::printf("%d failed\n", failures); return 1; }
    std::printf("lj_aac_test: ok\n");
    return 0;
}
