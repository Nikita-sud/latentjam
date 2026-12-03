/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#include "lj_equalizer.h"
#include "vendor/signalsmith/filters.h"
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <new>
#include <vector>

namespace {
constexpr int kBands = 10, kFilters = 11, kMaxChannels = 32;
constexpr int kMinPreamp = -3000, kMaxPreamp = 0;
constexpr uint64_t kInitialDitherSeed = 0x9e3779b97f4a7c15ULL;
constexpr int kFrequencies[kBands] = {31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000};
using Filter = signalsmith::filters::BiquadStatic<double>;
using Design = signalsmith::filters::BiquadDesign;
static_assert(std::atomic<int>::is_always_lock_free, "Settings publication must be lock-free");
static_assert(std::atomic<float>::is_always_lock_free, "Meter publication must be lock-free");
static_assert(std::atomic<double>::is_always_lock_free, "Pre-amp publication must be lock-free");

struct ScopedDenormals {
#if defined(__aarch64__)
    uint64_t previous;
    ScopedDenormals() { asm volatile("mrs %0, fpcr" : "=r"(previous)); const uint64_t value = previous | (1ULL << 24); asm volatile("msr fpcr, %0" : : "r"(value)); }
    ~ScopedDenormals() { asm volatile("msr fpcr, %0" : : "r"(previous)); }
#elif defined(__ARM_NEON)
    uint32_t previous;
    ScopedDenormals() { asm volatile("vmrs %0, fpscr" : "=r"(previous)); const uint32_t value = previous | (1U << 24); asm volatile("vmsr fpscr, %0" : : "r"(value)); }
    ~ScopedDenormals() { asm volatile("vmsr fpscr, %0" : : "r"(previous)); }
#elif defined(__SSE__)
    unsigned previous;
    ScopedDenormals() : previous(_mm_getcsr()) { _mm_setcsr(previous | 0x8040); }
    ~ScopedDenormals() { _mm_setcsr(previous); }
#endif
};

/* The tone a bank is built from: what decides whether an edit needs new filters. */
using ToneKey = std::array<int32_t, kBands + 2>;
ToneKey toneKey(int enabled, const int32_t *levels, int bass) {
    ToneKey key{};
    if (!enabled) return key;
    key[0] = 1;
    for (int i = 0; i < kBands; ++i) key[i + 1] = std::clamp(levels[i], -1500, 1500);
    key[kBands + 1] = std::clamp(bass, 0, 1000);
    return key;
}
/* Millibels to the linear pre-amp gain; exactly 1 at 0 so a flat stream stays bit-exact. */
double preampGain(int preamp) {
    const int clamped = std::clamp(preamp, kMinPreamp, kMaxPreamp);
    return clamped == 0 ? 1.0 : std::pow(10.0, clamped / 2000.0);
}

/* The tone curve. The pre-amp is not part of it: a level change never rebuilds the filters. */
struct Config {
    std::array<Filter, kFilters> filters{};
    int count = 0;
    double headroom = 0, gain = 1;
    Config() = default;
    Config(int rate, int enabled, const int32_t *levels, int bass) {
        if (enabled) {
            double boost = 0;
            for (int i = 0; i < kBands; ++i) {
                if (kFrequencies[i] >= rate * 0.45) continue;
                const double db = std::clamp(levels[i], -1500, 1500) / 100.0;
                boost = std::max(boost, db);
                if (db != 0) filters[count++].peakDbQ(double(kFrequencies[i]) / rate, db, 1.4, Design::cookbook);
            }
            const double bassDb = std::clamp(bass, 0, 1000) * 0.009;
            if (bassDb > 0) {
                filters[count++].lowShelfDbQ(std::min(100.0, rate * 0.1) / rate, bassDb, std::sqrt(0.5), Design::cookbook);
                boost = std::max(boost, bassDb);
            }
            headroom = std::clamp(boost, 0.0, 2.0);
        }
        gain = headroom == 0.0 ? 1.0 : std::pow(10.0, -headroom / 20.0);
    }
    double response(double frequency, int rate) const {
        double result = -headroom;
        for (int i = 0; i < count; ++i) result += filters[i].responseDb(frequency / rate);
        return result;
    }
};

struct Bank {
    std::array<std::array<Filter, kFilters>, kMaxChannels> channels{};
    int count = 0;
    double gain = 1;
    void configure(const Config &config, int channelCount) {
        count = config.count; gain = config.gain;
        for (int c = 0; c < channelCount; ++c) for (int i = 0; i < count; ++i) {
            channels[c][i].copyFrom(config.filters[i]);
            channels[c][i].reset();
        }
    }
    double sample(double input, int channel) {
        double output = input * gain;
        for (int i = 0; i < count; ++i) output = channels[channel][i](output);
        return output;
    }
};

/* Fixed-size triple buffer. Dirty is part of the exchanged index, so a newer publication
 * cannot be lost between the consumer's observation and exchange. No mutex/allocation in render.
 */
struct ConfigMailbox {
    std::array<Config, 3> slots{};
    std::atomic<int> middle{1};
    int producer = 2, consumer = 0;
    void publish(const Config &value) {
        slots[producer] = value;
        producer = middle.exchange(producer | 4, std::memory_order_acq_rel) & 3;
    }
    bool consume() {
        if (!(middle.load(std::memory_order_acquire) & 4)) return false;
        consumer = middle.exchange(consumer, std::memory_order_acq_rel) & 3;
        return true;
    }
    const Config &current() const { return slots[consumer]; }
};

struct Limiter {
    int channels, latency, window, hold;
    std::vector<float> delayed;
    std::vector<double> gains, peaks;
    std::vector<uint64_t> frames;
    int head = 0, count = 0, position = 0;
    uint64_t frameNumber = 0;
    double sum, envelope = 1, release, currentGain = 1;
    Limiter(int rate, int channelCount) : channels(channelCount), latency(std::max(1, rate / 200)),
        window(latency + 1), hold(std::max(latency, rate / 50)), delayed(size_t(window) * size_t(channels)),
        gains(window, 1), peaks(hold + 2), frames(hold + 2), sum(window), release(std::exp(-1.0 / (rate * 0.1))) {}
    void reset() {
        std::fill(delayed.begin(), delayed.end(), 0);
        std::fill(gains.begin(), gains.end(), 1);
        head = count = position = 0; frameNumber = 0; sum = window; envelope = currentGain = 1;
    }
    /* Everything but the delay line: what the next frame's gain is computed from. Same-sized limiters. */
    void copyStateTo(Limiter &other) const {
        std::copy(gains.begin(), gains.end(), other.gains.begin()); std::copy(peaks.begin(), peaks.end(), other.peaks.begin());
        std::copy(frames.begin(), frames.end(), other.frames.begin());
        other.head = head; other.count = count; other.position = position; other.frameNumber = frameNumber;
        other.sum = sum; other.envelope = envelope; other.currentGain = currentGain;
    }
    void process(float *frame, double ceiling) {
        double peak = 0;
        const size_t stride = size_t(channels);
        for (int c = 0; c < channels; ++c) {
            const float sample = std::isfinite(frame[c]) ? frame[c] : 0;
            delayed[size_t(position) * stride + size_t(c)] = sample;
            peak = std::max(peak, std::abs(double(sample)));
        }
        peak /= ceiling;
        const int size = int(peaks.size());
        while (count && frameNumber > uint64_t(hold) && frames[head] < frameNumber - hold) { head = (head + 1) % size; --count; }
        while (count && peaks[(head + count - 1) % size] <= peak) --count;
        const int tail = (head + count) % size;
        peaks[tail] = peak; frames[tail] = frameNumber++; ++count;
        const double required = 1.0 / std::max(1.0, peaks[head]);
        envelope = std::min(required, 1.0 - (1.0 - envelope) * release);
        if (envelope > 0.999999 && required == 1) envelope = 1;
        sum += envelope - gains[position]; gains[position] = envelope;
        currentGain = std::clamp(sum / window, 0.0, 1.0);
        const int oldest = (position + 1) % window;
        for (int c = 0; c < channels; ++c) frame[c] = float(std::clamp(delayed[size_t(oldest) * stride + size_t(c)] * currentGain, -1.0, 1.0));
        position = oldest;
    }
};
uint64_t nowNanos() { return uint64_t(std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count()); }

/* Uniform [0, 1) from xorshift64*; deterministic per stream so split seam renders match one stream. */
double nextUniform(uint64_t &state) {
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    const uint64_t word = state * 0x2545f4914f6cdd1dULL;
    return double(word >> 11) * (1.0 / 9007199254740992.0);
}

/* ±1 LSB triangular PDF dither when active; exact digital silence (0) stays black.
 * Advances rng per emitted sample unconditionally so drained seam boundaries stay phase-locked. */
int16_t quantize(float sample, bool dither, uint64_t &rng) {
    const double triangle = nextUniform(rng) + nextUniform(rng) - 1.0;
    const double scaled = double(sample) * 32768.0;
    const double noise = (dither && sample != 0.0f) ? triangle : 0.0;
    return int16_t(std::clamp(std::floor(scaled + noise + 0.5), -32768.0, 32767.0));
}
}

