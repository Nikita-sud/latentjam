/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Parametric stereo (ISO/IEC 14496-3 subpart 8, section 8.6.4): the ps_data() syntax, the hybrid filterbank that
// splits the lowest QMF bands further, the decorrelator and the mixing of the mono signal and its decorrelated
// copy into two channels. Written from the standard. See lj_aac_ps.h.
#include "lj_aac_ps.h"

#include <algorithm>
#include <cmath>
#include <cstring>

#include "lj_aac_tables.h"

namespace ljaac {
namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr int kSlots = 32;
constexpr int kMaxEnvelopes = 5;      // four in the stream, and one that holds the last values to the frame's end
constexpr int kMaxBands = 34;         // stereo bands
constexpr int kMaxSub = 91;           // bands after the hybrid split: 32 + 59, or 10 + 61
constexpr int kHybridQmf = 5;         // QMF bands the hybrid filters may split
constexpr int kHybridTaps = 13;
constexpr int kHybridDelay = 6;        // slots the hybrid filters look ahead
constexpr int kLinks = 3;             // all-pass links of the decorrelator
constexpr int kLongDelay = 14;

/** The layout of the bands for 20 or 34 stereo bands. */
struct Layout {
    int bands;            // stereo bands
    int sub;              // bands after the hybrid split
    int hybridQmf;        // QMF bands that are split
    int hybridSub;        // bands the split makes of them
    int allpass;          // bands below this go through the all-pass chain
    int shortDelay;       // bands from this on are delayed by one slot only
    int decayCutoff;
    int phaseBands;
    int parameter[kMaxSub];   // stereo band of each band
    bool mirrored[kMaxSub];   // bands that lie at negative frequencies: their phase rotation is conjugated
    int qmfOf[kMaxSub];       // QMF band each band belongs to
    double centre[kMaxSub];   // centre frequency, in QMF bands
};

Layout makeLayout(bool wide) {
    Layout l = {};
    if (!wide) {
        static const int kParameter[10] = {1, 0, 0, 1, 2, 3, 4, 5, 6, 7};
        static const double kCentre[10] = {-3 / 8.0, -1 / 8.0, 1 / 8.0, 3 / 8.0, 5 / 8.0, 7 / 8.0, 5 / 4.0, 7 / 4.0,
            9 / 4.0, 11 / 4.0};
        static const int kQmf[10] = {0, 0, 0, 0, 0, 0, 1, 1, 2, 2};
        // QMF bands 3.. each on their own up to 8, then ever wider groups.
        static const int kUpper[12] = {3, 4, 5, 6, 7, 8, 9, 11, 14, 18, 23, 35};
        l.bands = 20; l.sub = 71; l.hybridQmf = 3; l.hybridSub = 10; l.allpass = 30; l.shortDelay = 42;
        l.decayCutoff = 10; l.phaseBands = 11;
        for (int k = 0; k < 10; ++k) {
            l.parameter[k] = kParameter[k];
            l.centre[k] = kCentre[k];
            l.qmfOf[k] = kQmf[k];
        }
        l.mirrored[0] = l.mirrored[1] = true;
        for (int k = 10; k < l.sub; ++k) {
            const int qmf = k - 10 + 3;
            int band = 8;
            for (int i = 0; i < 12; ++i) if (qmf >= kUpper[i]) band = 8 + i;
            l.parameter[k] = band;
            l.centre[k] = qmf + 0.5;
            l.qmfOf[k] = qmf;
        }
    } else {
        static const int kParameter[32] = {0, 1, 2, 3, 4, 5, 6, 6, 7, 2, 1, 0, 10, 10, 4, 5, 6, 7, 8, 9, 10, 11, 12, 9,
            14, 11, 12, 13, 14, 15, 16, 13};
        static const double kCentre[32] = {1 / 12.0, 3 / 12.0, 5 / 12.0, 7 / 12.0, 9 / 12.0, 11 / 12.0, 13 / 12.0,
            15 / 12.0, 17 / 12.0, -5 / 12.0, -3 / 12.0, -1 / 12.0, 17 / 8.0, 19 / 8.0, 5 / 8.0, 7 / 8.0, 9 / 8.0,
            11 / 8.0, 13 / 8.0, 15 / 8.0, 9 / 4.0, 11 / 4.0, 13 / 4.0, 7 / 4.0, 17 / 4.0, 11 / 4.0, 13 / 4.0, 15 / 4.0,
            17 / 4.0, 19 / 4.0, 21 / 4.0, 15 / 4.0};
        static const int kUpper[18] = {5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 21, 24, 27, 30, 33, 37, 41};
        l.bands = 34; l.sub = 91; l.hybridQmf = 5; l.hybridSub = 32; l.allpass = 50; l.shortDelay = 62;
        l.decayCutoff = 32; l.phaseBands = 17;
        for (int k = 0; k < 32; ++k) {
            l.parameter[k] = kParameter[k];
            l.centre[k] = kCentre[k];
            l.qmfOf[k] = k < 12 ? 0 : k < 20 ? 1 : 2 + (k - 20) / 4;
        }
        for (int k = 9; k <= 13; ++k) l.mirrored[k] = true;
        for (int k = 32; k < l.sub; ++k) {
            const int qmf = k - 32 + 5;
            int band = 16;
            for (int i = 0; i < 18; ++i) if (qmf >= kUpper[i]) band = 16 + i;
            l.parameter[k] = band;
            l.centre[k] = qmf + 0.5;
            l.qmfOf[k] = qmf;
        }
    }
    return l;
}

/** The hybrid filters of one QMF band: [count] bands, each 13 complex taps. */
struct HybridFilter {
    int count;
    float tap[12][kHybridTaps][2];
};

/** Band q of [count] is the prototype moved to the centre (q + 1/2) / count of the sampling rate. */
HybridFilter complexFilter(const float *half, int count) {
    HybridFilter f = {};
    f.count = count;
    for (int q = 0; q < count; ++q) {
        for (int n = 0; n < kHybridTaps; ++n) {
            const double g = half[n <= 6 ? n : 12 - n], angle = 2.0 * kPi / count * (q + 0.5) * (n - 6);
            f.tap[q][n][0] = static_cast<float>(g * std::cos(angle));
            f.tap[q][n][1] = static_cast<float>(g * std::sin(angle));
        }
    }
    return f;
}

/** The two real bands: the prototype as it is, and moved to half the sampling rate. */
HybridFilter realFilter(const float *half) {
    HybridFilter f = {};
    f.count = 2;
    for (int n = 0; n < kHybridTaps; ++n) {
        const float g = half[n <= 6 ? n : 12 - n];
        f.tap[0][n][0] = g;
        f.tap[1][n][0] = (n & 1) ? -g : g;
    }
    return f;
}

struct Tables {
    Layout layout[2] = {makeLayout(false), makeLayout(true)};
    HybridFilter narrow[3] = {complexFilter(PS_P8_13_20, 8), realFilter(PS_P2_13_20), realFilter(PS_P2_13_20)};
    HybridFilter wide[5] = {complexFilter(PS_P12_13_34, 12), complexFilter(PS_P8_13_34, 8),
        complexFilter(PS_P4_13_34, 4), complexFilter(PS_P4_13_34, 4), complexFilter(PS_P4_13_34, 4)};
    float linkPhase[2][kMaxSub][kLinks][2];  // the fractional delay of each all-pass link
    float entryPhase[2][kMaxSub][2];         // and of the chain's entry
    float decay[2][kMaxSub];
    float level[2][31];                      // amplitude ratio left to right of each IID index

