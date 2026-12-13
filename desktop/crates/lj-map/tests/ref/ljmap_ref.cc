// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Test-only reference driver for lj-map: runs the app's C++ map core (ljmap.cc + the vendored
// qdtsne/knncolle headers, unmodified, straight from core/map-native) on matrices read from
// files and writes what it computed, so the Rust port can be compared bit for bit. Never linked
// into the crate. Build: see build.sh next to this file.
//
// Files are little-endian. Matrix: u32 n, u32 dim, n*dim f32 (row-major).
//
//   ljmap_ref real   IN OUT [INITIAL]   LjMapEmbed itself.          OUT: i32 status, n*2 f32
//   ljmap_ref embed  IN OUT [opts]      LjMapEmbed's body without its size cap, with k, threads,
//                                       iterations, warm start and snapshots as options.
//                                       OUT per snapshot: u32 iteration, f32 KL, n*2 f32
//       --k K (60) --threads T (1) --iters N (1000) --snap 1,10,50 (N) --init FILE --nokl
//   ljmap_ref knn    IN OUT --k K       VP-tree search loop of LjMapEmbed.
//                                       OUT per row: u32 count, count*(u32 index, f32 distance)
//   ljmap_ref gauss  IN OUT --k K       neighbours -> compute_gaussian_perplexity (no symmetrize)
//   ljmap_ref affin  IN OUT --k K       ... -> symmetrize_matrix. OUT as knn (index, probability)
//   ljmap_ref rng    OUT N DIM COUNT    mt19937_64(1234567890*N+DIM) COUNT outputs (u64), then
//                                       the xorshift start jitter for N points (n*2 f32), cold.
//   ljmap_ref cancel IN LIMIT           LjMapEmbed with an is_active that allows LIMIT calls;
//                                       prints "status calls".
//   ljmap_ref libm   OUT                expf/logf of a fixed list of inputs (f32 pairs).

#include "ljmap.h"
#include "qdtsne/qdtsne.hpp"

#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <random>
#include <string>
#include <vector>

