/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// One packet through Apple's ALAC decoder, by the format and, where that fails, the way ffmpeg's encoder writes.
//
// ffmpeg's encoder leaves the format at one rare value: a residual of +32768 right after a run of zeros (dyn_decomp()
// in ag_dec.c says how). From there on the packet reads as noise. ALAC has no checksum, but a packet read rightly ends
// in its END element and holds no sample wider than the stream's depth. Only when such a value came and one of these
// fails is the packet read once more ffmpeg's way, and that reading is taken only when both hold for it and it ends
// with the packet's last byte. So a packet that is right by the format is never read another way, and a damaged one
// costs at most one more reading.
#pragma once
#include "vendor/alac/ALACDecoder.h"
#include "vendor/alac/ALACBitUtilities.h"
#include <cstddef>
#include <cstdint>
#include <vector>

namespace latentjam {

struct AlacPacketDecoder : ALACDecoder {
    /**
     * Decodes the [length] bytes at [packet] into [pcm], whose size is that of a whole frame: the samples per channel,
     * or -1 when the packet cannot be decoded. Zeroed slack has to follow the packet (see lj_alac_jni.cpp).
     */
    int64_t decodePacket(uint8_t *packet, uint32_t length, std::vector<uint8_t> &pcm) {
        const int64_t first = read(packet, length, pcm, false);
        if (!mParted || (first >= 0 && mFits && tailEnd(packet, length) != 0)) return first;
        second_.assign(pcm.size(), 0);
        const int64_t again = read(packet, length, second_, true);
        if (again < 0 || !mFits || tailEnd(packet, length) != uint64_t(length) * 8) return first;
        pcm.swap(second_);
        return again;
    }

private:
    std::vector<uint8_t> second_;

    int64_t read(uint8_t *packet, uint32_t length, std::vector<uint8_t> &pcm, bool ffmpegMean) {
        mFfmpegMean = ffmpegMean;
        BitBuffer bits;
        BitBufferInit(&bits, packet, length);
        uint32_t samples = 0;
        const int32_t status = Decode(&bits, pcm.data(), mConfig.frameLength, mConfig.numChannels, &samples);
        // Apple's decoder takes a packet that ends before any audio element for a frame of silence; no encoder writes
        // one, and one in eight packets of noise reads as one.
        if (status != 0 || samples > mConfig.frameLength || mActiveElements == 0) return -1;
        return int64_t(samples);
    }

    /**
     * The bit behind the END element's last byte, when nothing but skipped elements comes between it and the last audio
     * element and zeros fill that byte; else 0.
     */
    uint64_t tailEnd(const uint8_t *packet, uint32_t length) const {
        const uint64_t end = uint64_t(length) * 8;
        uint64_t at = uint64_t(mTailByte - packet) * 8 + mTailBit;
        const auto take = [&](uint32_t count) {
            uint32_t value = 0;
            for (; count > 0; --count, ++at) value = value << 1 | (at < end ? (packet[at / 8] >> (7 - at % 8)) & 1u : 0u);
            return value;
        };
        while (at < end) {
            const uint32_t tag = take(3);
            if (tag == ID_DSE) {
                take(4);
                const bool align = take(1) != 0;
                uint32_t count = take(8);
                if (count == 255) count += take(8);
                if (align) at = (at + 7) / 8 * 8;
                at += count * 8;
            } else if (tag == ID_FIL) {
                uint32_t count = take(4);
                if (count == 15) count += take(8) - 1;
                at += count * 8;
            } else if (tag == ID_END) {
                return take(static_cast<uint32_t>(-at & 7)) == 0 && at <= end ? at : 0;
            } else {
                return 0;
            }
        }
        return 0;
    }
};

}  // namespace latentjam