    HuffTable iidFreq{PS_F_HUFF_IID_DEF, PS_F_HUFF_IID_DEF_COUNT}, iidTime{PS_T_HUFF_IID_DEF, PS_T_HUFF_IID_DEF_COUNT};
    HuffTable iidFineFreq{PS_F_HUFF_IID_FINE, PS_F_HUFF_IID_FINE_COUNT};
    HuffTable iidFineTime{PS_T_HUFF_IID_FINE, PS_T_HUFF_IID_FINE_COUNT};
    HuffTable iccFreq{PS_F_HUFF_ICC, PS_F_HUFF_ICC_COUNT}, iccTime{PS_T_HUFF_ICC, PS_T_HUFF_ICC_COUNT};
    HuffTable ipdFreq{PS_F_HUFF_IPD, PS_F_HUFF_IPD_COUNT}, ipdTime{PS_T_HUFF_IPD, PS_T_HUFF_IPD_COUNT};
    HuffTable opdFreq{PS_F_HUFF_OPD, PS_F_HUFF_OPD_COUNT}, opdTime{PS_T_HUFF_OPD, PS_T_HUFF_OPD_COUNT};

    Tables() {
        static const double kLinkDelay[kLinks] = {0.43, 0.75, 0.347};
        for (int w = 0; w < 2; ++w) {
            const Layout &l = layout[w];
            for (int k = 0; k < l.sub; ++k) {
                for (int m = 0; m < kLinks; ++m) {
                    linkPhase[w][k][m][0] = static_cast<float>(std::cos(-kPi * kLinkDelay[m] * l.centre[k]));
                    linkPhase[w][k][m][1] = static_cast<float>(std::sin(-kPi * kLinkDelay[m] * l.centre[k]));
                }
                entryPhase[w][k][0] = static_cast<float>(std::cos(-kPi * 0.39 * l.centre[k]));
                entryPhase[w][k][1] = static_cast<float>(std::sin(-kPi * 0.39 * l.centre[k]));
                decay[w][k] = k > l.decayCutoff ? std::max(0.0f, 1.0f - 0.05f * (k - l.decayCutoff)) : 1.0f;
            }
        }
        static const int kCoarse[15] = {-25, -18, -14, -10, -7, -4, -2, 0, 2, 4, 7, 10, 14, 18, 25};
        static const int kFine[31] = {-50, -45, -40, -35, -30, -25, -22, -19, -16, -13, -10, -8, -6, -4, -2, 0,
            2, 4, 6, 8, 10, 13, 16, 19, 22, 25, 30, 35, 40, 45, 50};
        for (int i = 0; i < 15; ++i) level[0][i] = static_cast<float>(std::pow(10.0, kCoarse[i] / 20.0));
        for (int i = 0; i < 31; ++i) level[1][i] = static_cast<float>(std::pow(10.0, kFine[i] / 20.0));
    }
};

const Tables &tables() {
    static const Tables instance;
    return instance;
}

// Parameters come for 10, 20 or 34 bands; these bring one count to another, as the standard's tables have it.

void spread10To20(const int8_t *in, int8_t *out) {
    for (int b = 9; b >= 0; --b) out[2 * b] = out[2 * b + 1] = in[b];
}

void map20To34(const int8_t *in, int8_t *out) {
    static const int8_t kFrom[34] = {0, -1, 1, 2, -1, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9, 10, 11, 12, 13, 14, 14, 15, 15,
        16, 16, 17, 17, 18, 18, 18, 18, 19, 19};
    int8_t v[34];
    for (int b = 0; b < 34; ++b) v[b] = kFrom[b] >= 0 ? in[kFrom[b]] : 0;
    v[1] = static_cast<int8_t>((in[0] + in[1]) / 2);
    v[4] = static_cast<int8_t>((in[2] + in[3]) / 2);
    std::memcpy(out, v, 34);
}

void map34To20(const int8_t *in, int8_t *out) {
    int8_t v[20];
    v[0] = static_cast<int8_t>((2 * in[0] + in[1]) / 3);
    v[1] = static_cast<int8_t>((in[1] + 2 * in[2]) / 3);
    v[2] = static_cast<int8_t>((2 * in[3] + in[4]) / 3);
    v[3] = static_cast<int8_t>((in[4] + 2 * in[5]) / 3);
    v[4] = static_cast<int8_t>((in[6] + in[7]) / 2);
    v[5] = static_cast<int8_t>((in[8] + in[9]) / 2);
    v[6] = in[10];
    v[7] = in[11];
    v[8] = static_cast<int8_t>((in[12] + in[13]) / 2);
    v[9] = static_cast<int8_t>((in[14] + in[15]) / 2);
    v[10] = in[16];
    v[11] = in[17];
    v[12] = in[18];
    v[13] = in[19];
    v[14] = static_cast<int8_t>((in[20] + in[21]) / 2);
    v[15] = static_cast<int8_t>((in[22] + in[23]) / 2);
    v[16] = static_cast<int8_t>((in[24] + in[25]) / 2);
    v[17] = static_cast<int8_t>((in[26] + in[27]) / 2);
    v[18] = static_cast<int8_t>((in[28] + in[29] + in[30] + in[31]) / 4);
    v[19] = static_cast<int8_t>((in[32] + in[33]) / 2);
    std::memcpy(out, v, 20);
}

/** [values] of [from] bands (10, 20 or 34) to [to] bands, in place; the array holds 34. */
void remap(int8_t *values, int from, int to) {
    if (from == to) return;
    if (from == 10) {
        spread10To20(values, values);
        from = 20;
    }
    if (from == 20 && to == 34) map20To34(values, values);
    if (from == 34) {
        map34To20(values, values);
        from = 20;
    }
    if (from == 20 && to == 10) for (int b = 0; b < 10; ++b) values[b] = values[2 * b];
}

/** The parameters of one envelope, as indices into the quantiser tables. */
struct Envelope {
    int8_t iid[kMaxBands], icc[kMaxBands], ipd[kMaxBands], opd[kMaxBands];
};

/** What the stream says about one frame, with every parameter on the frame's own count of bands. */
struct Frame {
    bool wide = false;       // 34 stereo bands, else 20
    bool fineLevels = false;
    bool mixingB = false;
    int envelopes = 1;
    int border[kMaxEnvelopes] = {kSlots - 1};  // the slot each envelope's values are reached at
    Envelope envelope[kMaxEnvelopes] = {};
};

struct Mix {
    Cplx h11[kMaxBands], h12[kMaxBands], h21[kMaxBands], h22[kMaxBands];
};

class PsImpl final : public ParametricStereo {
public:
    PsImpl() { reset(); }

