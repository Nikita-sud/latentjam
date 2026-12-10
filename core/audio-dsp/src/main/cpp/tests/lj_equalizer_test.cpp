/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#include "lj_equalizer.h"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>
#include <thread>
#include <vector>

static std::atomic<bool> watch{false};
static std::atomic<int> allocations{0};
// GCC parses the whole condition, so __has_feature(...) may not share a line with its own defined() check.
#if defined(__SANITIZE_THREAD__)
#define LJ_THREAD_SANITIZER 1
#elif defined(__has_feature)
#if __has_feature(thread_sanitizer)
#define LJ_THREAD_SANITIZER 1
#endif
#endif
#if defined(LJ_THREAD_SANITIZER)
#define LJ_TRACK_ALLOCATIONS 0
#else
#define LJ_TRACK_ALLOCATIONS 1
void *operator new(std::size_t size) { if (watch.load(std::memory_order_relaxed)) allocations.fetch_add(1, std::memory_order_relaxed); if (void *p = std::malloc(size)) return p; throw std::bad_alloc(); }
void *operator new[](std::size_t size) { if (watch.load(std::memory_order_relaxed)) allocations.fetch_add(1, std::memory_order_relaxed); if (void *p = std::malloc(size)) return p; throw std::bad_alloc(); }
void operator delete(void *p) noexcept { std::free(p); }
void operator delete(void *p, std::size_t) noexcept { std::free(p); }
void operator delete[](void *p) noexcept { std::free(p); }
void operator delete[](void *p, std::size_t) noexcept { std::free(p); }
#endif
static void require(bool value, const char *message) { if (!value) { std::fprintf(stderr,"FAIL: %s\n",message); std::abort(); } }

