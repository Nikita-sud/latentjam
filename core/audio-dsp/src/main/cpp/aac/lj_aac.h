/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// LatentJam's own AAC decoder (ISO/IEC 14496-3): AAC-LC, with SBR (HE-AAC) and Parametric Stereo (HE-AAC v2).
// Written from the standard for issue #47: the system AAC decoder of older Android versions replaces frames of
// ordinary AAC-LC files with silence. Mono and stereo streams of 1024-sample frames only; anything else is refused
// by configure(), and the caller keeps the platform's decoder for it.
#pragma once
#include <cstddef>
#include <cstdint>
#include <memory>

namespace ljaac {

/** Reads bits most significant first. Reading past the end gives zeros and sets [overrun]. */
class BitReader {
public:
    BitReader(const uint8_t *data, size_t bytes) : data_(data), bits_(bytes * 8) {}
    uint32_t read(int count) {
        uint32_t value = 0;
        for (int i = 0; i < count; ++i) value = (value << 1) | bit();
        return value;
    }
    uint32_t bit() {
        if (position_ >= bits_) { overrun_ = true; ++position_; return 0; }
        const uint32_t value = (data_[position_ >> 3] >> (7 - (position_ & 7))) & 1u;
        ++position_;
        return value;
    }
    void skip(size_t count) { position_ += count; if (position_ > bits_) overrun_ = true; }
    void align() { position_ = (position_ + 7) & ~static_cast<size_t>(7); }
    size_t position() const { return position_; }
    size_t left() const { return position_ >= bits_ ? 0 : bits_ - position_; }
    bool overrun() const { return overrun_; }

private:
    const uint8_t *data_;
    size_t bits_;
    size_t position_ = 0;
    bool overrun_ = false;
};

/** A Huffman code of the standard, built once from its (length, codeword, value) rows. */
struct HuffRow;
class HuffTable {
public:
    HuffTable(const HuffRow *rows, int count);
    ~HuffTable();
    /** The row's values, or null when the bits name no codeword. */
    const int16_t *decode(BitReader &bits) const;

private:
    struct Node;
    Node *nodes_;
};

/** What an AudioSpecificConfig says about its stream. */
struct StreamConfig {
    int objectType = 0;        // 2 = AAC-LC after resolving the SBR / PS wrappers
    int sampleRateIndex = 0;   // of the AAC-LC core
    int sampleRate = 0;        // of the AAC-LC core
    int channelConfiguration = 0;
    bool sbrSignalled = false; // explicitly present
    bool sbrAbsent = false;    // explicitly absent
    bool psSignalled = false;
    int extensionSampleRate = 0;
};

/** Parses an AudioSpecificConfig. False when it is damaged or names a stream this decoder does not take. */
bool parseAudioSpecificConfig(const uint8_t *data, size_t bytes, StreamConfig *config);

/**
 * Spectral band replication with parametric stereo, for one channel element. The core's time signal goes in at the
 * core's sample rate, twice as many samples come out at twice the rate.
 */
class Sbr {
public:
    /** [coreSampleRate] of the AAC-LC core; [channels] of the element, 1 or 2. */
    static std::unique_ptr<Sbr> create(int coreSampleRate, int channels);
    virtual ~Sbr() = default;

    /**
     * Reads one sbr_extension_data() from a fill element, after its 4-bit extension type; [payloadBits] is what is
     * left of the fill element. [crc] when the type was EXT_SBR_DATA_CRC. False when the data is damaged: the frame
     * is then rendered without high band, as with no data at all.
     */
    virtual bool parse(BitReader &bits, size_t payloadBits, bool crc) = 0;

    /**
     * [core]: one array of 1024 samples per channel of the element. [out]: two arrays of 2048 samples. Returns the
     * channels written: 2 for a stereo element, and for a mono element 2 when parametric stereo is in use, else 1.
     * With no usable SBR data the core is only resampled to twice the rate.
     */
    virtual int process(const float *const core[2], float *const out[2]) = 0;

    /** Whether this stream carried parametric stereo data so far. */
    virtual bool parametricStereo() const = 0;

    /** Forgets the signal history, after a seek. Headers stay. */
    virtual void reset() = 0;
};

class Decoder {
public:
    Decoder();
    ~Decoder();
    Decoder(const Decoder &) = delete;
    Decoder &operator=(const Decoder &) = delete;

    /** Takes the stream of an AudioSpecificConfig. False when this decoder does not decode it. */
    bool configure(const uint8_t *audioSpecificConfig, size_t bytes);

    /**
     * Whether output is at twice the core's rate (SBR). Fixed by configure() when the stream says so either way;
     * otherwise decided by the first decoded frame, and fixed from then on.
     */
    bool doubledRate() const;
    /** Output sample rate, as [doubledRate] has it now. */
    int sampleRate() const;
    /** Output channels: 2 for a mono stream with SBR, which may carry parametric stereo. Fixed like [doubledRate]. */
    int channels() const;
    /** Samples per channel a frame decodes to: 1024, or 2048 with SBR. */
    int frameSamples() const;
    /** Whether the first frame has been decoded, so that the three values above no longer change. */
    bool formatKnown() const;

    /**
     * Decodes one access unit (a raw_data_block) to interleaved samples in [-1, 1]. [out] holds
     * frameSamples() * channels() values, but must have room for 2048 * 2. Returns the samples per channel, or a
     * negative number when the access unit is damaged; [out] is then silence of a frame's length.
     */
    int decode(const uint8_t *data, size_t bytes, float *out);

    /** Forgets the signal history, after a seek. */
    void reset();

private:
    struct State;
    State *state_;
};

}  // namespace ljaac
