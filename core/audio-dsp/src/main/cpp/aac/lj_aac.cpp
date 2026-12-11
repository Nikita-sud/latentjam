/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// The AAC-LC core: bitstream syntax, Huffman decoding, inverse quantisation, the stereo and noise tools, temporal
// noise shaping and the filterbank of ISO/IEC 14496-3 subpart 4. See lj_aac.h.
#include "lj_aac.h"

#include <cmath>
#include <cstring>
#include <vector>

#include "lj_aac_tables.h"

namespace ljaac {

// ---------------------------------------------------------------------------------------------------- Huffman

struct HuffTable::Node {
    int32_t child[2];
    const HuffRow *row;
};

HuffTable::HuffTable(const HuffRow *rows, int count) {
    std::vector<Node> nodes;
    nodes.push_back({{-1, -1}, nullptr});
    for (int r = 0; r < count; ++r) {
        int at = 0;
        for (int b = rows[r].length - 1; b >= 0; --b) {
            const int bit = static_cast<int>((rows[r].code >> b) & 1u);
            if (nodes[at].child[bit] < 0) {
                nodes[at].child[bit] = static_cast<int32_t>(nodes.size());
                nodes.push_back({{-1, -1}, nullptr});
            }
            at = nodes[at].child[bit];
        }
        nodes[at].row = &rows[r];
    }
    nodes_ = new Node[nodes.size()];
    std::memcpy(nodes_, nodes.data(), nodes.size() * sizeof(Node));
}

HuffTable::~HuffTable() { delete[] nodes_; }

const int16_t *HuffTable::decode(BitReader &bits) const {
    int at = 0;
    for (;;) {
        if (nodes_[at].row) return nodes_[at].row->value;
        if (bits.overrun()) return nullptr;
        at = nodes_[at].child[bits.bit()];
        if (at < 0) return nullptr;
    }
}

namespace {

constexpr int kFrame = 1024;
constexpr int kShort = 128;
constexpr int kMaxSfb = 64;
constexpr int kZeroBook = 0, kEscapeBook = 11, kNoiseBook = 13, kIntensityOutBook = 14, kIntensityInBook = 15;
constexpr int kOnlyLong = 0, kLongStart = 1, kEightShort = 2, kLongStop = 3;
constexpr double kPi = 3.14159265358979323846;
// Full scale is 1. Decoded sound overshoots it a little; nothing real is sixteen times as loud.
constexpr float kSaneLevel = 16.0f;

const int kSampleRates[13] = {96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350};
const int16_t *const kSwbLong[12] = {SWB_OFFSET_1024_96, SWB_OFFSET_1024_96, SWB_OFFSET_1024_64, SWB_OFFSET_1024_48,
    SWB_OFFSET_1024_48, SWB_OFFSET_1024_32, SWB_OFFSET_1024_24, SWB_OFFSET_1024_24, SWB_OFFSET_1024_16,
    SWB_OFFSET_1024_16, SWB_OFFSET_1024_16, SWB_OFFSET_1024_8};
const int16_t *const kSwbShort[12] = {SWB_OFFSET_128_96, SWB_OFFSET_128_96, SWB_OFFSET_128_64, SWB_OFFSET_128_48,
    SWB_OFFSET_128_48, SWB_OFFSET_128_48, SWB_OFFSET_128_24, SWB_OFFSET_128_24, SWB_OFFSET_128_16, SWB_OFFSET_128_16,
    SWB_OFFSET_128_16, SWB_OFFSET_128_8};
// The highest scalefactor band temporal noise shaping may reach, by sample rate index (the standard's table for
// the Low Complexity object type).
const int kTnsMaxBandsLong[12] = {31, 31, 34, 40, 42, 51, 46, 46, 42, 42, 42, 39};
const int kTnsMaxBandsShort[12] = {9, 9, 10, 14, 14, 14, 14, 14, 14, 14, 14, 14};
constexpr int kTnsMaxOrderLong = 12, kTnsMaxOrderShort = 7;

struct Tables {
    HuffTable *spectral[11];
    HuffTable scalefactor;
    float pow43[8192];
    float pow2quarter[512];     // 2^((i - 256) / 4)
    float sineLong[kFrame], sineShort[kShort], kbdLong[kFrame], kbdShort[kShort];

