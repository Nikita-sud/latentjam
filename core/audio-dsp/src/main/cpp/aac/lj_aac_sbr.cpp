/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Spectral band replication (ISO/IEC 14496-3 subpart 4, section 4.6.18): the bitstream of the SBR extension, the
// frequency band tables, the QMF bank, the generation of the high band from the low band and its adjustment to
// the transmitted envelope. Written from the standard. See lj_aac.h.
#include <algorithm>
#include <cmath>
#include <cstring>

#include "lj_aac.h"
#include "lj_aac_ps.h"
#include "lj_aac_tables.h"

namespace ljaac {
namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr int kSlots = 32;       // QMF slots of a frame: 16 time slots of 2 QMF samples
constexpr int kHfGen = 8;        // slots of low band the generator keeps from the frame before
constexpr int kHfAdj = 2;        // slots by which the adjusted high band lags the newest low band slot
constexpr int kStored = kSlots + kHfGen;
constexpr int kMaxEnvelopes = 5;
constexpr int kMaxNoiseEnvelopes = 2;
constexpr int kMaxBands = 48;    // envelope bands at high resolution
constexpr int kMaxNoiseBands = 5;
constexpr int kMaxPatches = 5;
constexpr int kMaxLimiterBands = kMaxBands / 2 + kMaxPatches + 2;
constexpr int kSmoothing = 4;    // earlier slots the gain smoothing filter looks at
constexpr float kLevelScale = 32768.0f;  // the envelope's energies are those of 16-bit samples

int nearest(double v) { return static_cast<int>(std::floor(v + 0.5)); }

// ----------------------------------------------------------------------------------------- header and bands

struct Header {
    int ampRes = 0, startFreq = 0, stopFreq = 0, xoverBand = 0;
    int freqScale = 2, alterScale = 1, noiseBands = 2;
    int limiterBands = 2, limiterGains = 2, interpolFreq = 1, smoothingMode = 1;

