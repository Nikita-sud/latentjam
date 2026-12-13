// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Test-only reference driver: runs the app's C++ equalizer and loudness meter (the real sources
// under core/audio-dsp/src/main/cpp, compiled with the flags of their CMakeLists.txt) on a command
// script, reading PCM from one binary file and writing every result to another, so the Rust port
// can be compared byte for byte. Never linked into the crate.
//
//   lj_dsp_ref SCRIPT INPUT OUTPUT     run a script (format: see tests/reference.rs)
//   lj_dsp_ref bench                   print equalizer / loudness speed (x realtime)
#include "lj_equalizer.h"
#include "lj_loudness.h"
#include "vendor/libebur128/ebur128.h"
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

static FILE *in_file, *out_file;
static void fail(const char *what) { std::fprintf(stderr, "lj_dsp_ref: %s\n", what); std::exit(2); }
template <typename T> static void get(T *data, size_t n) { if (n && std::fread(data, sizeof(T), n, in_file) != n) fail("short input"); }
template <typename T> static void put(const T *data, size_t n) { if (n && std::fwrite(data, sizeof(T), n, out_file) != n) fail("short write"); }
template <typename T> static void put1(T value) { put(&value, 1); }

static double bench_seconds(void (*body)()) {
    auto start = std::chrono::steady_clock::now();
    body();
    return std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
}

static const int kBenchRate = 44100, kBenchSeconds = 60;
static std::vector<float> bench_signal() {
    std::vector<float> s(size_t(kBenchRate) * kBenchSeconds * 2);
    uint64_t x = 0x1234567;
    for (size_t i = 0; i < s.size(); ++i) {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        s[i] = float(int64_t(x >> 40) - (1 << 23)) / float(1 << 23) * 0.25f;
    }
    return s;
}
static std::vector<float> g_signal;
static int32_t g_levels[10];
static int g_enabled, g_preamp;
static void bench_eq() {
    auto *eq = lj_eq_create(kBenchRate, 2);
    lj_eq_set_settings(eq, g_enabled, g_levels, g_enabled ? 500 : 0, g_preamp); lj_eq_reset(eq);
    std::vector<float> block(512 * 2);
    for (size_t at = 0; at + block.size() <= g_signal.size(); at += block.size()) {
        std::memcpy(block.data(), g_signal.data() + at, block.size() * sizeof(float));
        lj_eq_process_f32(eq, block.data(), 512);
    }
    lj_eq_destroy(eq);
}
static void bench_loudness() {
    auto *m = lj_loudness_create(kBenchRate, 2);
    for (size_t at = 0; at + 4096 * 2 <= g_signal.size(); at += 4096 * 2) lj_loudness_add(m, g_signal.data() + at, 4096);
    double lufs, peak; lj_loudness_finish(m, &lufs, &peak);
    lj_loudness_destroy(m);
}