namespace {

struct Matrix {
    std::uint32_t n = 0, dim = 0;
    std::vector<float> data;
};

Matrix read_matrix(const char* path) {
    Matrix m;
    FILE* f = std::fopen(path, "rb");
    if (!f) { std::perror(path); std::exit(9); }
    if (std::fread(&m.n, 4, 1, f) != 1 || std::fread(&m.dim, 4, 1, f) != 1) std::exit(9);
    m.data.resize(static_cast<std::size_t>(m.n) * m.dim);
    if (!m.data.empty() && std::fread(m.data.data(), 4, m.data.size(), f) != m.data.size()) std::exit(9);
    std::fclose(f);
    return m;
}

struct Out {
    FILE* f;
    explicit Out(const char* path) : f(std::fopen(path, "wb")) { if (!f) { std::perror(path); std::exit(9); } }
    ~Out() { std::fclose(f); }
    template <class T> void put(const T& v) { std::fwrite(&v, sizeof(T), 1, f); }
    void floats(const float* p, std::size_t count) { std::fwrite(p, 4, count, f); }
};

struct Args {
    int k = 60, threads = 1, iters = 1000;
    std::vector<int> snaps;
    std::string init;
    bool kl = true;
};

Args parse(int argc, char** argv, int from) {
    Args a;
    for (int i = from; i < argc; ++i) {
        std::string s = argv[i];
        auto next = [&]() { if (i + 1 >= argc) std::exit(8); return std::string(argv[++i]); };
        if (s == "--k") a.k = std::stoi(next());
        else if (s == "--threads") a.threads = std::stoi(next());
        else if (s == "--iters") a.iters = std::stoi(next());
        else if (s == "--init") a.init = next();
        else if (s == "--nokl") a.kl = false;
        else if (s == "--snap") {
            std::string v = next();
            std::size_t p = 0;
            while (p < v.size()) {
                std::size_t q = v.find(',', p);
                if (q == std::string::npos) q = v.size();
                a.snaps.push_back(std::stoi(v.substr(p, q - p)));
                p = q + 1;
            }
        } else { std::fprintf(stderr, "unknown option %s\n", s.c_str()); std::exit(8); }
    }
    if (a.snaps.empty()) a.snaps.push_back(a.iters);
    return a;
}

double now() {
    return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

// The neighbour loop of LjMapEmbed, with k as a parameter.
qdtsne::NeighborList<int, float> neighbours(const Matrix& m, int k) {
    const int n = m.n, dim = m.dim;
    qdtsne::NeighborList<int, float> nearest(n);
    knncolle::VptreeBuilder<int, float, float> builder(
        std::make_shared<knncolle::EuclideanDistance<float, float>>());
    auto index = builder.build_unique(knncolle::SimpleMatrix<int, float>(dim, n, m.data.data()));
    auto search = index->initialize();
    std::vector<int> indices;
    std::vector<float> distances;
    for (int i = 0; i < n; ++i) {
        search->search(i, k, &indices, &distances);
        auto& neighbors = nearest[i];
        neighbors.reserve(k);
        for (std::size_t j = 0; j < indices.size(); ++j) neighbors.emplace_back(indices[j], distances[j]);
    }
    return nearest;
}

void write_lists(const char* path, const qdtsne::NeighborList<int, float>& lists) {
    Out out(path);
    for (const auto& l : lists) {
        out.put(static_cast<std::uint32_t>(l.size()));
        for (const auto& e : l) { out.put(static_cast<std::uint32_t>(e.first)); out.put(e.second); }
    }
}

qdtsne::Options ljmap_options(int threads, int iters) {
    qdtsne::Options options;
    options.perplexity = 20;
    options.theta = 0.5;
    options.max_iterations = iters;
    options.eta = 800;
    options.num_threads = threads;
    options.leaf_approximation = false;
    options.early_exaggeration_iterations = 250;
    options.momentum_switch_iterations = 250;
    return options;
}

// LjMapEmbed's start positions.
std::vector<float> start(int n, const float* initial) {
    std::vector<float> y(n * 2);
    std::uint64_t seed = 0x1A7E27 | 1;
    for (int i = 0; i < n * 2; ++i) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        const float random = static_cast<float>(static_cast<double>(seed >> 11) / (1ULL << 53)) * 2.f - 1.f;
        y[i] = initial ? initial[i] + random * 1e-3f : random * 1e-2f;
    }
    return y;
}

int cmd_embed(int argc, char** argv) {
    Matrix m = read_matrix(argv[2]);
    Args a = parse(argc, argv, 4);
    std::vector<float> warm;
    if (!a.init.empty()) { Matrix w = read_matrix(a.init.c_str()); warm = w.data; }
    double t0 = now();
    auto nearest = neighbours(m, a.k);
    double t1 = now();
    auto status = qdtsne::initialize<2>(std::move(nearest), ljmap_options(a.threads, a.iters));
    double t2 = now();
    auto y = start(m.n, warm.empty() ? nullptr : warm.data());
    Out out(argv[3]);
    std::size_t next = 0;
    double spent_kl = 0;
    for (int iteration = 1; iteration <= a.iters; ++iteration) {
        status.run(y.data(), iteration);
        while (next < a.snaps.size() && a.snaps[next] == iteration) {
            double k0 = now();
            float kl = a.kl ? status.cost(y.data()) : 0.f;
            spent_kl += now() - k0;
            out.put(static_cast<std::uint32_t>(iteration));
            out.put(kl);
            out.floats(y.data(), y.size());
            ++next;
        }
    }
    double t3 = now();
    std::fprintf(stderr, "knn %.3f affinities %.3f optimise %.3f total %.3f s\n", t1 - t0, t2 - t1,
                 t3 - t2 - spent_kl, t3 - t0 - spent_kl);
    return 0;
}

int cmd_real(int argc, char** argv) {
    Matrix m = read_matrix(argv[2]);
    std::vector<float> warm;
    if (argc > 4) { Matrix w = read_matrix(argv[4]); warm = w.data; }
    std::vector<float> y(static_cast<std::size_t>(m.n) * 2, 0.f);
    int status = LjMapEmbed(m.data.data(), m.n, m.dim, warm.empty() ? nullptr : warm.data(), y.data(), nullptr, nullptr);
    Out out(argv[3]);
    out.put(static_cast<std::int32_t>(status));
    out.floats(y.data(), y.size());
    return 0;
}

int cmd_lists(int argc, char** argv, int stage) {
    Matrix m = read_matrix(argv[2]);
    Args a = parse(argc, argv, 4);
    auto nearest = neighbours(m, a.k);
    if (stage >= 1) {
        float perp = nearest.size() ? static_cast<float>(nearest.front().size()) / 3 : 20.f;
        qdtsne::internal::compute_gaussian_perplexity(nearest, perp, 1);
    }
    if (stage >= 2) qdtsne::internal::symmetrize_matrix(nearest);
    write_lists(argv[3], nearest);
    return 0;
}

int cmd_rng(char** argv) {
    const std::uint64_t n = std::strtoull(argv[3], nullptr, 10), dim = std::strtoull(argv[4], nullptr, 10);
    const std::size_t count = std::strtoull(argv[5], nullptr, 10);
    std::mt19937_64 rng(static_cast<std::uint64_t>(1234567890ull * n + dim));
    Out out(argv[2]);
    for (std::size_t i = 0; i < count; ++i) out.put(static_cast<std::uint64_t>(rng()));
    auto y = start(static_cast<int>(n), nullptr);
    out.floats(y.data(), y.size());
    return 0;
}

struct Budget { int calls = 0; int limit; };
int budget_active(void* context) { auto& b = *static_cast<Budget*>(context); return b.calls++ < b.limit; }

int cmd_cancel(char** argv) {
    Matrix m = read_matrix(argv[2]);
    Budget b{0, std::atoi(argv[3])};
    std::vector<float> y(static_cast<std::size_t>(m.n) * 2, 123.f);
    int status = LjMapEmbed(m.data.data(), m.n, m.dim, nullptr, y.data(), budget_active, &b);
    bool untouched = true;
    for (float v : y) untouched = untouched && v == 123.f;
    std::printf("%d %d %d\n", status, b.calls, untouched ? 1 : 0);
    return 0;
}

int cmd_libm(char** argv) {
    // A deterministic spread of arguments: the kinds of values the perplexity search feeds expf
    // (-beta * squared delta, mostly in [-100, 0]) and logf (sums in [1, 60], 20).
    Out out(argv[2]);
    std::uint64_t s = 42;
    for (int i = 0; i < 1000000; ++i) {
        s = s * 6364136223846793005ull + 1442695040888963407ull;
        float u = static_cast<float>((s >> 40) / 16777216.0);
        float xe = -120.f * u;
        float xl = 1.f + 80.f * u;
        out.put(std::exp(xe));
        out.put(std::log(xl));
    }
    return 0;
}

}  // namespace

int main(int argc, char** argv) {
    if (argc < 3) { std::fprintf(stderr, "usage: see the comment at the top of ljmap_ref.cc\n"); return 8; }
    std::string cmd = argv[1];
    if (cmd == "embed" && argc >= 4) return cmd_embed(argc, argv);
    if (cmd == "real" && argc >= 4) return cmd_real(argc, argv);
    if (cmd == "knn" && argc >= 4) return cmd_lists(argc, argv, 0);
    if (cmd == "gauss" && argc >= 4) return cmd_lists(argc, argv, 1);
    if (cmd == "affin" && argc >= 4) return cmd_lists(argc, argv, 2);
    if (cmd == "rng" && argc >= 6) return cmd_rng(argv);
    if (cmd == "cancel" && argc >= 4) return cmd_cancel(argv);
    if (cmd == "libm") return cmd_libm(argv);
    std::fprintf(stderr, "bad arguments\n");
    return 8;
}