    bool parse(BitReader &bits, size_t bitsLeft) override {
        const Tables &t = tables();
        const size_t start = bits.position();
        Stream s = stream_;
        if (bits.read(1)) {
            s.iid = bits.read(1) != 0;
            if (s.iid) s.iidMode = static_cast<int>(bits.read(3));
            s.icc = bits.read(1) != 0;
            if (s.icc) s.iccMode = static_cast<int>(bits.read(3));
            s.extension = bits.read(1) != 0;
            s.headerSeen = true;
            if (s.iidMode > 5 || s.iccMode > 5) return false;
        }
        if (!s.headerSeen) return false;
        const int iidBands = kBandCount[s.iidMode % 3], iccBands = kBandCount[s.iccMode % 3];
        const int phaseBands = kPhaseCount[s.iidMode % 3];
        const bool fine = s.iidMode >= 3;

        const bool variable = bits.read(1) != 0;
        const int choice = static_cast<int>(bits.read(2));
        static const int kFixedCount[4] = {0, 1, 2, 4};
        const int count = variable ? choice + 1 : kFixedCount[choice];
        int border[kMaxEnvelopes];
        for (int e = 0; e < count; ++e) {
            border[e] = variable ? static_cast<int>(bits.read(5)) : kSlots * (e + 1) / count - 1;
            if (e && border[e] <= border[e - 1]) return false;
        }

        // The values a delta in time builds on are those of the last envelope before, on its own band count.
        Envelope read[kMaxEnvelopes] = {};
        Envelope before = s.last;
        remap(before.iid, s.lastIidBands, iidBands);
        remap(before.icc, s.lastIccBands, iccBands);
        if (s.lastPhaseBands != phaseBands) {
            std::memset(before.ipd, 0, sizeof(before.ipd));
            std::memset(before.opd, 0, sizeof(before.opd));
        }
        if (s.iid) {
            const int limit = fine ? 15 : 7;
            for (int e = 0; e < count; ++e) {
                const bool time = bits.read(1) != 0;
                const HuffTable &code = fine ? (time ? t.iidFineTime : t.iidFineFreq) : (time ? t.iidTime : t.iidFreq);
                const int8_t *base = e ? read[e - 1].iid : before.iid;
                if (!readValues(bits, code, time, base, read[e].iid, iidBands, 0)) return false;
                for (int b = 0; b < iidBands; ++b) if (read[e].iid[b] < -limit || read[e].iid[b] > limit) return false;
            }
        }
        if (s.icc) {
            for (int e = 0; e < count; ++e) {
                const bool time = bits.read(1) != 0;
                const HuffTable &code = time ? t.iccTime : t.iccFreq;
                const int8_t *base = e ? read[e - 1].icc : before.icc;
                if (!readValues(bits, code, time, base, read[e].icc, iccBands, 0)) return false;
                for (int b = 0; b < iccBands; ++b) if (read[e].icc[b] < 0 || read[e].icc[b] > 7) return false;
            }
        }
        bool phases = false;
        if (s.extension) {
            int size = static_cast<int>(bits.read(4));
            if (size == 15) size += static_cast<int>(bits.read(8));
            const size_t end = bits.position() + static_cast<size_t>(size) * 8;
            while (bits.position() + 7 < end && !bits.overrun()) {
                if (bits.read(2) != 0) break;  // an extension this decoder does not know: the rest is skipped
                phases = bits.read(1) != 0;
                if (phases) {
                    for (int e = 0; e < count; ++e) {
                        bool time = bits.read(1) != 0;
                        if (!readValues(bits, time ? t.ipdTime : t.ipdFreq, time, e ? read[e - 1].ipd : before.ipd,
                                read[e].ipd, phaseBands, 7)) return false;
                        time = bits.read(1) != 0;
                        if (!readValues(bits, time ? t.opdTime : t.opdFreq, time, e ? read[e - 1].opd : before.opd,
                                read[e].opd, phaseBands, 7)) return false;
                    }
                }
                bits.read(1);
            }
            if (bits.position() > end) return false;
            bits.skip(end - bits.position());
        }
        if (bits.overrun() || bits.position() - start > bitsLeft) return false;

        // The frame is sound: it becomes the stream's state and the next frame to be rendered.
        Frame f;
        f.wide = (s.iid && iidBands == 34) || (s.icc && iccBands == 34);
        f.fineLevels = fine;
        f.mixingB = s.iccMode >= 3;
        if (count == 0) {
            // No envelope: the last values go on. Parameters that are switched off are neutral all the same.
            read[0] = before;
            if (!s.iid) std::memset(read[0].iid, 0, sizeof(read[0].iid));
            if (!s.icc) std::memset(read[0].icc, 0, sizeof(read[0].icc));
            phases = s.lastPhases;
            f.envelopes = 1;
            f.border[0] = kSlots - 1;
        } else {
            f.envelopes = count;
            std::memcpy(f.border, border, sizeof(int) * count);
            if (border[count - 1] < kSlots - 1) {
                read[count] = read[count - 1];
                f.border[count] = kSlots - 1;
                f.envelopes = count + 1;
            }
        }
        const int last = count ? count - 1 : 0;
        s.last = read[last];
        s.lastIidBands = iidBands;
        s.lastIccBands = iccBands;
        s.lastPhaseBands = phaseBands;
        s.lastPhases = phases;
        const int bands = f.wide ? 34 : 20;
        for (int e = 0; e < f.envelopes; ++e) {
            Envelope &v = f.envelope[e];
            v = read[e];
            remap(v.iid, iidBands, bands);
            remap(v.icc, iccBands, bands);
            // Values held over from a frame with the other step size may lie outside this frame's table.
            const int limit = fine ? 15 : 7;
            for (int b = 0; b < kMaxBands; ++b) {
                v.iid[b] = static_cast<int8_t>(std::min(std::max<int>(v.iid[b], -limit), limit));
                v.icc[b] = static_cast<int8_t>(std::min(std::max<int>(v.icc[b], 0), 7));
            }
            if (phases) {
                // Phases come for the lower half of the bands only.
                for (int b = phaseBands; b < kMaxBands; ++b) v.ipd[b] = v.opd[b] = 0;
                remap(v.ipd, iidBands, bands);
                remap(v.opd, iidBands, bands);
            } else {
                std::memset(v.ipd, 0, sizeof(v.ipd));
                std::memset(v.opd, 0, sizeof(v.opd));
            }
        }
        stream_ = s;
        frame_ = f;
        fresh_ = true;
        return true;
    }