    /** Whether going from [o] to this header changes the band tables, which restarts the tool. */
    bool resets(const Header &o) const {
        return startFreq != o.startFreq || stopFreq != o.stopFreq || xoverBand != o.xoverBand ||
            freqScale != o.freqScale || alterScale != o.alterScale || noiseBands != o.noiseBands;
    }
};

/** The band tables a header stands for. All borders are QMF band numbers. */
struct Bands {
    int k0 = 0, kx = 0, m = 0;
    int masterCount = 0, master[65];
    int highCount = 0, high[kMaxBands + 1];
    int lowCount = 0, low[kMaxBands / 2 + 2];
    int noiseCount = 0, noise[kMaxNoiseBands + 1];
    int limiterCount = 0, limiter[kMaxLimiterBands + 1];
    int patchCount = 0, patchBands[kMaxPatches + 1], patchStart[kMaxPatches + 1];
};

/** The master table, 4.6.18.3.2. False when the header asks for a table the standard does not allow. */
bool masterTable(const Header &h, int rate, Bands &b) {
    static const int8_t kOffsets[6][16] = {
        {-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7},
        {-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13},
        {-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16},
        {-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16},
        {-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20},
        {-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24},
    };
    const double startHz = rate < 32000 ? 3000.0 : rate < 64000 ? 4000.0 : 5000.0;
    const int startMin = nearest(startHz * 128.0 / rate), stopMin = nearest(2.0 * startHz * 128.0 / rate);
    const int row =
        rate <= 16000 ? 0 : rate <= 22050 ? 1 : rate <= 24000 ? 2 : rate <= 32000 ? 3 : rate <= 64000 ? 4 : 5;
    const int k0 = startMin + kOffsets[row][h.startFreq];
    int k2;
    if (h.stopFreq < 14) {
        if (stopMin < 1 || stopMin > 64) return false;
        int steps[13];
        for (int p = 0; p < 13; ++p) {
            steps[p] = nearest(stopMin * std::pow(64.0 / stopMin, (p + 1) / 13.0)) -
                nearest(stopMin * std::pow(64.0 / stopMin, p / 13.0));
        }
        std::sort(steps, steps + 13);
        k2 = stopMin;
        for (int p = 0; p < h.stopFreq; ++p) k2 += steps[p];
    } else {
        k2 = h.stopFreq == 14 ? 2 * k0 : 3 * k0;
    }
    k2 = std::min(k2, 64);
    const int widest = rate >= 48000 ? 32 : rate >= 44100 ? 35 : 48;
    if (k0 < 1 || k2 <= k0 || k2 - k0 > widest) return false;

    int widths[64], count = 0;
    if (h.freqScale == 0) {
        const int dk = h.alterScale ? 2 : 1;
        count = h.alterScale ? 2 * nearest((k2 - k0) / 4.0) : 2 * ((k2 - k0) / 2);
        if (count < 1 || count > 63) return false;
        for (int k = 0; k < count; ++k) widths[k] = dk;
        int diff = k2 - (k0 + count * dk);
        // What the even band count leaves over is spread one band at a time, from the top down or the bottom up.
        int k = diff < 0 ? 0 : count - 1;
        const int step = diff < 0 ? 1 : -1;
        while (diff != 0 && k >= 0 && k < count) {
            widths[k] -= step;
            k += step;
            diff += step;
        }
        if (diff != 0) return false;
    } else {
        const int bands = h.freqScale == 1 ? 12 : h.freqScale == 2 ? 10 : 8;
        const double warp = h.alterScale ? 1.3 : 1.0;
        const bool twoRegions = static_cast<double>(k2) / k0 > 2.2449;
        const int k1 = twoRegions ? 2 * k0 : k2;
        const int count0 = 2 * nearest(bands * std::log2(static_cast<double>(k1) / k0) / 2.0);
        if (count0 < 1 || count0 > 63) return false;
        const double ratio0 = static_cast<double>(k1) / k0;
        for (int k = 0; k < count0; ++k) {
            widths[k] = nearest(k0 * std::pow(ratio0, static_cast<double>(k + 1) / count0)) -
                nearest(k0 * std::pow(ratio0, static_cast<double>(k) / count0));
        }
        std::sort(widths, widths + count0);
        count = count0;
        if (twoRegions) {
            const int count1 = 2 * nearest(bands * std::log2(static_cast<double>(k2) / k1) / (2.0 * warp));
            if (count1 < 1 || count0 + count1 > 63) return false;
            int *upper = widths + count0;
            const double ratio1 = static_cast<double>(k2) / k1;
            for (int k = 0; k < count1; ++k) {
                upper[k] = nearest(k1 * std::pow(ratio1, static_cast<double>(k + 1) / count1)) -
                    nearest(k1 * std::pow(ratio1, static_cast<double>(k) / count1));
            }
            std::sort(upper, upper + count1);
            // The first band of the upper region must not be narrower than the last of the lower one.
            if (upper[0] < widths[count0 - 1]) {
                int change = widths[count0 - 1] - upper[0];
                change = std::min(change, (upper[count1 - 1] - upper[0]) / 2);
                upper[0] += change;
                upper[count1 - 1] -= change;
                std::sort(upper, upper + count1);
            }
            count += count1;
        }
    }
    b.k0 = k0;
    b.masterCount = count;
    b.master[0] = k0;
    for (int k = 0; k < count; ++k) {
        if (widths[k] < 1) return false;
        b.master[k + 1] = b.master[k] + widths[k];
    }
    return b.master[count] <= 64;
}

/** The tables derived from the master table: 4.6.18.3.2, the patches of 4.6.18.6.3, the limiter of 4.6.18.7. */
bool derivedTables(const Header &h, int rate, Bands &b) {
    b.highCount = b.masterCount - h.xoverBand;
    if (b.highCount < 1 || b.highCount > kMaxBands) return false;
    for (int k = 0; k <= b.highCount; ++k) b.high[k] = b.master[k + h.xoverBand];
    b.kx = b.high[0];
    b.m = b.high[b.highCount] - b.kx;
    if (b.kx > 32 || b.kx + b.m > 64 || b.m < 1) return false;
    const int odd = b.highCount & 1;
    b.lowCount = b.highCount / 2 + odd;
    b.low[0] = b.high[0];
    for (int k = 1; k <= b.lowCount; ++k) b.low[k] = b.high[2 * k - odd];

    const int k2 = b.master[b.masterCount];
    b.noiseCount = std::max(1, nearest(h.noiseBands * std::log2(static_cast<double>(k2) / b.kx)));
    if (b.noiseCount > kMaxNoiseBands) return false;
    b.noise[0] = b.low[0];
    for (int k = 1, i = 0; k <= b.noiseCount; ++k) {
        i += (b.lowCount - i) / (b.noiseCount + 1 - k);
        b.noise[k] = b.low[i];
    }

    // The patches: which stretch of the low band is copied to which stretch of the high band.
    int msb = b.k0, usb = b.kx, target = b.masterCount;
    const int goal = nearest(2.048e6 / rate);
    if (goal < b.kx + b.m) {
        target = 0;
        for (int i = 0; i <= b.masterCount && b.master[i] < goal; ++i) target = i + 1;
        target = std::min(target, b.masterCount);
    }
    b.patchCount = 0;
    int sb = 0;
    for (int round = 0;; ++round) {
        if (round > 64) return false;
        int oddStart = 0;
        for (int j = target;; --j) {
            if (j < 0) return false;
            sb = b.master[j];
            oddStart = (sb - 2 + b.k0) & 1;
            if (sb <= b.k0 - 1 + msb - oddStart) break;
        }
        if (b.patchCount >= kMaxPatches) return false;
        b.patchBands[b.patchCount] = std::max(sb - usb, 0);
        b.patchStart[b.patchCount] = b.k0 - oddStart - b.patchBands[b.patchCount];
        if (b.patchBands[b.patchCount] > 0) {
            if (b.patchStart[b.patchCount] < 0) return false;
            usb = sb;
            msb = sb;
            ++b.patchCount;
        } else {
            msb = b.kx;
        }
        if (b.master[target] - sb < 3) target = b.masterCount;
        if (sb == b.kx + b.m) break;
    }
    if (b.patchCount > 1 && b.patchBands[b.patchCount - 1] < 3) --b.patchCount;
    if (b.patchCount < 1) return false;

    // The limiter bands: the low resolution table, cut at the patch borders, with too narrow bands merged.
    if (h.limiterBands == 0) {
        b.limiter[0] = b.low[0];
        b.limiter[1] = b.low[b.lowCount];
        b.limiterCount = 1;
        return true;
    }
    static const double kPerOctave[3] = {1.2, 2.0, 3.0};
    int borders[kMaxPatches + 1];
    borders[0] = b.kx;
    for (int k = 1; k <= b.patchCount; ++k) borders[k] = borders[k - 1] + b.patchBands[k - 1];
    const auto isBorder = [&](int value) {
        for (int k = 0; k <= b.patchCount; ++k) if (borders[k] == value) return true;
        return false;
    };
    int table[kMaxLimiterBands + 1], last = b.lowCount + b.patchCount - 1;
    for (int k = 0; k <= b.lowCount; ++k) table[k] = b.low[k];
    for (int k = 1; k < b.patchCount; ++k) table[b.lowCount + k] = borders[k];
    std::sort(table, table + last + 1);
    const auto remove = [&](int at) {
        for (int k = at; k < last; ++k) table[k] = table[k + 1];
        --last;
    };
    for (int k = 1; k <= last;) {
        const double octaves = std::log2(static_cast<double>(table[k]) / table[k - 1]);
        if (octaves * kPerOctave[h.limiterBands - 1] >= 0.49) { ++k; continue; }
        if (table[k] == table[k - 1] || !isBorder(table[k])) remove(k);
        else if (!isBorder(table[k - 1])) remove(k - 1);
        else ++k;
    }
    if (last < 1) return false;
    b.limiterCount = last;
    for (int k = 0; k <= last; ++k) b.limiter[k] = table[k];
    return true;
}

// ------------------------------------------------------------------------------------------ one frame's data

/** The time grid of a frame's envelopes, in time slots (two QMF slots each). */
struct Grid {
    int envelopes = 1, noiseEnvelopes = 1;
    int border[kMaxEnvelopes + 1] = {0, 16};
    int noiseBorder[kMaxNoiseEnvelopes + 1] = {0, 16};
    int highResolution[kMaxEnvelopes] = {};
    int transient = -1;  // l_A: the envelope a transient starts, or -1
    int ampRes = 0;
};

/** What the bitstream says about one channel in one frame, dequantised. */
struct FrameData {
    Grid grid;
    int inverseFiltering[kMaxNoiseBands] = {};
    bool harmonic[kMaxBands] = {};
    float energy[kMaxEnvelopes][kMaxBands] = {};
    float noise[kMaxNoiseEnvelopes][kMaxNoiseBands] = {};
};

/** The quantised values of a channel's last envelope and noise floor, which the next frame's deltas build on. */
struct DeltaState {
    int envelope[kMaxBands] = {};
    int noise[kMaxNoiseBands] = {};
    int highResolution = 0;
};

/** One channel's values while a frame is read: as integers, before the two channels are uncoupled. */
struct Raw {
    int deltaEnvelope[kMaxEnvelopes], deltaNoise[kMaxNoiseEnvelopes];
    int envelope[kMaxEnvelopes][kMaxBands];
    int noise[kMaxNoiseEnvelopes][kMaxNoiseBands];
};

struct Codes {
    HuffTable timeEnv15{SBR_T_HUFFMAN_ENV_1_5DB, SBR_T_HUFFMAN_ENV_1_5DB_COUNT};
    HuffTable freqEnv15{SBR_F_HUFFMAN_ENV_1_5DB, SBR_F_HUFFMAN_ENV_1_5DB_COUNT};
    HuffTable timeBal15{SBR_T_HUFFMAN_ENV_BAL_1_5DB, SBR_T_HUFFMAN_ENV_BAL_1_5DB_COUNT};
    HuffTable freqBal15{SBR_F_HUFFMAN_ENV_BAL_1_5DB, SBR_F_HUFFMAN_ENV_BAL_1_5DB_COUNT};
    HuffTable timeEnv30{SBR_T_HUFFMAN_ENV_3_0DB, SBR_T_HUFFMAN_ENV_3_0DB_COUNT};
    HuffTable freqEnv30{SBR_F_HUFFMAN_ENV_3_0DB, SBR_F_HUFFMAN_ENV_3_0DB_COUNT};
    HuffTable timeBal30{SBR_T_HUFFMAN_ENV_BAL_3_0DB, SBR_T_HUFFMAN_ENV_BAL_3_0DB_COUNT};
    HuffTable freqBal30{SBR_F_HUFFMAN_ENV_BAL_3_0DB, SBR_F_HUFFMAN_ENV_BAL_3_0DB_COUNT};
    HuffTable timeNoise30{SBR_T_HUFFMAN_NOISE_3_0DB, SBR_T_HUFFMAN_NOISE_3_0DB_COUNT};
    HuffTable timeNoiseBal30{SBR_T_HUFFMAN_NOISE_BAL_3_0DB, SBR_T_HUFFMAN_NOISE_BAL_3_0DB_COUNT};
};

const Codes &codes() {
    static const Codes instance;
    return instance;
}

/** sbr_grid() and the borders it stands for, 4.6.18.3.3. */
bool readGrid(BitReader &bits, int headerAmpRes, Grid &g) {
    const int frameClass = static_cast<int>(bits.read(2));
    int lead = 0, trail = 16, leadCount = 0, trailCount = 0, pointer = 0;
    int leadStep[4] = {}, trailStep[4] = {};
    g.ampRes = headerAmpRes;
    if (frameClass == 0) {  // FIXFIX
        g.envelopes = 1 << bits.read(2);
        if (g.envelopes > 4) return false;
        if (g.envelopes == 1) g.ampRes = 0;
        const int resolution = static_cast<int>(bits.read(1));
        for (int e = 0; e < g.envelopes; ++e) g.highResolution[e] = resolution;
        leadCount = g.envelopes - 1;
        for (int e = 0; e < leadCount; ++e) leadStep[e] = 16 / g.envelopes;
    } else {
        if (frameClass != 1) lead = static_cast<int>(bits.read(2));        // VARFIX, VARVAR
        if (frameClass != 2) trail = 16 + static_cast<int>(bits.read(2));  // FIXVAR, VARVAR
        if (frameClass != 1) leadCount = static_cast<int>(bits.read(2));
        if (frameClass != 2) trailCount = static_cast<int>(bits.read(2));
        g.envelopes = leadCount + trailCount + 1;
        if (g.envelopes > (frameClass == 3 ? 5 : 4)) return false;
        for (int e = 0; e < leadCount; ++e) leadStep[e] = 2 * static_cast<int>(bits.read(2)) + 2;
        for (int e = 0; e < trailCount; ++e) trailStep[e] = 2 * static_cast<int>(bits.read(2)) + 2;
        int pointerBits = 0;
        while ((1 << pointerBits) < g.envelopes + 1) ++pointerBits;
        pointer = static_cast<int>(bits.read(pointerBits));
        if (pointer > g.envelopes + 1) return false;
        for (int e = 0; e < g.envelopes; ++e) {
            g.highResolution[frameClass == 1 ? g.envelopes - 1 - e : e] = static_cast<int>(bits.read(1));
        }
    }
    g.border[0] = lead;
    g.border[g.envelopes] = trail;
    for (int e = 1; e <= leadCount; ++e) g.border[e] = g.border[e - 1] + leadStep[e - 1];
    for (int e = g.envelopes - 1; e > leadCount; --e) g.border[e] = g.border[e + 1] - trailStep[g.envelopes - 1 - e];
    for (int e = 0; e < g.envelopes; ++e) if (g.border[e + 1] <= g.border[e]) return false;

    g.noiseEnvelopes = g.envelopes > 1 ? 2 : 1;
    g.noiseBorder[0] = g.border[0];
    g.noiseBorder[g.noiseEnvelopes] = g.border[g.envelopes];
    if (g.noiseEnvelopes == 2) {
        int middle;
        if (frameClass == 0) middle = g.envelopes / 2;
        else if (frameClass == 2) middle = pointer == 0 ? 1 : pointer == 1 ? g.envelopes - 1 : pointer - 1;
        else middle = pointer > 1 ? g.envelopes + 1 - pointer : g.envelopes - 1;
        if (middle < 1 || middle >= g.envelopes) return false;
        g.noiseBorder[1] = g.border[middle];
    }
    if (frameClass == 0) g.transient = -1;
    else if (frameClass == 2) g.transient = pointer > 1 ? pointer - 1 : -1;
    else g.transient = pointer == 0 ? -1 : g.envelopes + 1 - pointer;
    return !bits.overrun();
}

/** Reads the envelopes of one channel as quantiser steps; [balance] for the second channel of a coupled pair. */
bool readEnvelopes(BitReader &bits, const Bands &b, const Grid &g, bool balance, const DeltaState &before, Raw &raw) {
    const Codes &c = codes();
    const HuffTable &timeCode =
        balance ? (g.ampRes ? c.timeBal30 : c.timeBal15) : (g.ampRes ? c.timeEnv30 : c.timeEnv15);
    const HuffTable &freqCode =
        balance ? (g.ampRes ? c.freqBal30 : c.freqBal15) : (g.ampRes ? c.freqEnv30 : c.freqEnv15);
    const int startBits = (balance ? 5 : 6) + (g.ampRes ? 0 : 1);
    const int scale = balance ? 2 : 1;
    const int limit = balance ? (g.ampRes ? 24 : 48) : (g.ampRes ? 63 : 127);
    for (int e = 0; e < g.envelopes; ++e) {
        const int high = g.highResolution[e], count = high ? b.highCount : b.lowCount;
        int *now = raw.envelope[e];
        if (!raw.deltaEnvelope[e]) {
            now[0] = scale * static_cast<int>(bits.read(startBits));
            for (int k = 1; k < count; ++k) {
                const int16_t *delta = freqCode.decode(bits);
                if (!delta) return false;
                now[k] = now[k - 1] + scale * delta[0];
            }
        } else {
            const int *old = e ? raw.envelope[e - 1] : before.envelope;
            const int oldHigh = e ? g.highResolution[e - 1] : before.highResolution;
            for (int k = 0; k < count; ++k) {
                const int16_t *delta = timeCode.decode(bits);
                if (!delta) return false;
                // The envelope before may be on the other band table: take its band that lies over this one.
                int from = k;
                if (high && !oldHigh) {
                    from = 0;
                    while (from + 1 < b.lowCount && b.low[from + 1] <= b.high[k]) ++from;
                } else if (!high && oldHigh) {
                    from = 0;
                    while (from + 1 < b.highCount && b.high[from] < b.low[k]) ++from;
                }
                now[k] = old[from] + scale * delta[0];
            }
        }
        for (int k = 0; k < count; ++k) if (now[k] < 0 || now[k] > limit) return false;
    }
    return !bits.overrun();
}

bool readNoise(BitReader &bits, const Bands &b, const Grid &g, bool balance, const DeltaState &before, Raw &raw) {
    const Codes &c = codes();
    const HuffTable &timeCode = balance ? c.timeNoiseBal30 : c.timeNoise30;
    const HuffTable &freqCode = balance ? c.freqBal30 : c.freqEnv30;
    const int scale = balance ? 2 : 1, limit = balance ? 24 : 30;
    for (int e = 0; e < g.noiseEnvelopes; ++e) {
        int *now = raw.noise[e];
        const int *old = e ? raw.noise[e - 1] : before.noise;
        for (int k = 0; k < b.noiseCount; ++k) {
            if (!raw.deltaNoise[e] && k == 0) {
                now[0] = scale * static_cast<int>(bits.read(5));
                continue;
            }
            const int16_t *delta = (raw.deltaNoise[e] ? timeCode : freqCode).decode(bits);
            if (!delta) return false;
            now[k] = (raw.deltaNoise[e] ? old[k] : now[k - 1]) + scale * delta[0];
        }
        for (int k = 0; k < b.noiseCount; ++k) if (now[k] < 0 || now[k] > limit) return false;
    }
    return !bits.overrun();
}

void readDirections(BitReader &bits, const Grid &g, Raw &raw) {
    for (int e = 0; e < g.envelopes; ++e) raw.deltaEnvelope[e] = static_cast<int>(bits.read(1));
    for (int e = 0; e < g.noiseEnvelopes; ++e) raw.deltaNoise[e] = static_cast<int>(bits.read(1));
}

void readHarmonics(BitReader &bits, const Bands &b, FrameData &f) {
    std::memset(f.harmonic, 0, sizeof(f.harmonic));
    if (!bits.read(1)) return;
    for (int k = 0; k < b.highCount; ++k) f.harmonic[k] = bits.read(1) != 0;
}

void remember(const Bands &b, const Grid &g, const Raw &raw, DeltaState &state) {
    const int last = g.envelopes - 1;
    state.highResolution = g.highResolution[last];
    const int count = state.highResolution ? b.highCount : b.lowCount;
    std::memcpy(state.envelope, raw.envelope[last], sizeof(int) * count);
    std::memcpy(state.noise, raw.noise[g.noiseEnvelopes - 1], sizeof(int) * b.noiseCount);
}

/** Quantiser steps to energies, 4.6.18.3.5, for a channel that is coded by itself. */
void dequantise(const Bands &b, const Raw &raw, FrameData &f) {
    const Grid &g = f.grid;
    const float perStep = g.ampRes ? 1.0f : 0.5f;
    for (int e = 0; e < g.envelopes; ++e) {
        const int count = g.highResolution[e] ? b.highCount : b.lowCount;
        for (int k = 0; k < count; ++k) f.energy[e][k] = 64.0f * std::exp2(raw.envelope[e][k] * perStep);
    }
    for (int e = 0; e < g.noiseEnvelopes; ++e) {
        for (int k = 0; k < b.noiseCount; ++k) f.noise[e][k] = std::exp2(6.0f - static_cast<float>(raw.noise[e][k]));
    }
}

/** The same for a coupled pair: the first channel carries the level of both, the second their balance. */
void dequantiseCoupled(const Bands &b, const Raw &level, const Raw &balance, FrameData &left, FrameData &right) {
    const Grid &g = left.grid;
    const float perStep = g.ampRes ? 1.0f : 0.5f;
    for (int e = 0; e < g.envelopes; ++e) {
        const int count = g.highResolution[e] ? b.highCount : b.lowCount;
        for (int k = 0; k < count; ++k) {
            const float sum = 64.0f * std::exp2(level.envelope[e][k] * perStep + 1.0f);
            const float ratio = std::exp2(12.0f - balance.envelope[e][k] * perStep);
            left.energy[e][k] = sum / (1.0f + ratio);
            right.energy[e][k] = left.energy[e][k] * ratio;
        }
    }
    for (int e = 0; e < g.noiseEnvelopes; ++e) {
        for (int k = 0; k < b.noiseCount; ++k) {
            const float sum = std::exp2(6.0f - static_cast<float>(level.noise[e][k]) + 1.0f);
            const float ratio = std::exp2(12.0f - static_cast<float>(balance.noise[e][k]));
            left.noise[e][k] = sum / (1.0f + ratio);
            right.noise[e][k] = left.noise[e][k] * ratio;
        }
    }
}

// ------------------------------------------------------------------------------------------------- QMF bank

struct QmfTables {
    float analysis[32][64][2];   // 2 exp(i pi/64 (k + 1/2)(2n - 1/2))
    float synthesis[128][64][2]; // 1/64 exp(i pi/128 (k + 1/2)(2n - 255))
    QmfTables() {
        for (int k = 0; k < 32; ++k) {
            for (int n = 0; n < 64; ++n) {
                const double angle = kPi / 64.0 * (k + 0.5) * (2 * n - 0.5);
                analysis[k][n][0] = static_cast<float>(2.0 * std::cos(angle));
                analysis[k][n][1] = static_cast<float>(2.0 * std::sin(angle));
            }
        }
        for (int n = 0; n < 128; ++n) {
            for (int k = 0; k < 64; ++k) {
                const double angle = kPi / 128.0 * (k + 0.5) * (2 * n - 255);
                synthesis[n][k][0] = static_cast<float>(std::cos(angle) / 64.0);
                synthesis[n][k][1] = static_cast<float>(std::sin(angle) / 64.0);
            }
        }
    }
};

const QmfTables &qmfTables() {
    static const QmfTables instance;
    return instance;
}

/** 32 new samples to one slot of 32 complex bands, 4.6.18.4.1. */
void analyseSlot(float *history, const float *in, Cplx *out) {
    const QmfTables &t = qmfTables();
    std::memmove(history + 32, history, sizeof(float) * 288);
    for (int n = 0; n < 32; ++n) history[31 - n] = in[n] * kLevelScale;
    float folded[64];
    for (int n = 0; n < 64; ++n) {
        float sum = 0.0f;
        for (int j = 0; j < 5; ++j) sum += history[n + 64 * j] * SBR_QMF_C[2 * (n + 64 * j)];
        folded[n] = sum;
    }
    for (int k = 0; k < 32; ++k) {
        float re = 0.0f, im = 0.0f;
        for (int n = 0; n < 64; ++n) {
            re += folded[n] * t.analysis[k][n][0];
            im += folded[n] * t.analysis[k][n][1];
        }
        out[k] = {re, im};
    }
}

/** One slot of 64 complex bands to 64 samples, 4.6.18.4.2. */
void synthesiseSlot(float *history, const Cplx *in, float *out) {
    const QmfTables &t = qmfTables();
    std::memmove(history + 128, history, sizeof(float) * 1152);
    for (int n = 0; n < 128; ++n) {
        float sum = 0.0f;
        for (int k = 0; k < 64; ++k) sum += in[k].re * t.synthesis[n][k][0] - in[k].im * t.synthesis[n][k][1];
        history[n] = sum;
    }
    for (int k = 0; k < 64; ++k) {
        float sum = 0.0f;
        for (int n = 0; n < 5; ++n) {
            sum += history[256 * n + k] * SBR_QMF_C[128 * n + k];
            sum += history[256 * n + 192 + k] * SBR_QMF_C[128 * n + 64 + k];
        }
        out[k] = sum * (1.0f / kLevelScale);
    }
}

// -------------------------------------------------------------------------------------------- signal state

/** One channel's signal history. */
struct ChannelState {
    float analysis[320];
    float synthesis[1280];
    Cplx low[kStored][32];       // the low band; slot s of the frame is at s + kHfGen
    Cplx high[kStored][64];      // the adjusted high band by frame slot; what runs past the frame waits at 32..
    int tailEnd, tailKx, tailM;  // the slots at the start of the next frame the envelope of this frame still covers
    int lowBands;                // how many bands of the last frame's low band count
    float gain[kSmoothing][64], noiseLevel[kSmoothing][64];  // of the last slots, for smoothing
    bool smoothingPrimed;
    float chirp[kMaxNoiseBands];
    int inverseFiltering[kMaxNoiseBands];
    bool sine[64];               // bands with a sinusoid in the last envelope
    bool transientAtEnd;         // the last frame's transient pointed at its end border
    int noiseIndex, sineIndex;