struct lj_equalizer {
    int rate, channels, transitionFrames, riseFrames, transitionPosition = 0, active = 0, fadeFrames, fadePosition;
    bool transitioning = false;
    ConfigMailbox mailbox;
    std::array<Bank, 2> banks;
    Limiter limiter;
    int priming, pending = 0;
    uint64_t ditherState = kInitialDitherSeed;
    /* The stream as its last input frame left it, kept while a drain pushes silence through it. */
    struct Kept {
        std::array<Bank, 2> banks;
        int transitionPosition = 0, active = 0, fadePosition = 0;
        bool transitioning = false;
        double preamp = 1, preampTarget = 1, preampStep = 0;
        int preampRemaining = 0;
        bool preampRising = false;
    } kept;
    /* Pre-amp: published apart from the tone; on the render thread a fall ramps over 20 ms, a rise evenly in dB over
     * a second. */
    std::atomic<double> preampPublished{1};
    /* Set by any thread (> 0): downward ceiling from lj_eq_settle_preamp, held at once without ever raising preamp. */
    std::atomic<double> settledCeiling{0};
    /* Set by any thread (> 0): the level a stopped route switch snapped to, before any further paused edits. */
    std::atomic<double> snappedLevel{0};
    /* A fall steps linearly in gain over 20 ms; a rise multiplies by preampStep per frame, even in dB over a second. */
    double preamp = 1, preampTarget = 1, preampStep = 0;
    int preampRemaining = 0;
    bool preampRising = false, startLevelSeeded = false;
    /* The loudest pre-amp gain applied to a frame since lj_eq_take_peak_level last asked; 0: none rendered. */
    double peakLevel = 0;
    /* Producer side only: the tone last published, so a pure level edit publishes no new filters. */
    ToneKey publishedTone{};
    bool tonePublished = false;
    Limiter keptLimiter;
    bool draining = false;
    std::atomic<float> meterGain{1};
    std::atomic<uint64_t> lastRender{0};
    lj_equalizer(int sampleRate, int channelCount) : rate(sampleRate), channels(channelCount),
        transitionFrames(std::max(1, rate / 50)), riseFrames(std::max(1, rate)), fadeFrames(std::max(1, rate / 200)), fadePosition(fadeFrames),
        limiter(rate, channels), priming(limiter.latency), keptLimiter(rate, channels) {}
    bool toneBypass() const { return !transitioning && banks[active].count == 0 && banks[active].gain == 1.0; }
    bool unityBypass() const { return toneBypass() && preamp == 1.0 && preampRemaining == 0; }
    void keep() {
        kept.banks = banks; kept.transitionPosition = transitionPosition; kept.active = active;
        kept.fadePosition = fadePosition; kept.transitioning = transitioning;
        kept.preamp = preamp; kept.preampTarget = preampTarget; kept.preampStep = preampStep; kept.preampRemaining = preampRemaining; kept.preampRising = preampRising;
        limiter.copyStateTo(keptLimiter); draining = true;
    }
    /* The drained frames are out; the delay line holds only the silence that pushed them, to be primed over again. */
    void resume() {
        banks = kept.banks; transitionPosition = kept.transitionPosition; active = kept.active;
        fadePosition = kept.fadePosition; transitioning = kept.transitioning;
        preamp = kept.preamp; preampTarget = kept.preampTarget; preampStep = kept.preampStep; preampRemaining = kept.preampRemaining; preampRising = kept.preampRising;
        keptLimiter.copyStateTo(limiter); priming = limiter.latency; draining = false;
    }
    void beginBlock() {
        if (!transitioning && mailbox.consume()) {
            banks[1 - active].configure(mailbox.current(), channels);
            transitionPosition = 0; transitioning = true;
        }
        const double snapped = snappedLevel.exchange(0.0, std::memory_order_acq_rel);
        if (snapped > 0.0) settlePreamp(snapped);
        // A settle only ever lowers at once; a louder level that raced in or followed rises as an edit does.
        const double cap = settledCeiling.exchange(0.0, std::memory_order_acq_rel);
        if (cap > 0.0) {
            const double effective = std::min(cap, preampPublished.load(std::memory_order_acquire));
            if (effective < preamp || (effective == preamp && preampRemaining > 0)) settlePreamp(effective);
        }
        const double target = preampPublished.load(std::memory_order_acquire);
        if (target != preampTarget) {
            // Before the first real frame has emerged from the fresh core's delay line, a lower level holds at once.
            if (target < preamp && limiter.frameNumber <= uint64_t(limiter.latency) && !startLevelSeeded) {
                settlePreamp(target);
                return;
            }
            // Quieter in 20 ms. Louder evenly in dB over a second (-30 to 0 dB: 3 dB per 100 ms), so a mis-tap to
            // 0 dB rises gently instead of reaching most of its loudness in the first moments, as a gain ramp would.
            preampTarget = target; preampRising = target > preamp;
            preampRemaining = preampRising ? riseFrames : transitionFrames;
            preampStep = preampRising ? std::pow(target / preamp, 1.0 / preampRemaining) : (target - preamp) / preampRemaining;
        }
    }
    /* Render thread: the newest pre-amp holds at once, for the frames still in the delay line too (applied after the
     * limiter, as each delayed frame leaves it). */
    void settlePreamp(double target) {
        preamp = preampTarget = target; preampStep = 0; preampRemaining = 0; preampRising = false;
    }
    void frame(float *samples) {
        // Raised-cosine rise; before the filters, so their zeroed histories see a gentle start.
        const double fade = fadePosition < fadeFrames
            ? std::pow(std::sin(1.5707963267948966 * double(++fadePosition) / fadeFrames), 2) : 1;
        if (fade < 1) for (int c = 0; c < channels; ++c) samples[c] = float(samples[c] * fade);
        const double mix = transitioning ? double(transitionPosition + 1) / transitionFrames : 0;
        for (int c = 0; c < channels; ++c) {
            const double input = std::isfinite(samples[c]) ? double(samples[c]) : 0;
            const double old = banks[active].sample(input, c);
            samples[c] = float(transitioning ? old + mix * (banks[1 - active].sample(input, c) - old) : old);
        }
        if (transitioning && ++transitionPosition >= transitionFrames) { active = 1 - active; transitioning = false; }
        // Tone overshoots are limited to -0.5 dBFS BEFORE the output level: boosted EQ can never exceed the output
        // level, limiter reduction stays independent of output attenuation, and delayed frames take a settled level
        // immediately as they leave the limiter.
        limiter.process(samples, toneBypass() ? 1.0 : double(0.9440609f));
        if (preampRemaining > 0 && limiter.frameNumber > uint64_t(limiter.latency)) {
            preamp = --preampRemaining == 0 ? preampTarget : preampRising ? preamp * preampStep : preamp + preampStep;
        }
        const double level = preamp;
        if (level > peakLevel) peakLevel = level;
        if (level != 1.0) {
            for (int c = 0; c < channels; ++c) samples[c] = float(double(samples[c]) * level);
        }
    }
    void report(double gain) {
        float value = float(gain), old = meterGain.load(std::memory_order_relaxed);
        while (value < old && !meterGain.compare_exchange_weak(old, value, std::memory_order_relaxed)) {}
        lastRender.store(nowNanos(), std::memory_order_release);
    }
};

