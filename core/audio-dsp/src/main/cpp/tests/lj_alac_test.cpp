/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Tests of the second reading of an ALAC packet (lj_alac.h). Whole files are held against ffmpeg's decode by the
// Android tests of core/playback.
#include "../lj_alac.h"
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace {
int failures = 0;
#define CHECK(condition, name) \
    do { if (!(condition)) { ++failures; std::printf("FAILED %s:%d: %s\n", __FILE__, __LINE__, name); } } while (0)

// 80 frames written by ffmpeg 8.0 (`-c:a alac`, 16 bits): both channels at -16384, from frame 24 on at 16384, the
// right one from frame 48 on at -16384 again.
const char *const kFromFfmpeg =
    "200010000000a000020f080113fffe0001ffea110801e3fffe0001fff9ff3fff80"
    "00000000000000000000000000000000000000000000000000000ffc0003fe11ffff837ffe02ff812000000000"
    "00000000000000000000000000000000000000000000000000000000000000000000000000001c7ff7fffffc1e"
    "01ff07807e83ff0200000000000000000000000000000000000000000000000000000007";

// 4096-sample frames, 16 bits, stereo, 44.1 kHz.
const uint8_t kCookie[24] = {0, 0, 0x10, 0, 0, 16, 40, 10, 14, 2, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xAC, 0x44};
constexpr size_t kFrameBytes = 4096 * 4;

struct Stream {
    latentjam::AlacPacketDecoder decoder;
    std::vector<uint8_t> pcm;
    Stream() {
        std::vector<uint8_t> cookie(64, 0);
        std::memcpy(cookie.data(), kCookie, sizeof(kCookie));
        CHECK(decoder.Init(cookie.data(), sizeof(kCookie)) == 0, "the configuration is read");
    }
    int64_t decode(const std::vector<uint8_t> &packet) {
        std::vector<uint8_t> input(packet);
        input.resize(packet.size() * 2 + kFrameBytes + 1024, 0);
        pcm.assign(kFrameBytes, 0);
        return decoder.decodePacket(input.data(), static_cast<uint32_t>(packet.size()), pcm);
    }
    int16_t sample(int i) const { int16_t v; std::memcpy(&v, pcm.data() + i * 2, 2); return v; }
    bool isTheSound() const {
        for (int i = 0; i < 160; ++i) {
            const int frame = i / 2;
            if (sample(i) != (frame >= 24 && (i % 2 == 0 || frame < 48) ? 16384 : -16384)) return false;
        }
        return true;
    }
};

std::vector<uint8_t> fromFfmpeg() {
    std::vector<uint8_t> packet;
    for (const char *p = kFromFfmpeg; *p; p += 2) {
        const char byte[3] = {p[0], p[1], 0};
        packet.push_back(static_cast<uint8_t>(std::strtoul(byte, nullptr, 16)));
    }
    return packet;
}
}  // namespace

int main() {
    Stream stream;
    const std::vector<uint8_t> packet = fromFfmpeg();
    CHECK(stream.decode(packet) == 80 && stream.isTheSound(), "a packet of ffmpeg's that leaves the format plays");
    // The second reading has to end with the packet: with a byte behind it, this is only a damaged packet.
    std::vector<uint8_t> longer(packet);
    longer.push_back(0);
    CHECK(stream.decode(longer) != 80 || !stream.isTheSound(), "a second reading that leaves bytes over is not taken");
    CHECK(stream.decode(packet) == 80 && stream.isTheSound(), "and the next packet plays");

    // Damage around that value: both readings stay inside their buffers.
    uint32_t random = 34;
    const auto next = [&random] { random ^= random << 13; random ^= random >> 17; random ^= random << 5; return random; };
    for (int round = 0; round < 2000; ++round) {
        std::vector<uint8_t> broken(packet);
        for (uint32_t n = 1 + next() % 4; n > 0; --n) broken[next() % broken.size()] ^= static_cast<uint8_t>(1u << next() % 8);
        if (next() % 4 == 0) broken.resize(1 + next() % broken.size());
        const int64_t frames = stream.decode(broken);
        CHECK(frames >= -1 && frames <= 4096, "a damaged packet gives at most a frame");
    }
    if (failures == 0) std::printf("lj_alac_test: ok\n");
    return failures == 0 ? 0 : 1;
}