    void clear() {
        std::memset(analysis, 0, sizeof(analysis));
        std::memset(synthesis, 0, sizeof(synthesis));
        std::memset(low, 0, sizeof(low));
        std::memset(high, 0, sizeof(high));
        tailEnd = tailKx = tailM = 0;
        lowBands = 32;
        std::memset(chirp, 0, sizeof(chirp));
        std::memset(inverseFiltering, 0, sizeof(inverseFiltering));
        restart();
    }
    /** What a change of band tables invalidates. */
    void restart() {
        std::memset(gain, 0, sizeof(gain));
        std::memset(noiseLevel, 0, sizeof(noiseLevel));
        smoothingPrimed = false;
        std::memset(sine, 0, sizeof(sine));
        transientAtEnd = false;
        noiseIndex = sineIndex = 0;
    }
};

/** High band generation, 4.6.18.6: each high band is a low band, flattened by a second order predictor. */
void generate(const Bands &b, const FrameData &f, ChannelState &c, Cplx (*made)[64]) {
    // The chirp factors: how much of the prediction is taken back, per noise band.
    static const float kNewChirp[4][4] = {  // [mode now][mode before]
        {0.0f, 0.6f, 0.0f, 0.0f}, {0.6f, 0.75f, 0.75f, 0.75f}, {0.9f, 0.9f, 0.9f, 0.9f}, {0.98f, 0.98f, 0.98f, 0.98f}};
    for (int q = 0; q < b.noiseCount; ++q) {
        const float fresh = kNewChirp[f.inverseFiltering[q]][c.inverseFiltering[q]];
        float value =
            fresh < c.chirp[q] ? 0.75f * fresh + 0.25f * c.chirp[q] : 0.90625f * fresh + 0.09375f * c.chirp[q];
        if (value < 0.015625f) value = 0.0f;
        if (value > 0.99609375f) value = 0.99609375f;
        c.chirp[q] = value;
        c.inverseFiltering[q] = f.inverseFiltering[q];
    }

    const int first = 2 * f.grid.border[0], end = 2 * f.grid.border[f.grid.envelopes];
    std::memset(made, 0, sizeof(Cplx) * 64 * kStored);
    int target = b.kx;
    for (int p = 0; p < b.patchCount; ++p) {
        for (int x = 0; x < b.patchBands[p]; ++x, ++target) {
            const int source = b.patchStart[p] + x;
            if (source < 0 || source >= 32 || target >= 64) continue;
            // The covariances of the low band with itself one and two slots back, over the frame and six slots.
            double r01re = 0, r01im = 0, r02re = 0, r02im = 0, r11 = 0, r12re = 0, r12im = 0, r22 = 0;
            for (int n = 0; n < kSlots + 6; ++n) {
                const Cplx x0 = c.low[n + 2][source], x1 = c.low[n + 1][source], x2 = c.low[n][source];
                r01re += x0.re * x1.re + x0.im * x1.im;
                r01im += x0.im * x1.re - x0.re * x1.im;
                r02re += x0.re * x2.re + x0.im * x2.im;
                r02im += x0.im * x2.re - x0.re * x2.im;
                r11 += x1.re * x1.re + x1.im * x1.im;
                r12re += x1.re * x2.re + x1.im * x2.im;
                r12im += x1.im * x2.re - x1.re * x2.im;
                r22 += x2.re * x2.re + x2.im * x2.im;
            }
            const double d = r22 * r11 - (r12re * r12re + r12im * r12im) / (1.0 + 1e-6);
            double a0re = 0, a0im = 0, a1re = 0, a1im = 0;
            if (d != 0.0) {
                a1re = (r01re * r12re - r01im * r12im - r02re * r11) / d;
                a1im = (r01re * r12im + r01im * r12re - r02im * r11) / d;
            }
            if (r11 != 0.0) {
                a0re = -(r01re + a1re * r12re + a1im * r12im) / r11;
                a0im = -(r01im + a1im * r12re - a1re * r12im) / r11;
            }
            if (a0re * a0re + a0im * a0im >= 16.0 || a1re * a1re + a1im * a1im >= 16.0) a0re = a0im = a1re = a1im = 0.0;

            int q = 0;
            while (q + 1 < b.noiseCount && b.noise[q + 1] <= target) ++q;
            const float bw = c.chirp[q], bw2 = bw * bw;
            const float c0re = static_cast<float>(a0re) * bw, c0im = static_cast<float>(a0im) * bw;
            const float c1re = static_cast<float>(a1re) * bw2, c1im = static_cast<float>(a1im) * bw2;
            for (int s = first; s < end; ++s) {
                const Cplx x0 = c.low[s + 2][source], x1 = c.low[s + 1][source], x2 = c.low[s][source];
                made[s][target].re = x0.re + c0re * x1.re - c0im * x1.im + c1re * x2.re - c1im * x2.im;
                made[s][target].im = x0.im + c0re * x1.im + c0im * x1.re + c1re * x2.im + c1im * x2.re;
            }
        }
    }
}

/** High band adjustment, 4.6.18.7: gains towards the transmitted envelope, plus the noise floor and sinusoids. */
void adjust(const Header &h, const Bands &b, const FrameData &f, ChannelState &c, const Cplx (*made)[64]) {
    static const float kLimiterGain[4] = {0.70795f, 1.0f, 1.41254f, 1.0e10f};
    static const float kSmooth[kSmoothing + 1] = {
        0.33333333333333f, 0.30150283239582f, 0.21816949906249f, 0.11516383427084f, 0.03183050093751f};
    const Grid &g = f.grid;
    const int kx = b.kx, m = b.m;
    const int transientBefore = c.transientAtEnd ? 0 : -1;
    bool sineNow[64] = {};

    for (int e = 0; e < g.envelopes; ++e) {
        const int *table = g.highResolution[e] ? b.high : b.low;
        const int tableCount = g.highResolution[e] ? b.highCount : b.lowCount;
        const int first = 2 * g.border[e], end = 2 * g.border[e + 1];
        const bool atTransient = e == g.transient || e == transientBefore;
        float wanted[64], floorRatio[64], present[64], sineLevel[64], noiseLevel[64], gain[64];
        bool sineBand[64] = {}, sineHere[64] = {};

        for (int i = 0; i < tableCount; ++i) {
            for (int k = table[i]; k < table[i + 1]; ++k) wanted[k - kx] = f.energy[e][i];
        }
        const int noiseEnvelope = g.noiseEnvelopes > 1 && g.border[e] >= g.noiseBorder[1] ? 1 : 0;
        for (int i = 0; i < b.noiseCount; ++i) {
            for (int k = b.noise[i]; k < b.noise[i + 1]; ++k) floorRatio[k - kx] = f.noise[noiseEnvelope][i];
        }
        // A sinusoid sits in the middle of its high resolution band; one that is new this frame starts at the
        // transient, an older one goes on from the frame's start.
        for (int i = 0; i < b.highCount; ++i) {
            if (!f.harmonic[i]) continue;
            const int centre = (b.high[i] + b.high[i + 1]) >> 1;
            sineHere[centre - kx] = e >= g.transient || c.sine[centre];
        }
        for (int i = 0; i < tableCount; ++i) {
            bool any = false;
            for (int k = table[i]; k < table[i + 1]; ++k) any = any || sineHere[k - kx];
            for (int k = table[i]; k < table[i + 1]; ++k) sineBand[k - kx] = any;
        }
        if (e == g.envelopes - 1) for (int k = 0; k < m; ++k) sineNow[k + kx] = sineHere[k];

        // The energy the generated high band has now.
        if (h.interpolFreq) {
            for (int k = 0; k < m; ++k) {
                float sum = 0.0f;
                for (int s = first; s < end; ++s) {
                    sum += made[s][k + kx].re * made[s][k + kx].re + made[s][k + kx].im * made[s][k + kx].im;
                }
                present[k] = sum / static_cast<float>(end - first);
            }
        } else {
            for (int i = 0; i < tableCount; ++i) {
                float sum = 0.0f;
                for (int k = table[i]; k < table[i + 1]; ++k) {
                    for (int s = first; s < end; ++s) {
                        sum += made[s][k].re * made[s][k].re + made[s][k].im * made[s][k].im;
                    }
                }
                sum /= static_cast<float>((end - first) * (table[i + 1] - table[i]));
                for (int k = table[i]; k < table[i + 1]; ++k) present[k - kx] = sum;
            }
        }

        for (int k = 0; k < m; ++k) {
            const float q = floorRatio[k];
            noiseLevel[k] = std::sqrt(wanted[k] * q / (1.0f + q));
            sineLevel[k] = sineHere[k] ? std::sqrt(wanted[k] / (1.0f + q)) : 0.0f;
            if (sineBand[k]) gain[k] = std::sqrt(wanted[k] / (1.0f + present[k]) * q / (1.0f + q));
            else gain[k] = std::sqrt(wanted[k] / ((1.0f + present[k]) * (1.0f + (atTransient ? 0.0f : q))));
        }
        // The limiter keeps a gain from running far above the average of its band; what that takes away from the
        // band's energy is then given back to all of the band alike, up to a bound.
        for (int i = 0; i < b.limiterCount; ++i) {
            const int from = b.limiter[i] - kx, to = b.limiter[i + 1] - kx;
            float sumWanted = 1.0e-12f, sumPresent = 1.0e-12f;
            for (int k = from; k < to; ++k) {
                sumWanted += wanted[k];
                sumPresent += present[k];
            }
            const float ceiling = std::min(std::sqrt(sumWanted / sumPresent) * kLimiterGain[h.limiterGains], 1.0e5f);
            float sumMade = 1.0e-12f;
            for (int k = from; k < to; ++k) {
                if (gain[k] > ceiling) {
                    noiseLevel[k] = noiseLevel[k] * ceiling / gain[k];
                    gain[k] = ceiling;
                }
                sumMade += present[k] * gain[k] * gain[k] + sineLevel[k] * sineLevel[k];
                if (sineLevel[k] == 0.0f && !atTransient) sumMade += noiseLevel[k] * noiseLevel[k];
            }
            const float boost = std::min(std::sqrt(sumWanted / sumMade), 1.584893192f);
            for (int k = from; k < to; ++k) {
                gain[k] *= boost;
                noiseLevel[k] *= boost;
                sineLevel[k] *= boost;
            }
        }

        if (!c.smoothingPrimed) {
            for (int n = 0; n < kSmoothing; ++n) {
                std::memcpy(c.gain[n], gain, sizeof(float) * m);
                std::memcpy(c.noiseLevel[n], noiseLevel, sizeof(float) * m);
            }
            c.smoothingPrimed = true;
        }
        const bool smooth = !h.smoothingMode && !atTransient;
        for (int s = first; s < end; ++s) {
            static const float kSineRe[4] = {1.0f, 0.0f, -1.0f, 0.0f}, kSineIm[4] = {0.0f, 1.0f, 0.0f, -1.0f};
            Cplx *out = c.high[s];
            for (int k = 0; k < m; ++k) {
                float gainNow = gain[k], noiseNow = noiseLevel[k];
                if (smooth) {
                    gainNow *= kSmooth[0];
                    noiseNow *= kSmooth[0];
                    for (int n = 1; n <= kSmoothing; ++n) {
                        gainNow += kSmooth[n] * c.gain[kSmoothing - n][k];
                        noiseNow += kSmooth[n] * c.noiseLevel[kSmoothing - n][k];
                    }
                }
                c.noiseIndex = (c.noiseIndex + 1) & 511;
                Cplx value = {gainNow * made[s][k + kx].re, gainNow * made[s][k + kx].im};
                if (sineLevel[k] != 0.0f) {
                    value.re += sineLevel[k] * kSineRe[c.sineIndex];
                    value.im += sineLevel[k] * kSineIm[c.sineIndex] * (((k + kx) & 1) ? -1.0f : 1.0f);
                } else if (!atTransient) {
                    value.re += noiseNow * SBR_NOISE[2 * c.noiseIndex];
                    value.im += noiseNow * SBR_NOISE[2 * c.noiseIndex + 1];
                }
                // The first slots may still belong to the last frame's final envelope.
                if (s >= c.tailEnd) out[k + kx] = value;
            }
            c.sineIndex = (c.sineIndex + 1) & 3;
            for (int n = 0; n + 1 < kSmoothing; ++n) {
                std::memcpy(c.gain[n], c.gain[n + 1], sizeof(float) * m);
                std::memcpy(c.noiseLevel[n], c.noiseLevel[n + 1], sizeof(float) * m);
            }
            std::memcpy(c.gain[kSmoothing - 1], gain, sizeof(float) * m);
            std::memcpy(c.noiseLevel[kSmoothing - 1], noiseLevel, sizeof(float) * m);
        }
    }
    std::memcpy(c.sine, sineNow, sizeof(c.sine));
    c.transientAtEnd = g.transient == g.envelopes;
}

// ------------------------------------------------------------------------------------------------ the tool

class SbrImpl final : public Sbr {
public:
    SbrImpl(int coreSampleRate, int channels) : rate_(2 * coreSampleRate), channels_(channels) {
        for (ChannelState &c : state_) c.clear();
        if (channels == 1) stereo_ = ParametricStereo::create();
    }

