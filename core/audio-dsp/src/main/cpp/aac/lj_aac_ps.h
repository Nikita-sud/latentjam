/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// Parametric stereo (ISO/IEC 14496-3 subpart 8, section 8.6.4), as the SBR tool of lj_aac_sbr.cpp uses it: a mono
// signal in the QMF domain becomes two channels by a decorrelator and a rotation the stream steers.
#pragma once
#include <cstddef>
#include <memory>

#include "lj_aac.h"

namespace ljaac {

/** One sample of one QMF band. */
struct Cplx {
    float re, im;
};

class ParametricStereo {
public:
    static std::unique_ptr<ParametricStereo> create();
    virtual ~ParametricStereo() = default;

    /**
     * Reads one ps_data() of at most [bitsLeft] bits. False when it is damaged: the parameters before it then
     * stay in force for this frame.
     */
    virtual bool parse(BitReader &bits, size_t bitsLeft) = 0;

    /**
     * One frame of 32 slots of 64 bands. [ahead] holds the lowest bands of the six slots after the frame, which
     * SBR knows early: with them the filters that split the lowest bands further cost no delay. [left] may be
     * [mono].
     */
    virtual void process(const Cplx (*mono)[64], const Cplx (*ahead)[32], Cplx (*left)[64], Cplx (*right)[64]) = 0;

    /** Forgets the signal history. The stream's parameters stay. */
    virtual void reset() = 0;
};

}  // namespace ljaac