    Tables() : scalefactor(HCB_SF, HCB_SF_COUNT) {
        const HuffRow *rows[11] = {HCB1, HCB2, HCB3, HCB4, HCB5, HCB6, HCB7, HCB8, HCB9, HCB10, HCB11};
        const int counts[11] = {HCB1_COUNT, HCB2_COUNT, HCB3_COUNT, HCB4_COUNT, HCB5_COUNT, HCB6_COUNT, HCB7_COUNT,
            HCB8_COUNT, HCB9_COUNT, HCB10_COUNT, HCB11_COUNT};
        for (int i = 0; i < 11; ++i) spectral[i] = new HuffTable(rows[i], counts[i]);
        for (int i = 0; i < 8192; ++i) pow43[i] = static_cast<float>(std::pow(static_cast<double>(i), 4.0 / 3.0));
        for (int i = 0; i < 512; ++i) pow2quarter[i] = static_cast<float>(std::pow(2.0, (i - 256) / 4.0));
        for (int i = 0; i < kFrame; ++i) sineLong[i] = static_cast<float>(std::sin(kPi / (2 * kFrame) * (i + 0.5)));
        for (int i = 0; i < kShort; ++i) sineShort[i] = static_cast<float>(std::sin(kPi / (2 * kShort) * (i + 0.5)));
        kaiserBessel(kbdLong, kFrame, 4.0);
        kaiserBessel(kbdShort, kShort, 6.0);
    }

    static double bessel0(double x) {
        double sum = 1.0, term = 1.0;
        for (int k = 1; k < 60; ++k) {
            term *= (x / (2.0 * k)) * (x / (2.0 * k));
            sum += term;
        }
        return sum;
    }