    void process(const Cplx (*mono)[64], const Cplx (*ahead)[32], Cplx (*left)[64], Cplx (*right)[64]) override {
        const Tables &t = tables();
        if (!fresh_) {
            // A frame without new parameters holds the last ones.
            frame_.envelope[0] = frame_.envelope[frame_.envelopes - 1];
            frame_.envelopes = 1;
            frame_.border[0] = kSlots - 1;
        }
        fresh_ = false;
        const Frame &f = frame_;
        const int w = f.wide ? 1 : 0;
        const Layout &l = t.layout[w];
        if (f.wide != wide_) {
            // The other band layout: the decorrelator starts afresh and the last mixing moves to the new bands.
            clearDecorrelator();
            moveMix(f.wide);
            wide_ = f.wide;
        }

        // The hybrid split of the lowest QMF bands. Its filters are centred on the slot they stand for, which
        // takes six slots from before the frame and the six after it that the caller hands over.
        const HybridFilter *filters = f.wide ? t.wide : t.narrow;
        for (int p = 0; p < l.hybridQmf; ++p) {
            Cplx line[kSlots + kHybridTaps - 1];
            std::memcpy(line, hybridHistory_[p], sizeof(hybridHistory_[p]));
            for (int n = 0; n < kSlots; ++n) line[kHybridDelay + n] = mono[n][p];
            for (int n = 0; n < kHybridDelay; ++n) line[kHybridDelay + kSlots + n] = ahead[n][p];
            const HybridFilter &filter = filters[p];
            for (int n = 0; n < kSlots; ++n) {
                Cplx split[12];
                for (int q = 0; q < filter.count; ++q) {
                    float re = 0.0f, im = 0.0f;
                    for (int j = 0; j < kHybridTaps; ++j) {
                        const Cplx x = line[n + kHybridTaps - 1 - j];
                        re += filter.tap[q][j][0] * x.re - filter.tap[q][j][1] * x.im;
                        im += filter.tap[q][j][0] * x.im + filter.tap[q][j][1] * x.re;
                    }
                    split[q] = {re, im};
                }
                if (f.wide) {
                    const int base = p == 0 ? 0 : p == 1 ? 12 : 20 + 4 * (p - 2);
                    for (int q = 0; q < filter.count; ++q) sub_[base + q][n] = split[q];
                } else if (p == 0) {
                    // Eight bands become six: the two at negative frequencies first, the upper ones in pairs.
                    sub_[0][n] = split[6];
                    sub_[1][n] = split[7];
                    sub_[2][n] = split[0];
                    sub_[3][n] = split[1];
                    sub_[4][n] = {split[2].re + split[5].re, split[2].im + split[5].im};
                    sub_[5][n] = {split[3].re + split[4].re, split[3].im + split[4].im};
                } else if (p == 1) {
                    // An odd QMF band runs downwards in frequency.
                    sub_[6][n] = split[1];
                    sub_[7][n] = split[0];
                } else {
                    sub_[8][n] = split[0];
                    sub_[9][n] = split[1];
                }
            }
        }
        // [left] may be [mono]: everything that is needed of the input is copied before the output is written.
        for (int p = 0; p < kHybridQmf; ++p) {
            for (int n = 0; n < kHybridDelay; ++n) hybridHistory_[p][n] = mono[kSlots - kHybridDelay + n][p];
        }
        for (int k = l.hybridSub; k < l.sub; ++k) {
            const int qmf = l.qmfOf[k];
            for (int n = 0; n < kSlots; ++n) sub_[k][n] = mono[n][qmf];
        }

        decorrelate(l, w);
        mix(f, l);

        // Back to QMF bands: the split bands of each are summed.
        for (int n = 0; n < kSlots; ++n) {
            for (int p = 0; p < l.hybridQmf; ++p) left[n][p] = right[n][p] = {0.0f, 0.0f};
            for (int k = 0; k < l.sub; ++k) {
                const int qmf = l.qmfOf[k];
                if (k < l.hybridSub) {
                    left[n][qmf].re += sub_[k][n].re;
                    left[n][qmf].im += sub_[k][n].im;
                    right[n][qmf].re += side_[k][n].re;
                    right[n][qmf].im += side_[k][n].im;
                } else {
                    left[n][qmf] = sub_[k][n];
                    right[n][qmf] = side_[k][n];
                }
            }
        }
    }