    bool parse(BitReader &bits, size_t payloadBits, bool crc) override {
        frameRead_ = false;
        const size_t start = bits.position();
        if (crc) bits.skip(10);
        if (bits.read(1)) {
            Header h;
            h.ampRes = static_cast<int>(bits.read(1));
            h.startFreq = static_cast<int>(bits.read(4));
            h.stopFreq = static_cast<int>(bits.read(4));
            h.xoverBand = static_cast<int>(bits.read(3));
            bits.read(2);
            const bool extra1 = bits.read(1) != 0, extra2 = bits.read(1) != 0;
            if (extra1) {
                h.freqScale = static_cast<int>(bits.read(2));
                h.alterScale = static_cast<int>(bits.read(1));
                h.noiseBands = static_cast<int>(bits.read(2));
            }
            if (extra2) {
                h.limiterBands = static_cast<int>(bits.read(2));
                h.limiterGains = static_cast<int>(bits.read(2));
                h.interpolFreq = static_cast<int>(bits.read(1));
                h.smoothingMode = static_cast<int>(bits.read(1));
            }
            if (bits.overrun()) return false;
            const bool tablesChange = !headerSeen_ || h.resets(header_) || h.limiterBands != header_.limiterBands;
            if (!headerSeen_ || h.resets(header_)) restart_ = true;
            header_ = h;
            headerSeen_ = true;
            if (tablesChange) {
                Bands fresh;
                bandsValid_ = masterTable(h, rate_, fresh) && derivedTables(h, rate_, fresh);
                if (bandsValid_) bands_ = fresh;
            }
        }
        if (!headerSeen_ || !bandsValid_) return false;

        // Read into copies, so that a frame that turns out damaged leaves no half-read state behind.
        FrameData frame[2];
        DeltaState delta[2] = {delta_[0], delta_[1]};
        if (!(channels_ == 1 ? readSingle(bits, frame, delta) : readPair(bits, frame, delta))) return false;
        if (!readExtension(bits)) return false;
        if (bits.overrun() || bits.position() - start > payloadBits) return false;
        for (int ch = 0; ch < channels_; ++ch) {
            frame_[ch] = frame[ch];
            delta_[ch] = delta[ch];
        }
        frameRead_ = true;
        return true;
    }