extern "C" {
lj_equalizer *lj_eq_create(int rate, int channels) {
    if (rate <= 0 || rate > 768000 || channels <= 0 || channels > kMaxChannels) return nullptr;
    try { return new lj_equalizer(rate, channels); } catch (...) { return nullptr; }
}
void lj_eq_destroy(lj_equalizer *eq) { delete eq; }
void lj_eq_set_settings(lj_equalizer *eq, int enabled, const int32_t *levels, int bass, int preamp) {
    if (!eq || !levels) return;
    const ToneKey tone = toneKey(enabled, levels, bass);
    if (!eq->tonePublished || tone != eq->publishedTone) {
        eq->mailbox.publish(Config(eq->rate, enabled, levels, bass));
        eq->publishedTone = tone; eq->tonePublished = true;
    }
    eq->preampPublished.store(preampGain(preamp), std::memory_order_release);
}
void lj_eq_settle_preamp(lj_equalizer *eq) {
    if (!eq) return;
    const double cap = eq->preampPublished.load(std::memory_order_acquire);
    double prev = eq->settledCeiling.load(std::memory_order_relaxed);
    while ((prev == 0.0 || cap < prev) &&
           !eq->settledCeiling.compare_exchange_weak(prev, cap, std::memory_order_release, std::memory_order_relaxed)) {}
}
void lj_eq_reset(lj_equalizer *eq) {
    if (!eq) return;
    eq->mailbox.consume(); eq->banks[0].configure(eq->mailbox.current(), eq->channels);
    eq->active = 0; eq->transitioning = false; eq->transitionPosition = 0;
    const double snapped = eq->snappedLevel.exchange(0.0, std::memory_order_acq_rel);
    if (snapped > 0.0) {
        eq->preamp = eq->preampTarget = snapped;
        eq->preampStep = 0; eq->preampRemaining = 0; eq->preampRising = false; eq->startLevelSeeded = false;
    }
    const double cap = eq->settledCeiling.exchange(0.0, std::memory_order_acq_rel);
    if (cap > 0.0 && (cap < eq->preamp || (cap == eq->preamp && eq->preampRemaining > 0))) {
        eq->preamp = eq->preampTarget = cap;
        eq->preampStep = 0; eq->preampRemaining = 0; eq->preampRising = false; eq->startLevelSeeded = false;
    }
    // A new stream (a seek, a track change, a restart) keeps a rise under way, an unrendered raise made while paused,
    // or an explicit start level; a route switch while stopped called lj_eq_snap_preamp above, so its level holds.
    const double published = eq->preampPublished.load(std::memory_order_acquire);
    const int remaining = (eq->preampRising && eq->preampRemaining > 0 && published == eq->preampTarget)
        ? eq->preampRemaining : eq->riseFrames;
    eq->preampStep = 0; eq->preampRemaining = 0; eq->preampRising = false; eq->startLevelSeeded = false;
    if (published > eq->preamp && eq->preamp > 0) {
        eq->preampTarget = published; eq->preampRising = true; eq->preampRemaining = remaining;
        eq->preampStep = std::pow(published / eq->preamp, 1.0 / remaining);
    } else {
        eq->preamp = eq->preampTarget = published;
    }
    eq->limiter.reset(); eq->priming = eq->limiter.latency; eq->pending = 0; eq->fadePosition = eq->fadeFrames;
    eq->ditherState = kInitialDitherSeed;
    eq->draining = false; eq->peakLevel = 0;
    eq->meterGain.store(1); eq->lastRender.store(0);
}
void lj_eq_fade_in(lj_equalizer *eq) { if (eq) eq->fadePosition = 0; }
int lj_eq_latency_frames(const lj_equalizer *eq) { return eq ? eq->limiter.latency : 0; }
double lj_eq_current_level(const lj_equalizer *eq) {
    if (!eq) return 1.0;
    const double snapped = eq->snappedLevel.load(std::memory_order_acquire);
    double base = snapped > 0.0 ? snapped : eq->preamp;
    const double cap = eq->settledCeiling.load(std::memory_order_acquire);
    return (cap > 0.0 && cap < base) ? cap : base;
}
double lj_eq_rising_level(const lj_equalizer *eq) {
    if (!eq || eq->snappedLevel.load(std::memory_order_acquire) > 0.0) return 0.0;
    if (!(eq->preampRising && eq->preampRemaining > 0)) return 0.0;
    const double cap = eq->settledCeiling.load(std::memory_order_acquire);
    return (cap > 0.0 && cap <= eq->preamp) ? 0.0 : eq->preamp;
}
double lj_eq_pending_raise_level(const lj_equalizer *eq) {
    if (!eq || lj_eq_rising_level(eq) > 0.0) return 0.0;
    const double base = lj_eq_current_level(eq);
    return eq->preampPublished.load(std::memory_order_acquire) > base ? base : 0.0;
}
double lj_eq_take_peak_level(lj_equalizer *eq) {
    if (!eq) return 0.0;
    const double peak = eq->peakLevel;
    eq->peakLevel = 0;
    return peak;
}
double lj_eq_level_ahead(const lj_equalizer *eq, int frames) {
    if (!eq) return 1.0;
    // What the next block's first frame starts from: a snap holds at once, up or down; a settle only lowers.
    const double snapped = eq->snappedLevel.load(std::memory_order_acquire);
    const double target = eq->preampPublished.load(std::memory_order_acquire);
    double base = snapped > 0.0 ? snapped : eq->preamp;
    bool ramping = snapped <= 0.0 && eq->preampRemaining > 0;
    const double cap = eq->settledCeiling.load(std::memory_order_acquire);
    if (cap > 0.0 && std::min(cap, target) < base) { base = std::min(cap, target); ramping = false; }
    if (target <= base) {
        // Steady, or falling from here; a fresh core takes a lower level before its first frame.
        const bool fresh = eq->limiter.frameNumber <= uint64_t(eq->limiter.latency) && !eq->startLevelSeeded;
        return target < base && target != eq->preampTarget && fresh ? target : base;
    }
    if (frames <= 0 || !(base > 0)) return base;
    // The rise under way keeps its step; a level published since starts a new one over the full second.
    if (ramping && eq->preampRising && target == eq->preampTarget) {
        return frames >= eq->preampRemaining ? target : std::min(target, base * std::pow(eq->preampStep, frames));
    }
    return frames >= eq->riseFrames ? target : std::min(target, base * std::pow(target / base, double(frames) / eq->riseFrames));
}
void lj_eq_snap_preamp(lj_equalizer *eq) {
    if (!eq) return;
    const double target = eq->preampPublished.load(std::memory_order_acquire);
    eq->settledCeiling.store(0.0, std::memory_order_release);
    eq->snappedLevel.store(target, std::memory_order_release);
}
void lj_eq_start_level(lj_equalizer *eq, double level) {
    if (!eq || !(level > 0) || level > 1) return;
    eq->snappedLevel.store(0.0, std::memory_order_relaxed);
    eq->settledCeiling.store(0.0, std::memory_order_relaxed);
    eq->preamp = level; eq->preampTarget = level; eq->preampStep = 0; eq->preampRemaining = 0;
    eq->preampRising = false; eq->startLevelSeeded = true;
}
int lj_eq_channel_count(const lj_equalizer *eq) { return eq ? eq->channels : 0; }
void lj_eq_process_f32(lj_equalizer *eq, float *data, int count) {
    if (!eq || !data || count <= 0) return;
    ScopedDenormals denormals; eq->beginBlock(); double minimum = 1;
    const size_t stride = size_t(eq->channels);
    for (int i = 0; i < count; ++i) { eq->frame(data + size_t(i) * stride); minimum = std::min(minimum, eq->limiter.currentGain); }
    eq->report(minimum);
}
void lj_eq_process_planar(lj_equalizer *eq, float *const *data, int count) {
    if (!eq || !data || count <= 0) return;
    ScopedDenormals denormals; eq->beginBlock(); float frame[kMaxChannels]; double minimum = 1;
    for (int i = 0; i < count; ++i) {
        for (int c = 0; c < eq->channels; ++c) frame[c] = data[c][i];
        eq->frame(frame); minimum = std::min(minimum, eq->limiter.currentGain);
        for (int c = 0; c < eq->channels; ++c) data[c][i] = frame[c];
    }
    eq->report(minimum);
}
int lj_eq_render_s16(lj_equalizer *eq, const void *input, void *output, int count) {
    if (!eq || !input || !output || count <= 0) return 0;
    ScopedDenormals denormals; eq->beginBlock(); float frame[kMaxChannels]; double minimum = 1; int written = 0;
    eq->draining = false;
    const size_t stride = size_t(eq->channels);
    const auto *in = static_cast<const unsigned char *>(input); auto *out = static_cast<unsigned char *>(output);
    for (int i = 0; i < count; ++i) {
        for (int c = 0; c < eq->channels; ++c) { int16_t sample; std::memcpy(&sample, in + (size_t(i) * stride + size_t(c)) * 2, 2); frame[c] = sample / 32768.0f; }
        eq->frame(frame); minimum = std::min(minimum, eq->limiter.currentGain); ++eq->pending;
        if (eq->priming > 0) --eq->priming;
        else {
            const bool dither = !eq->unityBypass();
            for (int c = 0; c < eq->channels; ++c) { int16_t sample = quantize(frame[c], dither, eq->ditherState); std::memcpy(out + (size_t(written) * stride + size_t(c)) * 2, &sample, 2); }
            ++written; --eq->pending;
        }
    }
    eq->report(minimum); return written;
}
int lj_eq_render_s16_to_f32(lj_equalizer *eq, const void *input, void *output, int count) {
    if (!eq || !input || !output || count <= 0) return 0;
    ScopedDenormals denormals; eq->beginBlock(); float frame[kMaxChannels]; double minimum = 1; int written = 0;
    eq->draining = false;
    const size_t stride = size_t(eq->channels);
    const auto *in = static_cast<const unsigned char *>(input); auto *out = static_cast<unsigned char *>(output);
    for (int i = 0; i < count; ++i) {
        for (int c = 0; c < eq->channels; ++c) { int16_t sample; std::memcpy(&sample, in + (size_t(i) * stride + size_t(c)) * 2, 2); frame[c] = sample / 32768.0f; }
        eq->frame(frame); minimum = std::min(minimum, eq->limiter.currentGain); ++eq->pending;
        if (eq->priming > 0) --eq->priming;
        else {
            for (int c = 0; c < eq->channels; ++c) std::memcpy(out + (size_t(written) * stride + size_t(c)) * sizeof(float), &frame[c], sizeof(float));
            ++written; --eq->pending;
        }
    }
    eq->report(minimum); return written;
}
int lj_eq_pending_frames(const lj_equalizer *eq) { return eq ? eq->pending : 0; }
int lj_eq_drain_s16(lj_equalizer *eq, void *output, int capacity) {
    if (!eq || !output || capacity <= 0) return 0;
    ScopedDenormals denormals; float frame[kMaxChannels]; double minimum = 1; int written = 0;
    const size_t stride = size_t(eq->channels);
    auto *out = static_cast<unsigned char *>(output);
    if (eq->pending && !eq->draining) eq->keep();
    while (eq->pending && written < capacity) {
        std::fill(frame, frame + eq->channels, 0); eq->frame(frame); minimum = std::min(minimum, eq->limiter.currentGain);
        if (eq->priming > 0) --eq->priming;
        else {
            const bool dither = !eq->unityBypass();
            for (int c = 0; c < eq->channels; ++c) { int16_t sample = quantize(frame[c], dither, eq->ditherState); std::memcpy(out + (size_t(written) * stride + size_t(c)) * 2, &sample, 2); }
            ++written; --eq->pending;
        }
    }
    if (eq->draining && !eq->pending) eq->resume();
    if (written) eq->report(minimum); return written;
}
int lj_eq_drain_f32(lj_equalizer *eq, void *output, int capacity) {
    if (!eq || !output || capacity <= 0) return 0;
    ScopedDenormals denormals; float frame[kMaxChannels]; double minimum = 1; int written = 0;
    const size_t stride = size_t(eq->channels);
    auto *out = static_cast<unsigned char *>(output);
    if (eq->pending && !eq->draining) eq->keep();
    while (eq->pending && written < capacity) {
        std::fill(frame, frame + eq->channels, 0); eq->frame(frame); minimum = std::min(minimum, eq->limiter.currentGain);
        if (eq->priming > 0) --eq->priming;
        else {
            for (int c = 0; c < eq->channels; ++c) std::memcpy(out + (size_t(written) * stride + size_t(c)) * sizeof(float), &frame[c], sizeof(float));
            ++written; --eq->pending;
        }
    }
    if (eq->draining && !eq->pending) eq->resume();
    if (written) eq->report(minimum); return written;
}
float lj_eq_take_meter_gain(lj_equalizer *eq) {
    if (!eq) return 1;
    const float value = eq->meterGain.exchange(1, std::memory_order_relaxed);
    const uint64_t last = eq->lastRender.load(std::memory_order_acquire);
    return last && nowNanos() - last <= 500000000 ? value : 1;
}
float lj_eq_frequency_response(int rate, int enabled, const int32_t *levels, int bass, const float *frequencies, float *out, int count) {
    if (rate <= 0 || !levels || !frequencies || !out || count < 0) return 0;
    const Config config(rate, enabled, levels, bass);
    for (int i = 0; i < count; ++i) out[i] = float(config.response(frequencies[i], rate));
    return float(config.headroom);
}
}