    void reset() override {
        std::memset(hybridHistory_, 0, sizeof(hybridHistory_));
        clearDecorrelator();
        for (int b = 0; b < kMaxBands; ++b) {
            mix_.h11[b] = mix_.h12[b] = {1.0f, 0.0f};
            mix_.h21[b] = mix_.h22[b] = {0.0f, 0.0f};
            for (int age = 0; age < 2; ++age) ipdBefore_[age][b] = opdBefore_[age][b] = {1.0f, 0.0f};
        }
    }

private:
    static constexpr int kBandCount[3] = {10, 20, 34};
    static constexpr int kPhaseCount[3] = {5, 11, 17};

    /** What the stream's headers and its last envelope say. */
    struct Stream {
        bool headerSeen = false, iid = false, icc = false, extension = false;
        int iidMode = 0, iccMode = 0;
        Envelope last = {};
        int lastIidBands = 20, lastIccBands = 20, lastPhaseBands = 11;
        bool lastPhases = false;
    };

    /** One parameter of one envelope: deltas along the bands or against [before]. [mask] wraps phases around. */
    static bool readValues(BitReader &bits, const HuffTable &code, bool time, const int8_t *before, int8_t *now,
            int count, int mask) {
        for (int b = 0; b < count; ++b) {
            const int16_t *delta = code.decode(bits);
            if (!delta) return false;
            int value = delta[0] + (time ? before[b] : (b ? now[b - 1] : 0));
            if (mask) value &= mask;
            if (value < -64 || value > 64) return false;
            now[b] = static_cast<int8_t>(value);
        }
        return !bits.overrun();
    }