    int process(const float *const core[2], float *const out[2]) override {
        const bool active = frameRead_;
        frameRead_ = false;
        if (active && restart_) {
            for (ChannelState &c : state_) c.restart();
            restart_ = false;
        }
        // After a frame without usable data the deltas of the following frames have nothing to build on: the high
        // band stays off until the stream's next header, which starts it afresh.
        if (!active) {
            headerSeen_ = false;
            delta_[0] = delta_[1] = DeltaState();
        }
        for (int ch = 0; ch < channels_; ++ch) {
            ChannelState &c = state_[ch];
            std::memcpy(c.low, c.low + kSlots, sizeof(c.low[0]) * kHfGen);
            for (int s = 0; s < kSlots; ++s) analyseSlot(c.analysis, core[ch] + 32 * s, c.low[kHfGen + s]);
            // The low band of a frame ends where its high band began: what the core has above that is not to be
            // heard, also not when this frame, which still reads the last one's final slots, has its border higher.
            if (active) {
                for (int s = 0; s < kHfGen; ++s) {
                    for (int k = c.lowBands; k < 32; ++k) c.low[s][k] = {0.0f, 0.0f};
                }
            }
            c.lowBands = active ? bands_.kx : 32;
            // What the last frame's final envelope made beyond the frame's end opens this frame.
            std::memcpy(c.high, c.high + kSlots, sizeof(c.high[0]) * kHfGen);
            int first = c.tailEnd, end = kSlots;
            if (active) {
                generate(bands_, frame_[ch], c, made_);
                adjust(header_, bands_, frame_[ch], c, made_);
                first = std::max(first, 2 * frame_[ch].grid.border[0]);
                end = 2 * frame_[ch].grid.border[frame_[ch].grid.envelopes];
            } else {
                // The gains of the next frame with data have nothing to be smoothed with.
                c.smoothingPrimed = false;
            }
            for (int s = 0; s < kSlots; ++s) {
                Cplx *x = mixed_[s];
                const Cplx *low = c.low[s + kHfAdj];
                std::memset(x, 0, sizeof(Cplx) * 64);
                if (s < c.tailEnd) {
                    std::memcpy(x, low, sizeof(Cplx) * c.tailKx);
                    std::memcpy(x + c.tailKx, c.high[s] + c.tailKx, sizeof(Cplx) * c.tailM);
                } else if (active && s >= first && s < end) {
                    std::memcpy(x, low, sizeof(Cplx) * bands_.kx);
                    std::memcpy(x + bands_.kx, c.high[s] + bands_.kx, sizeof(Cplx) * bands_.m);
                } else {
                    std::memcpy(x, low, sizeof(Cplx) * 32);
                }
            }
            if (active) {
                c.tailEnd = std::max(end - kSlots, 0);
                c.tailKx = bands_.kx;
                c.tailM = bands_.m;
            } else {
                c.tailEnd = 0;
            }
            if (stereoSeen_) {
                // The mono element becomes two channels before the synthesis bank; the second channel's state is
                // free for the right one.
                stereo_->process(mixed_, c.low + kSlots + kHfAdj, mixed_, right_);
                for (int s = 0; s < kSlots; ++s) synthesiseSlot(state_[1].synthesis, right_[s], out[1] + 64 * s);
            }
            for (int s = 0; s < kSlots; ++s) synthesiseSlot(c.synthesis, mixed_[s], out[ch] + 64 * s);
        }
        return stereoSeen_ ? 2 : channels_;
    }