int main() {
    int32_t levels[10] = {};
    for (int rate : {8000,16000,44100,48000,96000,192000}) for (int channels : {1,2,6}) {
        auto *eq = lj_eq_create(rate,channels); require(eq,"create");
        lj_eq_set_settings(eq,0,levels,0,0); lj_eq_reset(eq);
        const int latency=lj_eq_latency_frames(eq), frames=latency+1000;
        std::vector<float> input(frames*channels), output;
        for (int i=0;i<1000*channels;++i) input[i]=float((i%137)-68)/128;
        output=input; lj_eq_process_f32(eq,output.data(),frames);
        for (int i=0;i<1000*channels;++i) require(output[latency*channels+i]==input[i],"float bypass must be bit-exact");
        lj_eq_reset(eq);
        std::vector<int16_t> pcm(4000*channels), decoded(pcm.size());
        std::vector<float> decodedFloat(pcm.size());
        for (size_t i=0;i<pcm.size();++i) pcm[i]=int16_t(i%65536-32768);
        int written=0;
        for (int offset=0;offset<4000;offset+=137) {
            int count=std::min(137,4000-offset);
            written+=lj_eq_render_s16(eq,pcm.data()+offset*channels,decoded.data()+written*channels,count);
        }
        written+=lj_eq_drain_s16(eq,decoded.data()+written*channels,4000-written);
        require(written==4000 && pcm==decoded,"PCM16 chunking/EOS must preserve frames and bits");
        lj_eq_reset(eq);
        written=0;
        for (int offset=0;offset<4000;offset+=137) {
            int count=std::min(137,4000-offset);
            written+=lj_eq_render_s16_to_f32(eq,pcm.data()+offset*channels,decodedFloat.data()+written*channels,count);
        }
        written+=lj_eq_drain_f32(eq,decodedFloat.data()+written*channels,4000-written);
        require(written==4000,"PCM16->F32 chunking/EOS must preserve frame count");
        for (size_t i=0;i<pcm.size();++i) require(decodedFloat[i]==pcm[i]/32768.0f,"PCM16->F32 bypass must preserve exact float values");
        lj_eq_destroy(eq);
    }
    for (int rate : {8000,44100,48000,192000}) {
        auto *eq=lj_eq_create(rate,2); lj_eq_set_settings(eq,0,levels,0,0); lj_eq_reset(eq);
        const int latency=lj_eq_latency_frames(eq), fade=std::max(1,rate/200), frames=latency+fade+500;
        std::vector<float> constant(frames*2,0.5f); lj_eq_fade_in(eq); lj_eq_process_f32(eq,constant.data(),frames);
        require(constant[latency*2]<0.01f,"fade-in starts from near silence");
        for (int i=1;i<fade;++i) require(constant[(latency+i)*2]>=constant[(latency+i-1)*2] && constant[(latency+i)*2+1]==constant[(latency+i)*2],"fade-in rises monotonically on linked channels");
        for (int i=fade;i<fade+500;++i) require(constant[(latency+i)*2]==0.5f,"after the fade bypass is bit-exact again");
        lj_eq_fade_in(eq); lj_eq_reset(eq);
        std::vector<float> after(frames*2,0.5f); lj_eq_process_f32(eq,after.data(),frames);
        require(after[latency*2]==0.5f,"reset cancels an armed fade");
        lj_eq_destroy(eq);
    }
    // Pre-amp works even with EQ bands disabled and preserves quiet LSBs in float output at -24 dB.
    {
        int32_t boostedBands[10]; for (auto &b : boostedBands) b = 1500;
        auto *eq = lj_eq_create(48000, 2);
        lj_eq_set_settings(eq, 0, boostedBands, 1000, -2400); lj_eq_reset(eq);
        const double expectedScale = std::pow(10.0, -24.0 / 20.0);
        std::vector<int16_t> quiet(2000 * 2, 1); // 1 LSB in 16-bit PCM
        std::vector<float> outFloat(quiet.size());
        int written = lj_eq_render_s16_to_f32(eq, quiet.data(), outFloat.data(), 2000);
        written += lj_eq_drain_f32(eq, outFloat.data() + written * 2, 2000 - written);
        require(written == 2000, "float pre-amp render returns all frames");
        const float expectedSample = float((1.0 / 32768.0) * expectedScale);
        for (float sample : outFloat) require(std::abs(sample - expectedSample) < 1e-9f, "float output preserves 1-LSB precision under -24 dB pre-amp");

        // On PCM16 fallback, TPDF dither preserves sub-LSB mean signal instead of dead-zoning, while digital 0 stays black.
        lj_eq_reset(eq);
        std::vector<int16_t> silence(1000 * 2, 0), silenceOut(1000 * 2, 7);
        int sw = lj_eq_render_s16(eq, silence.data(), silenceOut.data(), 1000);
        sw += lj_eq_drain_s16(eq, silenceOut.data() + sw * 2, 1000 - sw);
        require(sw == 1000 && silenceOut == silence, "TPDF dither keeps exact digital silence black");

        lj_eq_reset(eq);
        std::vector<int16_t> subLsb(20000, 4); // 4 * 0.0630957 = 0.252 LSB (truncates to 0 without dither)
        std::vector<int16_t> dithered(20000);
        auto *monoEq = lj_eq_create(48000, 1);
        lj_eq_set_settings(monoEq, 0, levels, 0, -2400); lj_eq_reset(monoEq);
        int dw = lj_eq_render_s16(monoEq, subLsb.data(), dithered.data(), 20000);
        dw += lj_eq_drain_s16(monoEq, dithered.data() + dw, 20000 - dw);
        double mean = 0; for (int16_t v : dithered) mean += v; mean /= 20000.0;
        require(dw == 20000 && std::abs(mean - 4.0 * expectedScale) < 0.03, "TPDF dither preserves sub-LSB mean level");
        lj_eq_destroy(monoEq);

        // The level is capped at 0 dB: a boost request is unity, so the stream stays bit-exact.
        lj_eq_destroy(eq); eq = lj_eq_create(48000, 2);
        lj_eq_set_settings(eq, 0, boostedBands, 0, 600); lj_eq_reset(eq);
        const int latency = lj_eq_latency_frames(eq);
        std::vector<float> loud((latency + 4000) * 2), sent;
        for (int i = 0; i < 4000; ++i) { loud[2 * i] = 0.9f; loud[2 * i + 1] = -0.225f; }
        sent = loud;
        lj_eq_process_f32(eq, loud.data(), latency + 4000);
        for (int i = 0; i < 4000 * 2; ++i) require(loud[latency * 2 + i] == sent[i], "a positive pre-amp request is unity, never a boost");
        lj_eq_destroy(eq);
    }
    // A level step with the tone on keeps the filters running: the output moves by the step, smoothly.
    {
        int32_t bassy[10] = {1500, 1500}; // 31 and 62 Hz bells, plus the bass shelf
        auto *moved = lj_eq_create(48000, 1), *held = lj_eq_create(48000, 1);
        for (auto *core : {moved, held}) { lj_eq_set_settings(core, 1, bassy, 1000, -600); lj_eq_reset(core); }
        const int frames = 48000;
        std::vector<float> a(frames), b(frames);
        for (int i = 0; i < frames; ++i) a[i] = b[i] = float(0.01 * std::sin(2 * 3.141592653589793 * 40 * i / 48000));
        lj_eq_process_f32(moved, a.data(), 24000); lj_eq_process_f32(held, b.data(), 24000);
        lj_eq_set_settings(moved, 1, bassy, 1000, -650);
        for (int i = 24000; i < frames; i += 256) { const int n = std::min(256, frames - i); lj_eq_process_f32(moved, a.data() + i, n); lj_eq_process_f32(held, b.data() + i, n); }
        double peak = 0, deviation = 0, settledRatio = 0;
        for (int i = 0; i < frames; ++i) { peak = std::max(peak, double(std::abs(b[i]))); deviation = std::max(deviation, double(std::abs(a[i] - b[i]))); }
        for (int i = frames - 2400; i < frames; ++i) if (std::abs(b[i]) > 0.5 * peak) settledRatio = std::max(settledRatio, std::abs(double(a[i]) / b[i]));
        const double step = 1 - std::pow(10.0, -0.5 / 20.0);
        require(deviation <= step * peak * 1.02, "a 0.5 dB level step never moves the output by more than the step");
        require(std::abs(settledRatio - std::pow(10.0, -0.5 / 20.0)) < 1e-4, "the level settles exactly 0.5 dB lower");
        for (int i = 0; i < 24000; ++i) require(a[i] == b[i], "before the step both streams are identical");
        lj_eq_destroy(moved); lj_eq_destroy(held);
    }
    // A settle with the tone on, also in the middle of a ramp: from that block on, the stream is exactly the one that
    // had the new level all along — filters ringing and frames in the limiter's delay line included.
    for (int midRamp : {0, 1}) {
        int32_t bassy[10] = {1500, 1500};
        auto *moved = lj_eq_create(48000, 2), *always = lj_eq_create(48000, 2);
        lj_eq_set_settings(moved, 1, bassy, 1000, 0); lj_eq_reset(moved);
        lj_eq_set_settings(always, 1, bassy, 1000, -1800); lj_eq_reset(always);
        const int frames = 24000;
        std::vector<float> a(frames * 2), b(frames * 2);
        for (int i = 0; i < frames; ++i) a[2 * i] = a[2 * i + 1] = b[2 * i] = b[2 * i + 1] = float(0.01 * std::sin(2 * 3.141592653589793 * 40 * i / 48000));
        const int cut = 12000;
        lj_eq_process_f32(moved, a.data(), cut - (midRamp ? 200 : 0));
        if (midRamp) {
            lj_eq_set_settings(moved, 1, bassy, 1000, -600);
            lj_eq_process_f32(moved, a.data() + (cut - 200) * 2, 200);
        }
        lj_eq_process_f32(always, b.data(), cut);
        lj_eq_set_settings(moved, 1, bassy, 1000, -1800);
        lj_eq_settle_preamp(moved);
        lj_eq_process_f32(moved, a.data() + cut * 2, frames - cut);
        lj_eq_process_f32(always, b.data() + cut * 2, frames - cut);
        double worst = 0;
        for (int i = cut * 2; i < frames * 2; ++i) worst = std::max(worst, double(std::abs(a[i] - b[i])));
        require(worst < 1e-7, midRamp ? "a settle mid-ramp holds the new level exactly" : "a settle with the tone on holds the new level exactly");
        lj_eq_destroy(moved); lj_eq_destroy(always);
    }
    // Louder is slow and even in dB: from -18 dB back to 0 dB over a second, 1.8 dB per 100 ms, so a mis-tap does
    // not reach most of its loudness at once.
    {
        auto *core = lj_eq_create(48000, 1);
        lj_eq_set_settings(core, 0, levels, 0, -1800); lj_eq_reset(core);
        const int latency = lj_eq_latency_frames(core), frames = latency + 50000;
        std::vector<float> ones(frames, 0.5f);
        lj_eq_set_settings(core, 0, levels, 0, 0);
        lj_eq_process_f32(core, ones.data(), frames);
        auto db = [&](int frame) { return 20 * std::log10(ones[latency + frame] / 0.5); };
        require(std::abs(db(4800) - (-16.2)) < 0.05, "100 ms into a rise: 1.8 dB up");
        require(std::abs(db(24000) - (-9.0)) < 0.05, "half way in time is half way in dB");
        require(ones[latency + 48000] == 0.5f && ones[frames - 1] == 0.5f, "after a second it is exactly unity again");
        lj_eq_destroy(core);
    }
    // A new stream keeps a rise under way (a seek or Next inside the second does not jump to the target), holds a
    // lower level at once, and a fresh core can start from the level of the one it replaces.
    {
        auto *core = lj_eq_create(48000, 1);
        lj_eq_set_settings(core, 0, levels, 0, -1800); lj_eq_reset(core);
        lj_eq_set_settings(core, 0, levels, 0, 0);
        std::vector<float> some(4800, 0.5f);
        lj_eq_process_f32(core, some.data(), 4800);
        const double mid = lj_eq_current_level(core);
        require(mid > 0.13 && mid < 0.2 && lj_eq_rising_level(core) == mid, "100 ms into the rise");
        lj_eq_reset(core);
        require(lj_eq_current_level(core) == mid, "a reset keeps the level reached");
        lj_eq_process_f32(core, some.data(), 4800);
        require(lj_eq_current_level(core) > mid && lj_eq_current_level(core) < 0.3, "and rises on from there");
        lj_eq_set_settings(core, 0, levels, 0, -2400); lj_eq_reset(core);
        require(std::abs(lj_eq_current_level(core) - std::pow(10.0, -24.0 / 20.0)) < 1e-12 && lj_eq_rising_level(core) == 0.0,
            "a lower level holds at once and reports no active rise");
        // A paused raise followed by a seek/reset on the SAME core still rises over 1s; a route snap starts at 0 dB immediately.
        const double quiet24 = std::pow(10.0, -24.0 / 20.0);
        lj_eq_set_settings(core, 0, levels, 0, 0); lj_eq_reset(core);
        require(std::abs(lj_eq_current_level(core) - quiet24) < 1e-12 && lj_eq_rising_level(core) == quiet24,
            "a paused raise followed by reset keeps the quiet level and arms the 1-second rise");
        lj_eq_set_settings(core, 0, levels, 0, -2400); lj_eq_reset(core);
        lj_eq_set_settings(core, 0, levels, 0, 0); lj_eq_snap_preamp(core); lj_eq_reset(core);
        require(lj_eq_current_level(core) == 1.0 && lj_eq_rising_level(core) == 0.0,
            "a route switch snapped while stopped starts at 0 dB immediately without a 1-second muffle");
        auto *fresh = lj_eq_create(48000, 1);
        lj_eq_set_settings(fresh, 0, levels, 0, 0);
        lj_eq_start_level(fresh, mid); lj_eq_reset(fresh);
        require(lj_eq_current_level(fresh) == mid, "a fresh core starts where the old one was");
        auto *quiet = lj_eq_create(48000, 1);
        lj_eq_set_settings(quiet, 0, levels, 0, -3000);
        lj_eq_start_level(quiet, 1.0); lj_eq_reset(quiet);
        require(std::abs(lj_eq_current_level(quiet) - std::pow(10.0, -1.5)) < 1e-12,
            "a stale louder start never wins over a lower published level");
        lj_eq_destroy(quiet); lj_eq_destroy(fresh); lj_eq_destroy(core);
    }
    // Boosted EQ (+15 dB bands + 100% bass boost) at -24 dB output level is limited BEFORE output attenuation:
    // peaks never exceed the -24 dB ceiling and peak-reduction metering matches 0 dB output level.
    {
        int32_t maxed[10]; for (auto &b : maxed) b = 1500;
        auto *attenuated = lj_eq_create(48000, 2);
        lj_eq_set_settings(attenuated, 1, maxed, 1000, -2400); lj_eq_reset(attenuated);
        std::vector<float> loud(24000 * 2);
        for (int i = 0; i < 24000; ++i) {
            const float s = float(0.95 * std::sin(2 * 3.141592653589793 * 50 * i / 48000));
            loud[2 * i] = s; loud[2 * i + 1] = -s;
        }
        lj_eq_process_f32(attenuated, loud.data(), 24000);
        const float maxAllowed = float(0.944062 * std::pow(10.0, -24.0 / 20.0));
        for (float sample : loud) require(std::isfinite(sample) && std::abs(sample) <= maxAllowed,
            "boosted EQ must never exceed the attenuated output ceiling");
        require(lj_eq_take_meter_gain(attenuated) < 0.5f, "limiter reduction meter works identically under deep attenuation");
        lj_eq_destroy(attenuated);
    }
    // A raise published while nothing renders (an edit made while paused) is a rise not yet begun: a new core carries
    // it and rises over its second. A snap (the output changed while stopped) holds the new level, nothing pending.
    {
        auto *paused = lj_eq_create(48000, 1);
        lj_eq_set_settings(paused, 0, levels, 0, -2400); lj_eq_reset(paused);
        const double quiet = std::pow(10.0, -24.0 / 20.0);
        require(lj_eq_pending_raise_level(paused) == 0, "steady: nothing pending");
        lj_eq_set_settings(paused, 0, levels, 0, 0);
        require(std::abs(lj_eq_pending_raise_level(paused) - quiet) < 1e-12, "a raise while paused is pending");
        require(lj_eq_rising_level(paused) == 0, "but not under way");
        auto *next = lj_eq_create(48000, 1);
        lj_eq_set_settings(next, 0, levels, 0, 0);
        lj_eq_start_level(next, lj_eq_pending_raise_level(paused)); lj_eq_reset(next);
        require(std::abs(lj_eq_current_level(next) - quiet) < 1e-12, "the next track starts where the paused one was");
        std::vector<float> some(4800, 0.5f);
        lj_eq_process_f32(next, some.data(), 4800);
        require(lj_eq_current_level(next) > quiet && lj_eq_current_level(next) < 0.2, "and rises from there, not at once");
        lj_eq_snap_preamp(paused);
        require(lj_eq_current_level(paused) == 1.0 && lj_eq_pending_raise_level(paused) == 0, "a snap holds the new level");
        lj_eq_set_settings(paused, 0, levels, 0, -1200); lj_eq_snap_preamp(paused);
        const double mid12 = std::pow(10.0, -0.6);
        require(std::abs(lj_eq_current_level(paused) - mid12) < 1e-12, "down too");
        // A paused raise made AFTER a stopped route snap still rises from the snapped route's level.
        lj_eq_set_settings(paused, 0, levels, 0, 0);
        require(std::abs(lj_eq_pending_raise_level(paused) - mid12) < 1e-12, "post-snap raise starts from snapped level");
        lj_eq_process_f32(paused, some.data(), 4800);
        require(lj_eq_current_level(paused) > mid12 && lj_eq_current_level(paused) < 0.4, "post-snap raise climbs over 1s");
        // Lowered while paused (settle) and then raised before any block renders: still rises from the settled floor.
        auto *cold = lj_eq_create(48000, 1);
        lj_eq_set_settings(cold, 0, levels, 0, 0); lj_eq_reset(cold);
        lj_eq_set_settings(cold, 0, levels, 0, -2400); lj_eq_settle_preamp(cold);
        lj_eq_set_settings(cold, 0, levels, 0, -600);
        const double floor24 = std::pow(10.0, -1.2);
        require(std::abs(lj_eq_pending_raise_level(cold) - floor24) < 1e-12, "settled drop seeds subsequent paused raise");
        lj_eq_process_f32(cold, some.data(), 4800);
        require(lj_eq_current_level(cold) > floor24 && lj_eq_current_level(cold) < 0.2, "settled drop then raise climbs over 1s");
        lj_eq_destroy(next); lj_eq_destroy(paused); lj_eq_destroy(cold);
    }
    // The level the rendered audio carried, mid-ramp included, and the level ahead: the first is the loudest gain
    // given to any frame since it was last asked for, the second never falls short of it for the frames named.
    {
        auto *core = lj_eq_create(48000, 1);
        lj_eq_set_settings(core, 0, levels, 0, -3000); lj_eq_reset(core);
        require(lj_eq_take_peak_level(core) == 0.0, "nothing rendered: no level");
        const double quiet = std::pow(10.0, -1.5);
        std::vector<float> block(4800, 0.5f);
        lj_eq_process_f32(core, block.data(), 4800);
        require(std::abs(lj_eq_take_peak_level(core) - quiet) < 1e-12, "steady: the level itself");
        require(lj_eq_take_peak_level(core) == 0.0, "told once");
        // A raise to 0 dB by mistake: 100 ms later the audio is 3 dB up, not 30.
        lj_eq_set_settings(core, 0, levels, 0, 0);
        const double ahead = lj_eq_level_ahead(core, 4800);
        lj_eq_process_f32(core, block.data(), 4800);
        const double reached = lj_eq_take_peak_level(core);
        require(std::abs(20 * std::log10(reached / quiet) - 3.0) < 0.01, "100 ms into the rise the audio carries 3 dB more");
        require(reached == lj_eq_current_level(core), "a rising block is loudest at its last frame");
        require(ahead >= reached * (1 - 1e-12) && ahead <= reached * (1 + 1e-9), "the level ahead is the one then reached");
        require(lj_eq_level_ahead(core, 96000) == 1.0, "and never past the level it rises to");
        // Straight back: the fall starts from what was reached, not from 0 dB.
        lj_eq_set_settings(core, 0, levels, 0, -3000);
        require(lj_eq_level_ahead(core, 4800) == reached, "falling: nothing ahead is louder than now");
        lj_eq_process_f32(core, block.data(), 4800);
        const double falling = lj_eq_take_peak_level(core);
        require(falling < reached && falling > reached * 0.99, "a falling block is loudest at its first frame");
        require(std::abs(lj_eq_current_level(core) - quiet) < 1e-12, "and is down within its 20 ms");
        // Whatever is published, settled, snapped or restarted between blocks of any length.
        uint32_t seed = 20261204u;
        auto next = [&seed] { seed = seed * 1664525u + 1013904223u; return seed >> 8; };
        for (int i = 0; i < 6000; ++i) {
            const uint32_t action = next() % 10;
            if (action < 4) lj_eq_set_settings(core, 0, levels, 0, -int(next() % 61) * 50);
            if (action == 1) lj_eq_settle_preamp(core);
            if (action == 2) lj_eq_snap_preamp(core);
            if (action == 3 || action == 4) lj_eq_reset(core);
            const int count = 1 + int(next() % 4800);
            const double bound = lj_eq_level_ahead(core, count);
            lj_eq_process_f32(core, block.data(), count);
            const double peak = lj_eq_take_peak_level(core);
            require(peak >= quiet * (1 - 1e-12) && peak <= 1.0, "every rendered block carried a level");
            require(bound >= peak * (1 - 1e-9), "the level ahead never falls short of what is then rendered");
            // Above it only by a fall's first step, or by the rise a fresh core's delay line holds back.
            require(bound <= peak * 1.02, "and is no guess: it is the level reached");
        }
        // The frames a drain pushes out carry a rise on; the stream itself stays where its last input frame left it.
        auto *eos = lj_eq_create(48000, 1);
        lj_eq_set_settings(eos, 0, levels, 0, -3000); lj_eq_reset(eos);
        lj_eq_set_settings(eos, 0, levels, 0, 0);
        std::vector<int16_t> in(4800, 1000), out(4800);
        int taken = lj_eq_render_s16(eos, in.data(), out.data(), 4800);
        const double beforeDrain = lj_eq_take_peak_level(eos);
        taken += lj_eq_drain_s16(eos, out.data() + taken, 4800 - taken);
        require(taken == 4800 && lj_eq_take_peak_level(eos) > beforeDrain, "drained frames are further into the rise");
        require(lj_eq_current_level(eos) == beforeDrain, "the stream stands where its last input frame left it");
        lj_eq_destroy(eos); lj_eq_destroy(core);
    }
    // A settle never raises at once: a louder level that raced in rises over its second as an edit does.
    {
        auto *core = lj_eq_create(48000, 1);
        lj_eq_set_settings(core, 0, levels, 0, -1800); lj_eq_reset(core);
        const int latency = lj_eq_latency_frames(core);
        std::vector<float> block(latency + 4800, 0.5f);
        lj_eq_set_settings(core, 0, levels, 0, 0);
        lj_eq_settle_preamp(core);
        lj_eq_process_f32(core, block.data(), int(block.size()));
        require(block.back() < 0.5f * 0.2f, "100 ms after a louder settle request the level is still low");
        lj_eq_destroy(core);
    }
    // Settled while stopped: the frames already in the limiter's delay line leave at the new level too.
    {
        auto *core = lj_eq_create(48000, 2);
        lj_eq_set_settings(core, 0, levels, 0, 0); lj_eq_reset(core);
        const int latency = lj_eq_latency_frames(core);
        std::vector<float> first(latency * 2, 0.5f), next(latency * 2, 0.5f);
        lj_eq_process_f32(core, first.data(), latency);
        lj_eq_set_settings(core, 0, levels, 0, -1800);
        lj_eq_settle_preamp(core);
        lj_eq_process_f32(core, next.data(), latency);
        const float expected = float(0.5 * std::pow(10.0, -18.0 / 20.0));
        for (float sample : next) require(std::abs(sample - expected) < 1e-6f, "a settled level holds from the first frame out");
        lj_eq_destroy(core);
    }
    auto *eq=lj_eq_create(48000,2);
    for (auto &level:levels) level=1200;
    lj_eq_set_settings(eq,1,levels,1000,0); lj_eq_reset(eq);
    std::vector<float> signal(48000*2);
    for (int i=0;i<48000;++i) { signal[2*i]=float(3*std::sin(2*3.141592653589793*40*i/48000)); signal[2*i+1]=-signal[2*i]/4; }
    watch.store(true, std::memory_order_relaxed);
    for (int i=0;i<48000;i+=512) lj_eq_process_f32(eq,signal.data()+2*i,std::min(512,48000-i));
    lj_eq_set_settings(eq,1,levels,0,-1200);
    watch.store(false, std::memory_order_relaxed);
    require(allocations.load(std::memory_order_relaxed)==0,"processing and publication must not allocate");
    for (int i=0;i<48000;++i) {
        require(std::isfinite(signal[2*i]) && std::abs(signal[2*i])<=0.944062f,"sample ceiling");
        require(std::abs(signal[2*i+1]+signal[2*i]/4)<0.000001f,"stereo linking");
    }
    for (int channels : {1,2,6}) {
        // Media3 ends a stream at every automatic track change and renders the next into the same core.
        auto *whole=lj_eq_create(48000,channels), *split=lj_eq_create(48000,channels);
        for (auto *core : {whole,split}) { lj_eq_set_settings(core,1,levels,1000,-600); lj_eq_reset(core); }
        const int frames=9000, cut=4321, latency=lj_eq_latency_frames(split);
        std::vector<int16_t> pcm(frames*channels), one(pcm.size()), two(pcm.size());
        for (int i=0;i<frames;++i) for (int c=0;c<channels;++c) pcm[i*channels+c]=int16_t(12000*std::sin(2*3.141592653589793*(60+40*c)*i/48000));
        int written=lj_eq_render_s16(whole,pcm.data(),one.data(),frames);
        written+=lj_eq_drain_s16(whole,one.data()+written*channels,frames-written);
        require(written==frames,"one stream returns its frames");
        watch.store(true, std::memory_order_relaxed);
        written=lj_eq_render_s16(split,pcm.data(),two.data(),cut);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,7);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,frames-written);
        require(written==cut && lj_eq_pending_frames(split)==0,"an ended stream returns exactly its frames, also drained in pieces");
        written+=lj_eq_render_s16(split,pcm.data()+cut*channels,two.data()+written*channels,frames-cut);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,frames-written);
        watch.store(false, std::memory_order_relaxed);
        require(written==frames && allocations.load(std::memory_order_relaxed)==0,"ending and continuing a stream must not allocate");
        // The drained frames were limited without the next stream in view; every other frame is the one stream's.
        require(std::equal(one.begin(),one.begin()+(cut-latency)*channels,two.begin()),"a stream is unchanged up to its drained frames");
        require(std::equal(one.begin()+cut*channels,one.end(),two.begin()+cut*channels),"the next render continues a drained stream bit-exactly");

        // Same seam continuation contract for float32 output.
        auto *wholeF=lj_eq_create(48000,channels), *splitF=lj_eq_create(48000,channels);
        for (auto *core : {wholeF,splitF}) { lj_eq_set_settings(core,1,levels,1000,-1800); lj_eq_reset(core); }
        std::vector<float> oneF(pcm.size()), twoF(pcm.size());
        int wf=lj_eq_render_s16_to_f32(wholeF,pcm.data(),oneF.data(),frames);
        wf+=lj_eq_drain_f32(wholeF,oneF.data()+wf*channels,frames-wf);
        int sf=lj_eq_render_s16_to_f32(splitF,pcm.data(),twoF.data(),cut);
        sf+=lj_eq_drain_f32(splitF,twoF.data()+sf*channels,7);
        sf+=lj_eq_drain_f32(splitF,twoF.data()+sf*channels,frames-sf);
        sf+=lj_eq_render_s16_to_f32(splitF,pcm.data()+cut*channels,twoF.data()+sf*channels,frames-cut);
        sf+=lj_eq_drain_f32(splitF,twoF.data()+sf*channels,frames-sf);
        require(wf==frames && sf==frames,"float32 split stream returns all frames");
        require(std::equal(oneF.begin(),oneF.begin()+(cut-latency)*channels,twoF.begin()),"float32 stream unchanged up to drained frames");
        require(std::equal(oneF.begin()+cut*channels,oneF.end(),twoF.begin()+cut*channels),"float32 next render continues bit-exactly");
        lj_eq_destroy(whole); lj_eq_destroy(split); lj_eq_destroy(wholeF); lj_eq_destroy(splitF);
    }
    {
        // An automatic track change in the middle of a level change: a rise over its second, a fall over its 20 ms.
        // Ending a stream runs the ramp on through the frames still in the delay line, and the next stream primes
        // over the same stretch again; every frame must still leave at the level it has inside one stream, so the
        // ramp neither starts over nor runs ahead at the seam.
        int32_t flat[10]={};
        const int frames=60000, lead=1000;
        const std::vector<int16_t> steady(frames*2,16384);
        for (int rising : {1,0}) for (int cut : {lead+100,lead+240,lead+241,lead+700,lead+30000}) {
            auto *whole=lj_eq_create(48000,2), *split=lj_eq_create(48000,2);
            const int from=rising?-1800:0, to=rising?0:-1800;
            std::vector<float> one(frames*2), two(frames*2);
            for (auto *core : {whole,split}) { lj_eq_set_settings(core,0,flat,0,from); lj_eq_reset(core); }
            int w=lj_eq_render_s16_to_f32(whole,steady.data(),one.data(),lead);
            int s=lj_eq_render_s16_to_f32(split,steady.data(),two.data(),lead);
            for (auto *core : {whole,split}) lj_eq_set_settings(core,0,flat,0,to);
            w+=lj_eq_render_s16_to_f32(whole,steady.data()+lead*2,one.data()+w*2,frames-lead);
            w+=lj_eq_drain_f32(whole,one.data()+w*2,frames-w);
            s+=lj_eq_render_s16_to_f32(split,steady.data()+lead*2,two.data()+s*2,cut-lead);
            s+=lj_eq_drain_f32(split,two.data()+s*2,frames-s);
            require(s==cut,"a stream ended in the middle of a level change returns its frames");
            s+=lj_eq_render_s16_to_f32(split,steady.data()+cut*2,two.data()+s*2,frames-cut);
            s+=lj_eq_drain_f32(split,two.data()+s*2,frames-s);
            require(w==frames && s==frames,"and so does the stream after it");
            require(one==two,"a level change carries across an ended stream exactly as inside one stream");
            for (int i=1;i<frames;++i) require(rising ? two[2*i]>=two[2*i-2] : two[2*i]<=two[2*i-2],"the level never steps back at the seam");
            const float reached=float(0.5*std::pow(10.0,to/2000.0));
            require(two[2*lead]!=reached && std::abs(two[2*(frames-1)]-reached)<1e-7f,"the change was under way and arrives");
            lj_eq_destroy(whole); lj_eq_destroy(split);
        }
    }
    lj_eq_reset(eq);
    std::atomic<bool> start{false};
    std::thread producer([&] {
        while (!start.load(std::memory_order_acquire)) {}
        for (int i=0;i<20000;++i) {
            int32_t curve[10]; for (int j=0;j<10;++j) curve[j]=(i+j)%2?1200:-1200;
            lj_eq_set_settings(eq,i%3!=0,curve,i%1001,(i%73)*50-3000);
            if (i%7==0) lj_eq_settle_preamp(eq);
            if (i%11==0) lj_eq_snap_preamp(eq);
        }
        int32_t flat[10]={}; lj_eq_set_settings(eq,0,flat,0,0); lj_eq_snap_preamp(eq);
    });
    float block[256*2]={}; start.store(true, std::memory_order_release);
    for (int i=0;i<20000;++i) {
        for (int j=0;j<512;++j) block[j]=j%2?0.2f:-0.2f;
        lj_eq_process_f32(eq,block,256);
        for (float sample:block) require(std::isfinite(sample) && std::abs(sample)<=1,"live concurrent publication");
    }
    producer.join();
    for (int i=0;i<400;++i) { for (float &sample:block) sample=0.1f; lj_eq_process_f32(eq,block,256); }
    for (float sample:block) require(sample==0.1f,"latest bypass command must not be lost");
    lj_eq_destroy(eq);
    std::printf("PASS: bypass, pre-amp, float32 output, TPDF dither, restart fade, layouts/rates, EOS, stream continuation, stereo ceiling, zero allocations, concurrent settings\n");
}