    void clearDecorrelator() {
        std::memset(entry_, 0, sizeof(entry_));
        std::memset(linkIn_, 0, sizeof(linkIn_));
        std::memset(linkOut_, 0, sizeof(linkOut_));
        std::memset(delay_, 0, sizeof(delay_));
        std::memset(peak_, 0, sizeof(peak_));
        std::memset(smooth_, 0, sizeof(smooth_));
        std::memset(smoothDiff_, 0, sizeof(smoothDiff_));
    }

    /** One line of values moved between the 20 and the 34 bands, as the parameters themselves move. */
    static void moveBands(Cplx *v, bool toWide) {
        Cplx o[kMaxBands];
        std::memcpy(o, v, sizeof(o));
        const auto mean = [&o](int a, int b, float wa, float wb) {
            return Cplx{o[a].re * wa + o[b].re * wb, o[a].im * wa + o[b].im * wb};
        };
        if (toWide) {
            static const int8_t kNarrowOf[34] = {0, 0, 1, 2, 2, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9, 10, 11, 12, 13, 14, 14,
                15, 15, 16, 16, 17, 17, 18, 18, 18, 18, 19, 19};
            for (int b = 0; b < 34; ++b) v[b] = o[kNarrowOf[b]];
            v[1] = mean(0, 1, 0.5f, 0.5f);
            v[4] = mean(2, 3, 0.5f, 0.5f);
            return;
        }
        static const int8_t kWideOf[20] = {0, 2, 3, 5, 6, 8, 10, 11, 12, 14, 16, 17, 18, 19, 20, 22, 24, 26, 28, 32};
        for (int b = 0; b < 20; ++b) {
            const int w = kWideOf[b];
            v[b] = b == 6 || b == 7 || (b >= 10 && b <= 13) ? o[w] : mean(w, w + 1, 0.5f, 0.5f);
        }
        v[0] = mean(0, 1, 2.0f / 3.0f, 1.0f / 3.0f);
        v[1] = mean(1, 2, 1.0f / 3.0f, 2.0f / 3.0f);
        v[2] = mean(3, 4, 2.0f / 3.0f, 1.0f / 3.0f);
        v[3] = mean(4, 5, 1.0f / 3.0f, 2.0f / 3.0f);
        v[18] = {0.25f * (o[28].re + o[29].re + o[30].re + o[31].re),
            0.25f * (o[28].im + o[29].im + o[30].im + o[31].im)};
    }

    /** The mixing reached at the end of the last frame, moved between the layouts of 20 and 34 bands. */
    void moveMix(bool toWide) {
        moveBands(mix_.h11, toWide);
        moveBands(mix_.h12, toWide);
        moveBands(mix_.h21, toWide);
        moveBands(mix_.h22, toWide);
        for (int age = 0; age < 2; ++age) {
            moveBands(ipdBefore_[age], toWide);
            moveBands(opdBefore_[age], toWide);
        }
    }