    bool parametricStereo() const override { return stereoSeen_; }

    void reset() override {
        for (ChannelState &c : state_) c.clear();
        if (stereo_) stereo_->reset();
        frameRead_ = false;
        // What comes next is another place in the stream. Its envelopes may be coded as differences to ones never
        // read, and built on those of the old place they come out many times too loud: as after a frame without
        // data, the high band waits for the stream's next header, which starts it afresh.
        headerSeen_ = false;
        delta_[0] = delta_[1] = DeltaState();
    }

private:
    bool readSingle(BitReader &bits, FrameData *frame, DeltaState *delta) {
        const Bands &b = bands_;
        Raw raw;
        if (bits.read(1)) bits.read(4);
        if (!readGrid(bits, header_.ampRes, frame[0].grid)) return false;
        readDirections(bits, frame[0].grid, raw);
        for (int q = 0; q < b.noiseCount; ++q) frame[0].inverseFiltering[q] = static_cast<int>(bits.read(2));
        if (!readEnvelopes(bits, b, frame[0].grid, false, delta[0], raw)) return false;
        if (!readNoise(bits, b, frame[0].grid, false, delta[0], raw)) return false;
        readHarmonics(bits, b, frame[0]);
        dequantise(b, raw, frame[0]);
        remember(b, frame[0].grid, raw, delta[0]);
        return !bits.overrun();
    }