static int bench() {
    g_signal = bench_signal();
    const double audio = kBenchSeconds;
    for (int i = 0; i < 10; ++i) g_levels[i] = (i % 2 ? -1 : 1) * (300 + 100 * i);
    g_enabled = 1; g_preamp = -600;
    bench_eq();
    double t = bench_seconds(bench_eq);
    std::printf("C++ equalizer, 10 bands + bass, stereo 44.1 kHz: %.1f x realtime (%.3f s for %d s)\n", audio / t, t, kBenchSeconds);
    for (auto &l : g_levels) l = 0;
    g_enabled = 0; g_preamp = 0;
    t = bench_seconds(bench_eq);
    std::printf("C++ equalizer, bypass (flat, unity level), stereo 44.1 kHz: %.1f x realtime (%.3f s)\n", audio / t, t);
    t = bench_seconds(bench_loudness);
    std::printf("C++ loudness meter, stereo 44.1 kHz: %.1f x realtime (%.3f s)\n", audio / t, t);
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && std::strcmp(argv[1], "bench") == 0) return bench();
    if (argc != 4) fail("usage: lj_dsp_ref SCRIPT INPUT OUTPUT | bench");
    std::ifstream script(argv[1]);
    in_file = std::fopen(argv[2], "rb");
    out_file = std::fopen(argv[3], "wb");
    if (!script || !in_file || !out_file) fail("cannot open files");
    lj_equalizer *eq = nullptr;
    int eq_channels = 0;
    lj_loudness *meter = nullptr;
    int meter_channels = 0;
    ebur128_state *eb = nullptr;
    std::string line;
    while (std::getline(script, line)) {
        std::istringstream words(line);
        std::string op;
        if (!(words >> op) || op[0] == '#') continue;
        if (op == "eq_create") {
            int rate, channels; words >> rate >> channels;
            if (eq) lj_eq_destroy(eq);
            eq = lj_eq_create(rate, channels); eq_channels = channels;
            put1<uint8_t>(eq != nullptr);
        } else if (op == "eq_settings") {
            int enabled, bass, preamp; int32_t levels[10];
            words >> enabled; for (auto &l : levels) words >> l; words >> bass >> preamp;
            lj_eq_set_settings(eq, enabled, levels, bass, preamp);
        } else if (op == "eq_settle") { lj_eq_settle_preamp(eq);
        } else if (op == "eq_snap") { lj_eq_snap_preamp(eq);
        } else if (op == "eq_reset") { lj_eq_reset(eq);
        } else if (op == "eq_fade_in") { lj_eq_fade_in(eq);
        } else if (op == "eq_start_level") {
            std::string hex; words >> hex; uint64_t bits = std::stoull(hex, nullptr, 16); double level; std::memcpy(&level, &bits, 8);
            lj_eq_start_level(eq, level);
        } else if (op == "eq_f32" || op == "eq_planar") {
            int frames; words >> frames;
            std::vector<float> data(size_t(frames) * eq_channels); get(data.data(), data.size());
            if (op == "eq_f32") lj_eq_process_f32(eq, data.data(), frames);
            else {
                std::vector<std::vector<float>> planes(eq_channels, std::vector<float>(frames));
                std::vector<float *> pointers(eq_channels);
                for (int c = 0; c < eq_channels; ++c) { for (int i = 0; i < frames; ++i) planes[c][i] = data[size_t(i) * eq_channels + c]; pointers[c] = planes[c].data(); }
                lj_eq_process_planar(eq, pointers.data(), frames);
                for (int c = 0; c < eq_channels; ++c) for (int i = 0; i < frames; ++i) data[size_t(i) * eq_channels + c] = planes[c][i];
            }
            put(data.data(), data.size());
        } else if (op == "eq_s16" || op == "eq_s16f") {
            int frames; words >> frames;
            std::vector<int16_t> data(size_t(frames) * eq_channels); get(data.data(), data.size());
            if (op == "eq_s16") {
                std::vector<int16_t> out(data.size());
                int32_t written = lj_eq_render_s16(eq, data.data(), out.data(), frames);
                put1(written); put(out.data(), size_t(written) * eq_channels);
            } else {
                std::vector<float> out(data.size());
                int32_t written = lj_eq_render_s16_to_f32(eq, data.data(), out.data(), frames);
                put1(written); put(out.data(), size_t(written) * eq_channels);
            }
        } else if (op == "eq_drain_s16") {
            int capacity; words >> capacity;
            std::vector<int16_t> out(size_t(capacity) * eq_channels + 1);
            int32_t written = lj_eq_drain_s16(eq, out.data(), capacity);
            put1(written); put(out.data(), size_t(written) * eq_channels);
        } else if (op == "eq_drain_f32") {
            int capacity; words >> capacity;
            std::vector<float> out(size_t(capacity) * eq_channels + 1);
            int32_t written = lj_eq_drain_f32(eq, out.data(), capacity);
            put1(written); put(out.data(), size_t(written) * eq_channels);
        } else if (op == "eq_query") {
            int frames; words >> frames;
            put1(lj_eq_current_level(eq)); put1(lj_eq_rising_level(eq)); put1(lj_eq_pending_raise_level(eq));
            put1(lj_eq_level_ahead(eq, frames));
            put1<int32_t>(lj_eq_pending_frames(eq)); put1<int32_t>(lj_eq_latency_frames(eq));
        } else if (op == "eq_peak") {
            put1(lj_eq_take_peak_level(eq));
        } else if (op == "eq_response") {
            int rate, enabled, bass, count; int32_t levels[10];
            words >> rate >> enabled; for (auto &l : levels) words >> l; words >> bass >> count;
            std::vector<float> freqs(count), out(count); get(freqs.data(), freqs.size());
            const float headroom = lj_eq_frequency_response(rate, enabled, levels, bass, freqs.data(), out.data(), count);
            put1(headroom); put(out.data(), out.size());
        } else if (op == "ld_create") {
            int rate, channels; words >> rate >> channels;
            if (meter) lj_loudness_destroy(meter);
            meter = lj_loudness_create(rate, channels); meter_channels = channels;
            put1<uint8_t>(meter != nullptr);
        } else if (op == "ld_add") {
            int frames; words >> frames;
            std::vector<float> data(size_t(frames) * meter_channels + 1); get(data.data(), size_t(frames) * meter_channels);
            put1<uint8_t>(lj_loudness_add(meter, data.data(), frames));
        } else if (op == "ld_finish") {
            double lufs = 0, peak = 0;
            const int ok = lj_loudness_finish(meter, &lufs, &peak);
            put1<uint8_t>(ok); put1(ok ? lufs : 0.0); put1(ok ? peak : 0.0);
        } else if (op == "eb_create") {
            int rate, channels, dual; words >> rate >> channels >> dual;
            if (eb) ebur128_destroy(&eb);
            eb = ebur128_init(channels, rate, EBUR128_MODE_I | EBUR128_MODE_TRUE_PEAK | EBUR128_MODE_HISTOGRAM);
            if (dual) ebur128_set_channel(eb, 0, EBUR128_DUAL_MONO);
            put1<uint8_t>(eb != nullptr);
        } else if (op == "eb_add") {
            int frames; words >> frames;
            std::vector<float> data(size_t(frames) * eb->channels + 1); get(data.data(), size_t(frames) * eb->channels);
            ebur128_add_frames_float(eb, data.data(), frames);
        } else if (op == "eb_report") {
            double global; ebur128_loudness_global(eb, &global); put1(global);
            for (unsigned c = 0; c < eb->channels; ++c) {
                double sp, tp; ebur128_sample_peak(eb, c, &sp); ebur128_true_peak(eb, c, &tp);
                put1(sp); put1(tp);
            }
        } else {
            fail(("unknown op " + op).c_str());
        }
    }
    if (eq) lj_eq_destroy(eq);
    if (meter) lj_loudness_destroy(meter);
    if (eb) ebur128_destroy(&eb);
    std::fclose(out_file);
    return 0;
}