    /** The decorrelated copy of sub_ into side_, 8.6.4.5: all-pass chains, attenuated where a transient is. */
    void decorrelate(const Layout &l, int w) {
        static const float kLinkGain[kLinks] = {0.65143905753106f, 0.56471812200776f, 0.48954165955695f};
        static const int kLinkDelay[kLinks] = {3, 4, 5};
        const Tables &t = tables();
        // How much of the decorrelated signal each stereo band lets through in each slot.
        float pass[kMaxBands][kSlots];
        float power[kMaxBands][kSlots] = {};
        for (int k = 0; k < l.sub; ++k) {
            float *p = power[l.parameter[k]];
            for (int n = 0; n < kSlots; ++n) p[n] += sub_[k][n].re * sub_[k][n].re + sub_[k][n].im * sub_[k][n].im;
        }
        for (int b = 0; b < l.bands; ++b) {
            for (int n = 0; n < kSlots; ++n) {
                const float now = power[b][n];
                peak_[b] = std::max(0.76592833836465f * peak_[b], now);
                smooth_[b] += 0.25f * (now - smooth_[b]);
                smoothDiff_[b] += 0.25f * (peak_[b] - now - smoothDiff_[b]);
                const float transient = 1.5f * smoothDiff_[b];
                pass[b][n] = transient > smooth_[b] ? smooth_[b] / transient : 1.0f;
            }
        }
        for (int k = 0; k < l.sub; ++k) {
            const float *gain = pass[l.parameter[k]];
            if (k >= l.allpass) {
                const int lag = k >= l.shortDelay ? 1 : kLongDelay;
                Cplx *line = delay_[k];
                for (int n = 0; n < kSlots; ++n) {
                    const Cplx out = line[kLongDelay - lag];
                    std::memmove(line, line + 1, sizeof(Cplx) * (kLongDelay - 1));
                    line[kLongDelay - 1] = sub_[k][n];
                    side_[k][n] = {out.re * gain[n], out.im * gain[n]};
                }
                continue;
            }
            const float decay = t.decay[w][k];
            const float *entryPhase = t.entryPhase[w][k];
            for (int n = 0; n < kSlots; ++n) {
                // Two slots of delay and a phase turn lead into the chain.
                const Cplx delayed = entry_[k][0];
                entry_[k][0] = entry_[k][1];
                entry_[k][1] = sub_[k][n];
                Cplx x = {delayed.re * entryPhase[0] - delayed.im * entryPhase[1],
                    delayed.re * entryPhase[1] + delayed.im * entryPhase[0]};
                for (int m = 0; m < kLinks; ++m) {
                    // y(n) = -a x(n) + q x(n - d) + a q y(n - d), with a the decayed gain and q the phase turn.
                    const float a = kLinkGain[m] * decay;
                    const float *q = t.linkPhase[w][k][m];
                    Cplx *in = linkIn_[k][m], *out = linkOut_[k][m];
                    const int d = kLinkDelay[m];
                    const Cplx sum = {in[0].re + a * out[0].re, in[0].im + a * out[0].im};
                    const Cplx y = {q[0] * sum.re - q[1] * sum.im - a * x.re, q[0] * sum.im + q[1] * sum.re - a * x.im};
                    std::memmove(in, in + 1, sizeof(Cplx) * (d - 1));
                    std::memmove(out, out + 1, sizeof(Cplx) * (d - 1));
                    in[d - 1] = x;
                    out[d - 1] = y;
                    x = y;
                }
                side_[k][n] = {x.re * gain[n], x.im * gain[n]};
            }
        }
    }

    /** The mixing matrices of one envelope, 8.6.4.6.2 and 8.6.4.6.3. */
    void matrices(const Frame &f, const Layout &l, const Envelope &v, Mix &m) {
        const Tables &t = tables();
        for (int b = 0; b < l.bands; ++b) {
            static const double kCoherence[8] = {1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0};
            const double c = t.level[f.fineLevels ? 1 : 0][v.iid[b] + (f.fineLevels ? 15 : 7)];
            double rho = kCoherence[v.icc[b]];
            double h11, h12, h21, h22;
            if (!f.mixingB) {
                const double c1 = std::sqrt(2.0 / (1.0 + c * c)), c2 = c * c1;
                const double alpha = 0.5 * std::acos(rho);
                const double beta = alpha * (c1 - c2) / std::sqrt(2.0);
                h11 = c2 * std::cos(beta + alpha);
                h12 = c1 * std::cos(beta - alpha);
                h21 = c2 * std::sin(beta + alpha);
                h22 = c1 * std::sin(beta - alpha);
            } else {
                rho = std::max(rho, 0.05);
                const double alpha = 0.5 * std::atan2(2.0 * c * rho, c * c - 1.0);
                const double spread = c + 1.0 / c;
                const double mu = std::sqrt(std::max(0.0, 1.0 + (4.0 * rho * rho - 4.0) / (spread * spread)));
                const double gamma = std::atan(std::sqrt((1.0 - mu) / (1.0 + mu)));
                h11 = std::sqrt(2.0) * std::cos(alpha) * std::cos(gamma);
                h12 = std::sqrt(2.0) * std::sin(alpha) * std::cos(gamma);
                h21 = -std::sqrt(2.0) * std::sin(alpha) * std::sin(gamma);
                h22 = std::sqrt(2.0) * std::cos(alpha) * std::sin(gamma);
            }
            m.h11[b] = {static_cast<float>(h11), 0.0f};
            m.h12[b] = {static_cast<float>(h12), 0.0f};
            m.h21[b] = {static_cast<float>(h21), 0.0f};
            m.h22[b] = {static_cast<float>(h22), 0.0f};
            if (b >= l.phaseBands) continue;
            // The phases, smoothed over this envelope and the two before it, turn the left and the right channel.
            // A stream without phases has them at zero, which leaves the matrices real.
            const double ipdAngle = kPi / 4.0 * v.ipd[b], opdAngle = kPi / 4.0 * v.opd[b];
            const Cplx ipdNow = {static_cast<float>(std::cos(ipdAngle)), static_cast<float>(std::sin(ipdAngle))};
            const Cplx opdNow = {static_cast<float>(std::cos(opdAngle)), static_cast<float>(std::sin(opdAngle))};
            const double ipd = std::atan2(0.25 * ipdBefore_[0][b].im + 0.5 * ipdBefore_[1][b].im + ipdNow.im,
                0.25 * ipdBefore_[0][b].re + 0.5 * ipdBefore_[1][b].re + ipdNow.re);
            const double opd = std::atan2(0.25 * opdBefore_[0][b].im + 0.5 * opdBefore_[1][b].im + opdNow.im,
                0.25 * opdBefore_[0][b].re + 0.5 * opdBefore_[1][b].re + opdNow.re);
            ipdBefore_[0][b] = ipdBefore_[1][b];
            ipdBefore_[1][b] = ipdNow;
            opdBefore_[0][b] = opdBefore_[1][b];
            opdBefore_[1][b] = opdNow;
            const float leftRe = static_cast<float>(std::cos(opd)), leftIm = static_cast<float>(std::sin(opd));
            const float rightRe = static_cast<float>(std::cos(opd - ipd));
            const float rightIm = static_cast<float>(std::sin(opd - ipd));
            m.h11[b] = {m.h11[b].re * leftRe, m.h11[b].re * leftIm};
            m.h21[b] = {m.h21[b].re * leftRe, m.h21[b].re * leftIm};
            m.h12[b] = {m.h12[b].re * rightRe, m.h12[b].re * rightIm};
            m.h22[b] = {m.h22[b].re * rightRe, m.h22[b].re * rightIm};
        }
    }