    bool readPair(BitReader &bits, FrameData *frame, DeltaState *delta) {
        const Bands &b = bands_;
        Raw raw[2];
        if (bits.read(1)) bits.read(8);
        const bool coupled = bits.read(1) != 0;
        if (!readGrid(bits, header_.ampRes, frame[0].grid)) return false;
        if (coupled) frame[1].grid = frame[0].grid;
        else if (!readGrid(bits, header_.ampRes, frame[1].grid)) return false;
        readDirections(bits, frame[0].grid, raw[0]);
        readDirections(bits, frame[1].grid, raw[1]);
        for (int ch = 0; ch < 2; ++ch) {
            for (int q = 0; q < b.noiseCount; ++q) {
                frame[ch].inverseFiltering[q] =
                    coupled && ch == 1 ? frame[0].inverseFiltering[q] : static_cast<int>(bits.read(2));
            }
        }
        if (coupled) {
            if (!readEnvelopes(bits, b, frame[0].grid, false, delta[0], raw[0])) return false;
            if (!readNoise(bits, b, frame[0].grid, false, delta[0], raw[0])) return false;
            if (!readEnvelopes(bits, b, frame[1].grid, true, delta[1], raw[1])) return false;
            if (!readNoise(bits, b, frame[1].grid, true, delta[1], raw[1])) return false;
        } else {
            if (!readEnvelopes(bits, b, frame[0].grid, false, delta[0], raw[0])) return false;
            if (!readEnvelopes(bits, b, frame[1].grid, false, delta[1], raw[1])) return false;
            if (!readNoise(bits, b, frame[0].grid, false, delta[0], raw[0])) return false;
            if (!readNoise(bits, b, frame[1].grid, false, delta[1], raw[1])) return false;
        }
        readHarmonics(bits, b, frame[0]);
        readHarmonics(bits, b, frame[1]);
        if (coupled) {
            dequantiseCoupled(b, raw[0], raw[1], frame[0], frame[1]);
        } else {
            dequantise(b, raw[0], frame[0]);
            dequantise(b, raw[1], frame[1]);
        }
        remember(b, frame[0].grid, raw[0], delta[0]);
        remember(b, frame[1].grid, raw[1], delta[1]);
        return !bits.overrun();
    }