    /** The rising half of a Kaiser-Bessel derived window of 2 * [half] samples. */
    static void kaiserBessel(float *out, int half, double alpha) {
        std::vector<double> kernel(half + 1);
        double total = 0.0;
        for (int n = 0; n <= half; ++n) {
            const double r = 2.0 * n / half - 1.0;
            kernel[n] = bessel0(kPi * alpha * std::sqrt(1.0 - r * r));
            total += kernel[n];
        }
        double running = 0.0;
        for (int n = 0; n < half; ++n) {
            running += kernel[n];
            out[n] = static_cast<float>(std::sqrt(running / total));
        }
    }
};

const Tables &tables() {
    static const Tables instance;
    return instance;
}

// ------------------------------------------------------------------------------------------------- Transform

/** An in-place complex FFT of a power-of-two size, forward (e^-i). */
class Fft {
public:
    explicit Fft(int size) : size_(size), cos_(size / 2), sin_(size / 2), reverse_(size) {
        for (int i = 0; i < size / 2; ++i) {
            cos_[i] = static_cast<float>(std::cos(2.0 * kPi * i / size));
            sin_[i] = static_cast<float>(std::sin(2.0 * kPi * i / size));
        }
        int bits = 0;
        while ((1 << bits) < size) ++bits;
        for (int i = 0; i < size; ++i) {
            int r = 0;
            for (int b = 0; b < bits; ++b) if (i & (1 << b)) r |= 1 << (bits - 1 - b);
            reverse_[i] = r;
        }
    }
    void run(float *re, float *im) const {
        for (int i = 0; i < size_; ++i) {
            const int j = reverse_[i];
            if (j > i) { std::swap(re[i], re[j]); std::swap(im[i], im[j]); }
        }
        for (int span = 1; span < size_; span <<= 1) {
            const int step = size_ / (2 * span);
            for (int start = 0; start < size_; start += 2 * span) {
                for (int k = 0; k < span; ++k) {
                    const float c = cos_[k * step], s = sin_[k * step];
                    const int a = start + k, b = a + span;
                    const float tr = re[b] * c + im[b] * s;
                    const float ti = im[b] * c - re[b] * s;
                    re[b] = re[a] - tr; im[b] = im[a] - ti;
                    re[a] += tr; im[a] += ti;
                }
            }
        }
    }

private:
    int size_;
    std::vector<float> cos_, sin_;
    std::vector<int> reverse_;
};

/**
 * The inverse MDCT of the standard for [half] coefficients: 2 * half samples,
 * x[n] = scale * sum X[k] cos(pi / half * (n + 1/2 + half/2) * (k + 1/2)), computed through a type-IV DCT.
 */
class Imdct {
public:
    explicit Imdct(int half) : half_(half), fft_(half / 2), cos_(half / 2), sin_(half / 2), postCos_(half / 2),
        postSin_(half / 2), re_(half / 2), im_(half / 2), dct_(half) {
        for (int k = 0; k < half / 2; ++k) {
            const double angle = kPi * (4 * k + 1) / (4.0 * half);
            cos_[k] = static_cast<float>(std::cos(angle));
            sin_[k] = static_cast<float>(std::sin(angle));
            postCos_[k] = static_cast<float>(std::cos(kPi * k / half));
            postSin_[k] = static_cast<float>(std::sin(kPi * k / half));
        }
    }
    void run(const float *in, float *out, float scale) {
        const int m = half_, q = half_ / 2;
        for (int k = 0; k < q; ++k) {
            const float a = in[2 * k], b = in[m - 1 - 2 * k];
            re_[k] = a * cos_[k] + b * sin_[k];
            im_[k] = b * cos_[k] - a * sin_[k];
        }
        fft_.run(re_.data(), im_.data());
        for (int k = 0; k < q; ++k) {
            const float a = re_[k], b = im_[k];
            dct_[2 * k] = (a * postCos_[k] + b * postSin_[k]) * scale;
            dct_[m - 1 - 2 * k] = -(b * postCos_[k] - a * postSin_[k]) * scale;
        }
        for (int n = 0; n < q; ++n) out[n] = dct_[n + q];
        for (int n = q; n < m + q; ++n) out[n] = -dct_[m + q - 1 - n];
        for (int n = m + q; n < 2 * m; ++n) out[n] = -dct_[n - m - q];
    }

private:
    int half_;
    Fft fft_;
    std::vector<float> cos_, sin_, postCos_, postSin_, re_, im_, dct_;
};

// ------------------------------------------------------------------------------------------------- Syntax

struct Tns {
    int filters[8];
    int length[8][4], order[8][4], direction[8][4];
    float coefficient[8][4][kTnsMaxOrderLong];
};

struct Ics {
    int sequence = kOnlyLong, shape = 0, maxSfb = 0, windows = 1, groups = 1;
    int groupLength[8] = {1};
    int swbCount = 0;
    const int16_t *swb = nullptr;
    int globalGain = 0;
    uint8_t book[8][kMaxSfb];
    int16_t scalefactor[8][kMaxSfb];
    bool pulsePresent = false, tnsPresent = false;
    int pulseCount = 0, pulseStart = 0, pulseOffset[4], pulseAmp[4];
    Tns tns;
};

struct Channel {
    Ics ics;
    float coefficient[kFrame];
    float overlap[kFrame];
    float time[kFrame];
    int previousShape = 0;
    uint32_t noiseSeed[8][kMaxSfb];
};

bool readIcsInfo(BitReader &bits, Ics &ics, int rateIndex) {
    bits.read(1);
    ics.sequence = static_cast<int>(bits.read(2));
    ics.shape = static_cast<int>(bits.read(1));
    const int tableIndex = rateIndex > 11 ? 11 : rateIndex;
    if (ics.sequence == kEightShort) {
        ics.maxSfb = static_cast<int>(bits.read(4));
        const uint32_t grouping = bits.read(7);
        ics.windows = 8;
        ics.groups = 1;
        ics.groupLength[0] = 1;
        for (int i = 0; i < 7; ++i) {
            if (grouping & (1u << (6 - i))) ++ics.groupLength[ics.groups - 1];
            else ics.groupLength[ics.groups++] = 1;
        }
        ics.swb = kSwbShort[tableIndex];
        ics.swbCount = SWB_SHORT_WINDOW_COUNT[tableIndex];
    } else {
        ics.maxSfb = static_cast<int>(bits.read(6));
        if (bits.read(1)) return false;  // prediction: not part of the Low Complexity object type
        ics.windows = 1;
        ics.groups = 1;
        ics.groupLength[0] = 1;
        ics.swb = kSwbLong[tableIndex];
        ics.swbCount = SWB_LONG_WINDOW_COUNT[tableIndex];
    }
    return ics.maxSfb <= ics.swbCount && !bits.overrun();
}

bool readSections(BitReader &bits, Ics &ics) {
    const int lengthBits = ics.sequence == kEightShort ? 3 : 5;
    const int escape = (1 << lengthBits) - 1;
    for (int g = 0; g < ics.groups; ++g) {
        int k = 0;
        while (k < ics.maxSfb) {
            const int book = static_cast<int>(bits.read(4));
            if (book == 12) return false;
            int length = 0, step;
            do {
                step = static_cast<int>(bits.read(lengthBits));
                length += step;
                if (bits.overrun() || length > ics.maxSfb) return false;
            } while (step == escape);
            if (length == 0 || k + length > ics.maxSfb) return false;
            for (int i = 0; i < length; ++i) ics.book[g][k++] = static_cast<uint8_t>(book);
        }
    }
    return true;
}

bool readScalefactors(BitReader &bits, Ics &ics) {
    const Tables &t = tables();
    int gain = ics.globalGain, position = 0, noise = ics.globalGain - 90;
    bool firstNoise = true;
    for (int g = 0; g < ics.groups; ++g) {
        for (int sfb = 0; sfb < ics.maxSfb; ++sfb) {
            const int book = ics.book[g][sfb];
            int value = 0;
            if (book == kZeroBook) {
                value = 0;
            } else if (book == kIntensityInBook || book == kIntensityOutBook) {
                const int16_t *delta = t.scalefactor.decode(bits);
                if (!delta) return false;
                position += delta[0] - 60;
                if (position < -155 || position > 100) return false;
                value = position;
            } else if (book == kNoiseBook) {
                if (firstNoise) {
                    firstNoise = false;
                    noise += static_cast<int>(bits.read(9)) - 256;
                } else {
                    const int16_t *delta = t.scalefactor.decode(bits);
                    if (!delta) return false;
                    noise += delta[0] - 60;
                }
                if (noise < -100 || noise > 155) return false;
                value = noise;
            } else {
                const int16_t *delta = t.scalefactor.decode(bits);
                if (!delta) return false;
                gain += delta[0] - 60;
                if (gain < 0 || gain > 255) return false;
                value = gain;
            }
            ics.scalefactor[g][sfb] = static_cast<int16_t>(value);
        }
    }
    return !bits.overrun();
}

bool readPulse(BitReader &bits, Ics &ics) {
    ics.pulseCount = static_cast<int>(bits.read(2)) + 1;
    ics.pulseStart = static_cast<int>(bits.read(6));
    if (ics.pulseStart >= ics.swbCount) return false;
    for (int i = 0; i < ics.pulseCount; ++i) {
        ics.pulseOffset[i] = static_cast<int>(bits.read(5));
        ics.pulseAmp[i] = static_cast<int>(bits.read(4));
    }
    return !bits.overrun();
}

bool readTns(BitReader &bits, Ics &ics) {
    const bool isShort = ics.sequence == kEightShort;
    Tns &tns = ics.tns;
    for (int w = 0; w < ics.windows; ++w) {
        tns.filters[w] = static_cast<int>(bits.read(isShort ? 1 : 2));
        if (!tns.filters[w]) continue;
        const int resolution = static_cast<int>(bits.read(1)) + 3;
        for (int f = 0; f < tns.filters[w]; ++f) {
            tns.length[w][f] = static_cast<int>(bits.read(isShort ? 4 : 6));
            const int order = static_cast<int>(bits.read(isShort ? 3 : 5));
            if (order > (isShort ? kTnsMaxOrderShort : kTnsMaxOrderLong)) return false;
            tns.order[w][f] = order;
            if (!order) continue;
            tns.direction[w][f] = static_cast<int>(bits.read(1));
            const int compress = static_cast<int>(bits.read(1));
            const int width = resolution - compress;
            const double positive = ((1 << (resolution - 1)) - 0.5) / (kPi / 2.0);
            const double negative = ((1 << (resolution - 1)) + 0.5) / (kPi / 2.0);
            for (int i = 0; i < order; ++i) {
                int raw = static_cast<int>(bits.read(width));
                if (raw & (1 << (width - 1))) raw -= 1 << width;
                tns.coefficient[w][f][i] = static_cast<float>(std::sin(raw / (raw >= 0 ? positive : negative)));
            }
        }
    }
    return !bits.overrun();
}

bool readSpectrum(BitReader &bits, const Ics &ics, int *quantised) {
    const Tables &t = tables();
    std::memset(quantised, 0, sizeof(int) * kFrame);
    int window = 0;
    for (int g = 0; g < ics.groups; ++g) {
        for (int sfb = 0; sfb < ics.maxSfb; ++sfb) {
            const int book = ics.book[g][sfb];
            if (book == kZeroBook || book > kEscapeBook) continue;
            const int start = ics.swb[sfb], width = ics.swb[sfb + 1] - start;
            const int step = book < 5 ? 4 : 2;
            const bool isUnsigned = book == 3 || book == 4 || book >= 7;
            const HuffTable &table = *t.spectral[book - 1];
            for (int w = 0; w < ics.groupLength[g]; ++w) {
                int *out = quantised + (ics.sequence == kEightShort ? (window + w) * kShort : 0) + start;
                for (int k = 0; k < width; k += step) {
                    const int16_t *value = table.decode(bits);
                    if (!value) return false;
                    int v[4];
                    for (int i = 0; i < step; ++i) v[i] = value[i];
                    if (isUnsigned) {
                        for (int i = 0; i < step; ++i) if (v[i] && bits.bit()) v[i] = -v[i];
                    }
                    if (book == kEscapeBook) {
                        for (int i = 0; i < 2; ++i) {
                            if (v[i] != 16 && v[i] != -16) continue;
                            int ones = 0;
                            while (bits.bit()) if (++ones > 8) return false;
                            const int magnitude = (1 << (ones + 4)) + static_cast<int>(bits.read(ones + 4));
                            v[i] = v[i] < 0 ? -magnitude : magnitude;
                        }
                    }
                    for (int i = 0; i < step && k + i < width; ++i) out[k + i] = v[i];
                }
            }
        }
        window += ics.groupLength[g];
    }
    return !bits.overrun();
}

uint32_t nextNoise(uint32_t &seed) {
    seed = seed * 1664525u + 1013904223u;
    return seed;
}

/** Inverse quantisation, scalefactors, pulses and perceptual noise substitution for one channel. */
bool reconstruct(Channel &channel, int *quantised, uint32_t &seed, const Channel *correlated, const uint8_t *msUsed) {
    const Tables &t = tables();
    Ics &ics = channel.ics;
    if (ics.pulsePresent) {
        if (ics.sequence == kEightShort) return false;
        int k = ics.swb[ics.pulseStart];
        for (int i = 0; i < ics.pulseCount; ++i) {
            k += ics.pulseOffset[i];
            if (k >= kFrame) return false;
            quantised[k] += quantised[k] > 0 ? ics.pulseAmp[i] : -ics.pulseAmp[i];
        }
    }
    std::memset(channel.coefficient, 0, sizeof(channel.coefficient));
    int window = 0;
    for (int g = 0; g < ics.groups; ++g) {
        for (int sfb = 0; sfb < ics.maxSfb; ++sfb) {
            const int book = ics.book[g][sfb];
            const int start = ics.swb[sfb], width = ics.swb[sfb + 1] - start;
            if (book == kNoiseBook) {
                // The same noise in both channels where mid/side is flagged for a band that is noise in both.
                const bool same = correlated && msUsed && msUsed[g * kMaxSfb + sfb] &&
                    correlated->ics.book[g][sfb] == kNoiseBook;
                uint32_t local = same ? correlated->noiseSeed[g][sfb] : seed;
                channel.noiseSeed[g][sfb] = local;
                const float level = t.pow2quarter[ics.scalefactor[g][sfb] + 256];
                for (int w = 0; w < ics.groupLength[g]; ++w) {
                    float *out = channel.coefficient + (ics.sequence == kEightShort ? (window + w) * kShort : 0) + start;
                    float energy = 0.0f;
                    for (int k = 0; k < width; ++k) {
                        out[k] = static_cast<float>(static_cast<int32_t>(nextNoise(local)));
                        energy += out[k] * out[k];
                    }
                    const float scale = energy > 0.0f ? level / std::sqrt(energy) : 0.0f;
                    for (int k = 0; k < width; ++k) out[k] *= scale;
                }
                if (!same) seed = local;
                continue;
            }
            if (book == kZeroBook || book > kEscapeBook) continue;
            const float gain = t.pow2quarter[ics.scalefactor[g][sfb] - 100 + 256];
            for (int w = 0; w < ics.groupLength[g]; ++w) {
                const int base = (ics.sequence == kEightShort ? (window + w) * kShort : 0) + start;
                for (int k = 0; k < width; ++k) {
                    const int q = quantised[base + k];
                    const int magnitude = q < 0 ? -q : q;
                    if (magnitude >= 8192) return false;
                    const float value = t.pow43[magnitude] * gain;
                    channel.coefficient[base + k] = q < 0 ? -value : value;
                }
            }
        }
        window += ics.groupLength[g];
    }
    return true;
}

void applyStereo(Channel &left, Channel &right, int msPresent, const uint8_t *msUsed) {
    const Tables &t = tables();
    const Ics &ics = right.ics;
    int window = 0;
    for (int g = 0; g < ics.groups; ++g) {
        for (int sfb = 0; sfb < ics.maxSfb; ++sfb) {
            const int bookLeft = left.ics.book[g][sfb], bookRight = ics.book[g][sfb];
            const int start = ics.swb[sfb], width = ics.swb[sfb + 1] - start;
            const bool used = msPresent && msUsed[g * kMaxSfb + sfb];
            for (int w = 0; w < ics.groupLength[g]; ++w) {
                const int base = (ics.sequence == kEightShort ? (window + w) * kShort : 0) + start;
                float *l = left.coefficient + base, *r = right.coefficient + base;
                if (bookRight == kIntensityInBook || bookRight == kIntensityOutBook) {
                    float scale = t.pow2quarter[-ics.scalefactor[g][sfb] + 256];
                    if (bookRight == kIntensityOutBook) scale = -scale;
                    if (msPresent == 1 && msUsed[g * kMaxSfb + sfb]) scale = -scale;
                    for (int k = 0; k < width; ++k) r[k] = l[k] * scale;
                } else if (used && bookLeft < kNoiseBook && bookRight < kNoiseBook) {
                    for (int k = 0; k < width; ++k) {
                        const float mid = l[k], side = r[k];
                        l[k] = mid + side;
                        r[k] = mid - side;
                    }
                }
            }
        }
        window += ics.groupLength[g];
    }
}

void applyTns(Channel &channel, int rateIndex) {
    const Ics &ics = channel.ics;
    if (!ics.tnsPresent) return;
    const bool isShort = ics.sequence == kEightShort;
    const int tableIndex = rateIndex > 11 ? 11 : rateIndex;
    const int maxBand = isShort ? kTnsMaxBandsShort[tableIndex] : kTnsMaxBandsLong[tableIndex];
    const int limit = maxBand < ics.maxSfb ? maxBand : ics.maxSfb;
    for (int w = 0; w < ics.windows; ++w) {
        int bottom = ics.swbCount;
        for (int f = 0; f < ics.tns.filters[w]; ++f) {
            const int top = bottom;
            bottom = top - ics.tns.length[w][f];
            if (bottom < 0) bottom = 0;
            const int order = ics.tns.order[w][f];
            if (!order) continue;
            // Reflection coefficients to the predictor's coefficients.
            float lpc[kTnsMaxOrderLong + 1], work[kTnsMaxOrderLong + 1];
            lpc[0] = 1.0f;
            for (int m = 1; m <= order; ++m) {
                const float reflection = ics.tns.coefficient[w][f][m - 1];
                for (int i = 1; i < m; ++i) work[i] = lpc[i] + reflection * lpc[m - i];
                for (int i = 1; i < m; ++i) lpc[i] = work[i];
                lpc[m] = reflection;
            }
            const int first = ics.swb[bottom < limit ? bottom : limit], last = ics.swb[top < limit ? top : limit];
            const int size = last - first;
            if (size <= 0) continue;
            float *spectrum = channel.coefficient + (isShort ? w * kShort : 0);
            int at = first, step = 1;
            if (ics.tns.direction[w][f]) { at = last - 1; step = -1; }
            for (int m = 0; m < size; ++m, at += step) {
                const int taps = m < order ? m : order;
                float value = spectrum[at];
                for (int i = 1; i <= taps; ++i) value -= lpc[i] * spectrum[at - i * step];
                spectrum[at] = value;
            }
        }
    }
}

}  // namespace

// -------------------------------------------------------------------------------------------------- Decoder

bool parseAudioSpecificConfig(const uint8_t *data, size_t bytes, StreamConfig *config) {
    BitReader bits(data, bytes);
    auto objectType = [&bits]() {
        int type = static_cast<int>(bits.read(5));
        if (type == 31) type = 32 + static_cast<int>(bits.read(6));
        return type;
    };
    auto sampleRate = [&bits](int *index) {
        *index = static_cast<int>(bits.read(4));
        if (*index == 15) {
            const int rate = static_cast<int>(bits.read(24));
            *index = -1;
            for (int i = 0; i < 13; ++i) if (kSampleRates[i] == rate) *index = i;
            return rate;
        }
        return *index < 13 ? kSampleRates[*index] : 0;
    };
    StreamConfig c;
    c.objectType = objectType();
    c.sampleRate = sampleRate(&c.sampleRateIndex);
    c.channelConfiguration = static_cast<int>(bits.read(4));
    if (c.objectType == 5 || c.objectType == 29) {
        c.sbrSignalled = true;
        c.psSignalled = c.objectType == 29;
        int index;
        c.extensionSampleRate = sampleRate(&index);
        c.objectType = objectType();
    }
    if (c.objectType != 2 || c.sampleRate <= 0 || c.sampleRateIndex < 0 || c.sampleRateIndex > 12) return false;
    if (bits.read(1)) return false;              // 960-sample frames
    if (bits.read(1)) bits.read(14);             // depends on a core coder
    bits.read(1);                                // extension flag: nothing follows for AAC-LC
    if (bits.overrun()) return false;
    if (c.channelConfiguration != 1 && c.channelConfiguration != 2) return false;
    if (!c.sbrSignalled && bits.left() >= 16 && bits.read(11) == 0x2b7) {
        if (objectType() == 5) {
            if (bits.read(1)) {
                c.sbrSignalled = true;
                int index;
                c.extensionSampleRate = sampleRate(&index);
                if (bits.left() >= 12 && bits.read(11) == 0x548) c.psSignalled = bits.read(1) != 0;
            } else {
                c.sbrAbsent = true;
            }
        }
    }
    *config = c;
    return true;
}

struct Decoder::State {
    StreamConfig config;
    bool configured = false, formatKnown = false, doubled = false;
    int outputChannels = 1;
    Channel channel[2];
    Imdct longTransform{kFrame}, shortTransform{kShort};
    std::unique_ptr<Sbr> sbr;
    uint32_t noiseSeed = 0x1f2e3d4cu;
    uint8_t msUsed[8 * kMaxSfb];
    int quantised[kFrame];
    float window[2 * kFrame], block[2 * kShort];
    float sbrOut[2][2 * kFrame];
};

Decoder::Decoder() : state_(new State()) { reset(); }
Decoder::~Decoder() { delete state_; }

bool Decoder::configure(const uint8_t *audioSpecificConfig, size_t bytes) {
    State &s = *state_;
    s.configured = false;
    if (!parseAudioSpecificConfig(audioSpecificConfig, bytes, &s.config)) return false;
    const int coreChannels = s.config.channelConfiguration;
    s.sbr = Sbr::create(s.config.sampleRate, coreChannels);
    if (s.config.sbrSignalled && !s.sbr) return false;
    // SBR that keeps the core's rate (the "downsampled" mode) is not taken: only the usual doubling is.
    if (s.config.sbrSignalled && s.config.extensionSampleRate != 2 * s.config.sampleRate) return false;
    s.doubled = s.config.sbrSignalled;
    // A mono stream with SBR always comes out as two channels: parametric stereo may start with any frame, and many
    // files with it name only SBR, or nothing. Without it the two channels are the same.
    s.outputChannels = coreChannels == 1 && s.doubled ? 2 : coreChannels;
    // Where the configuration says nothing either way, the first frame says whether SBR data rides in its fill
    // elements (it may, for a core of 24 kHz or less).
    const bool noSbr = s.config.sbrAbsent || !s.sbr || (!s.config.sbrSignalled && s.config.sampleRate > 24000);
    s.formatKnown = noSbr || s.config.sbrSignalled;
    s.configured = true;
    reset();
    return true;
}

bool Decoder::doubledRate() const { return state_->doubled; }
int Decoder::sampleRate() const { return state_->config.sampleRate * (state_->doubled ? 2 : 1); }
int Decoder::channels() const { return state_->outputChannels; }
int Decoder::frameSamples() const { return state_->doubled ? 2 * kFrame : kFrame; }
bool Decoder::formatKnown() const { return state_->formatKnown; }

void Decoder::reset() {
    State &s = *state_;
    for (Channel &c : s.channel) {
        std::memset(c.overlap, 0, sizeof(c.overlap));
        c.previousShape = 0;
    }
    if (s.sbr) s.sbr->reset();
}

namespace {

bool readChannel(BitReader &bits, Channel &channel, bool commonWindow, int rateIndex, int *quantised) {
    Ics &ics = channel.ics;
    ics.globalGain = static_cast<int>(bits.read(8));
    if (!commonWindow && !readIcsInfo(bits, ics, rateIndex)) return false;
    if (!readSections(bits, ics) || !readScalefactors(bits, ics)) return false;
    ics.pulsePresent = bits.read(1) != 0;
    if (ics.pulsePresent && !readPulse(bits, ics)) return false;
    ics.tnsPresent = bits.read(1) != 0;
    if (ics.tnsPresent && !readTns(bits, ics)) return false;
    if (bits.read(1)) return false;  // gain control: not part of the Low Complexity object type
    return readSpectrum(bits, ics, quantised);
}

/** Windowing and overlap-add of one channel's coefficients into its 1024 time samples. */
void synthesise(Channel &c, Imdct &longTransform, Imdct &shortTransform, float *work, float *block) {
    const Tables &t = tables();
    const Ics &ics = c.ics;
    const float *longNow = ics.shape ? t.kbdLong : t.sineLong, *longBefore = c.previousShape ? t.kbdLong : t.sineLong;
    const float *shortNow = ics.shape ? t.kbdShort : t.sineShort, *shortBefore = c.previousShape ? t.kbdShort : t.sineShort;
    const int flat = (kFrame - kShort) / 2;  // 448
    if (ics.sequence == kEightShort) {
        std::memset(work, 0, sizeof(float) * 2 * kFrame);
        for (int w = 0; w < 8; ++w) {
            shortTransform.run(c.coefficient + w * kShort, block, 2.0f / (2 * kShort) / 32768.0f);
            const float *rising = w == 0 ? shortBefore : shortNow;
            float *out = work + flat + w * kShort;
            for (int n = 0; n < kShort; ++n) {
                out[n] += block[n] * rising[n];
                out[kShort + n] += block[kShort + n] * shortNow[kShort - 1 - n];
            }
        }
    } else {
        longTransform.run(c.coefficient, work, 2.0f / (2 * kFrame) / 32768.0f);
        if (ics.sequence == kLongStop) {
            for (int n = 0; n < flat; ++n) work[n] = 0.0f;
            for (int n = 0; n < kShort; ++n) work[flat + n] *= shortBefore[n];
        } else {
            for (int n = 0; n < kFrame; ++n) work[n] *= longBefore[n];
        }
        if (ics.sequence == kLongStart) {
            for (int n = 0; n < kShort; ++n) work[kFrame + flat + n] *= shortNow[kShort - 1 - n];
            for (int n = 0; n < flat; ++n) work[kFrame + flat + kShort + n] = 0.0f;
        } else {
            for (int n = 0; n < kFrame; ++n) work[kFrame + n] *= longNow[kFrame - 1 - n];
        }
    }
    for (int n = 0; n < kFrame; ++n) {
        c.time[n] = c.overlap[n] + work[n];
        c.overlap[n] = work[kFrame + n];
    }
    c.previousShape = ics.shape;
}

}  // namespace

int Decoder::decode(const uint8_t *data, size_t bytes, float *out) {
    State &s = *state_;
    if (!s.configured) return -1;
    const int coreChannels = s.config.channelConfiguration;
    const int rateIndex = s.config.sampleRateIndex;
    BitReader bits(data, bytes);
    bool haveElement = false, sbrData = false, failed = false;
    while (!failed) {
        const int id = static_cast<int>(bits.read(3));
        if (bits.overrun()) { failed = true; break; }
        if (id == 7) break;  // END
        if (id == 0 || id == 3) {  // single channel or low-frequency element
            bits.read(4);
            if (haveElement || coreChannels != 1 || id == 3) { failed = true; break; }
            Channel &c = s.channel[0];
            if (!readChannel(bits, c, false, rateIndex, s.quantised) ||
                !reconstruct(c, s.quantised, s.noiseSeed, nullptr, nullptr)) { failed = true; break; }
            applyTns(c, rateIndex);
            haveElement = true;
        } else if (id == 1) {  // channel pair
            bits.read(4);
            if (haveElement || coreChannels != 2) { failed = true; break; }
            Channel &l = s.channel[0], &r = s.channel[1];
            const bool common = bits.read(1) != 0;
            int msPresent = 0;
            std::memset(s.msUsed, 0, sizeof(s.msUsed));
            if (common) {
                if (!readIcsInfo(bits, l.ics, rateIndex)) { failed = true; break; }
                const Tns keep = r.ics.tns;
                r.ics = l.ics;
                r.ics.tns = keep;
                msPresent = static_cast<int>(bits.read(2));
                if (msPresent == 3) { failed = true; break; }
                for (int g = 0; g < l.ics.groups; ++g)
                    for (int sfb = 0; sfb < l.ics.maxSfb; ++sfb)
                        s.msUsed[g * kMaxSfb + sfb] = msPresent == 2 ? 1 : (msPresent == 1 ? bits.read(1) : 0);
            }
            if (!readChannel(bits, l, common, rateIndex, s.quantised) ||
                !reconstruct(l, s.quantised, s.noiseSeed, nullptr, nullptr)) { failed = true; break; }
            if (!readChannel(bits, r, common, rateIndex, s.quantised) ||
                !reconstruct(r, s.quantised, s.noiseSeed, common ? &l : nullptr, s.msUsed)) { failed = true; break; }
            // The stereo tools need both channels on one grid of windows and bands.
            if (common) applyStereo(l, r, msPresent, s.msUsed);
            applyTns(l, rateIndex);
            applyTns(r, rateIndex);
            haveElement = true;
        } else if (id == 4) {  // data stream element
            bits.read(4);
            const bool aligned = bits.read(1) != 0;
            int count = static_cast<int>(bits.read(8));
            if (count == 255) count += static_cast<int>(bits.read(8));
            if (aligned) bits.align();
            bits.skip(static_cast<size_t>(count) * 8);
        } else if (id == 6) {  // fill element
            int count = static_cast<int>(bits.read(4));
            if (count == 15) count += static_cast<int>(bits.read(8)) - 1;
            if (count > 0) {
                const size_t end = bits.position() + static_cast<size_t>(count) * 8;
                const int type = static_cast<int>(bits.read(4));
                if ((type == 13 || type == 14) && haveElement && s.sbr && !sbrData) {
                    const bool wanted = s.doubled || !s.formatKnown;
                    if (wanted) {
                        sbrData = true;
                        s.sbr->parse(bits, static_cast<size_t>(count) * 8 - 4, type == 14);
                    }
                }
                if (bits.position() > end) { failed = true; break; }
                bits.skip(end - bits.position());
            }
        } else {
            failed = true;  // coupling channels and in-band program configurations are not taken
        }
        if (bits.overrun()) failed = true;
    }
    if (!haveElement) failed = true;
    if (!s.formatKnown && !failed) {
        s.doubled = s.doubled || sbrData;
        s.formatKnown = true;
        if (s.doubled && coreChannels == 1) s.outputChannels = 2;
    }
    const int samples = frameSamples(), channels = s.outputChannels;
    if (failed) {
        std::memset(out, 0, sizeof(float) * samples * channels);
        // What follows a damaged frame must not be overlapped with it.
        reset();
        return -1;
    }
    bool sane = true;
    for (int ch = 0; ch < coreChannels; ++ch) {
        synthesise(s.channel[ch], s.longTransform, s.shortTransform, s.window, s.block);
        // A frame of valid syntax can still ask for a gain no sound has (the largest scalefactors under a noise
        // shaping filter that blows up): its samples overflow, and would stay in every filter that feeds back.
        for (int n = 0; n < kFrame; ++n) if (!(std::fabs(s.channel[ch].time[n]) < kSaneLevel)) sane = false;
    }
    if (!sane) {
        std::memset(out, 0, sizeof(float) * samples * channels);
        reset();
        return -1;
    }
    if (!s.doubled) {
        for (int n = 0; n < kFrame; ++n)
            for (int ch = 0; ch < channels; ++ch) out[n * channels + ch] = s.channel[ch < coreChannels ? ch : 0].time[n];
        return kFrame;
    }
    const float *core[2] = {s.channel[0].time, s.channel[coreChannels == 2 ? 1 : 0].time};
    float *wide[2] = {s.sbrOut[0], s.sbrOut[1]};
    const int produced = s.sbr->process(core, wide);
    for (int n = 0; n < 2 * kFrame; ++n) {
        if (channels == 2) {
            out[2 * n] = wide[0][n];
            out[2 * n + 1] = produced == 2 ? wide[1][n] : wide[0][n];
        } else {
            out[n] = produced == 2 ? 0.5f * (wide[0][n] + wide[1][n]) : wide[0][n];
        }
    }
    // The same for what SBR made of it: an envelope can ask for any gain.
    for (int n = 0; n < 2 * kFrame * channels; ++n) {
        if (!(std::fabs(out[n]) < kSaneLevel)) {
            std::memset(out, 0, sizeof(float) * samples * channels);
            reset();
            return -1;
        }
    }
    return 2 * kFrame;
}

}  // namespace ljaac