    /** sub_ and side_ become left and right, with matrices that move in a line from envelope to envelope. */
    void mix(const Frame &f, const Layout &l) {
        int from = -1;
        for (int e = 0; e < f.envelopes; ++e) {
            Mix target = {};
            matrices(f, l, f.envelope[e], target);
            const int to = f.border[e];
            const float span = static_cast<float>(to - from);
            for (int k = 0; k < l.sub; ++k) {
                const int b = l.parameter[k];
                // Bands of negative frequency turn the other way.
                const float sign = l.mirrored[k] ? -1.0f : 1.0f;
                const Cplx a11 = mix_.h11[b], a12 = mix_.h12[b], a21 = mix_.h21[b], a22 = mix_.h22[b];
                const Cplx b11 = target.h11[b], b12 = target.h12[b], b21 = target.h21[b], b22 = target.h22[b];
                for (int n = from + 1; n <= to; ++n) {
                    const float x = static_cast<float>(n - from) / span;
                    const Cplx h11 = {a11.re + x * (b11.re - a11.re), sign * (a11.im + x * (b11.im - a11.im))};
                    const Cplx h12 = {a12.re + x * (b12.re - a12.re), sign * (a12.im + x * (b12.im - a12.im))};
                    const Cplx h21 = {a21.re + x * (b21.re - a21.re), sign * (a21.im + x * (b21.im - a21.im))};
                    const Cplx h22 = {a22.re + x * (b22.re - a22.re), sign * (a22.im + x * (b22.im - a22.im))};
                    const Cplx s = sub_[k][n], d = side_[k][n];
                    sub_[k][n] = {h11.re * s.re - h11.im * s.im + h21.re * d.re - h21.im * d.im,
                        h11.re * s.im + h11.im * s.re + h21.re * d.im + h21.im * d.re};
                    side_[k][n] = {h12.re * s.re - h12.im * s.im + h22.re * d.re - h22.im * d.im,
                        h12.re * s.im + h12.im * s.re + h22.re * d.im + h22.im * d.re};
                }
            }
            mix_ = target;
            from = to;
        }
    }

    Stream stream_;
    Frame frame_;
    bool fresh_ = false;
    bool wide_ = false;

    Cplx hybridHistory_[kHybridQmf][kHybridDelay];
    Cplx sub_[kMaxSub][kSlots];    // the mono signal in hybrid bands; after mixing, the left channel
    Cplx side_[kMaxSub][kSlots];   // its decorrelated copy; after mixing, the right channel
    Cplx entry_[kMaxSub][2];
    Cplx linkIn_[kMaxSub][kLinks][5], linkOut_[kMaxSub][kLinks][5];
    Cplx delay_[kMaxSub][kLongDelay];
    float peak_[kMaxBands], smooth_[kMaxBands], smoothDiff_[kMaxBands];
    Mix mix_;                      // the matrices reached at the end of the last envelope
    Cplx ipdBefore_[2][kMaxBands], opdBefore_[2][kMaxBands];  // the phases of the two envelopes before
};

constexpr int PsImpl::kBandCount[3];
constexpr int PsImpl::kPhaseCount[3];

}  // namespace

std::unique_ptr<ParametricStereo> ParametricStereo::create() {
    return std::unique_ptr<ParametricStereo>(new PsImpl());
}

}  // namespace ljaac