    /** The extended data after the envelopes: parametric stereo travels here. */
    bool readExtension(BitReader &bits) {
        if (!bits.read(1)) return true;
        int count = static_cast<int>(bits.read(4));
        if (count == 15) count += static_cast<int>(bits.read(8));
        const size_t end = bits.position() + static_cast<size_t>(count) * 8;
        while (bits.position() + 7 < end && !bits.overrun()) {
            // Parametric stereo is extension 2. After anything else, or damaged data, the rest is skipped.
            if (bits.read(2) != 2 || !stereo_ || !stereo_->parse(bits, end - bits.position())) break;
            stereoSeen_ = true;
        }
        if (bits.position() > end) return false;
        bits.skip(end - bits.position());
        return !bits.overrun();
    }

    const int rate_, channels_;
    Header header_;
    Bands bands_;
    bool headerSeen_ = false, bandsValid_ = false, restart_ = false, frameRead_ = false;
    FrameData frame_[2];
    DeltaState delta_[2];
    ChannelState state_[2];
    Cplx made_[kStored][64];   // the generated high band before adjustment
    Cplx mixed_[kSlots][64];   // low and high band together, as the synthesis bank takes them
    Cplx right_[kSlots][64];   // the second channel parametric stereo makes of a mono element
    std::unique_ptr<ParametricStereo> stereo_;
    bool stereoSeen_ = false;
};

}  // namespace

std::unique_ptr<Sbr> Sbr::create(int coreSampleRate, int channels) {
    if (coreSampleRate < 8000 || coreSampleRate > 48000 || channels < 1 || channels > 2) return nullptr;
    return std::unique_ptr<Sbr>(new SbrImpl(coreSampleRate, channels));
}

}  // namespace ljaac
