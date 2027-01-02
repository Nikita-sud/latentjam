/* Copyright (c) 2026 LatentJam Project; SPDX-License-Identifier: Apache-2.0 */
// LjBatchDots against a portable reference on the host: exact bit parity over ragged dimensions, row
// counts, an aliased query and non-finite inputs, then first/warm timings when given an argument. Built by
// ../../main/cpp/CMakeLists.txt (-DLJ_INFERENCE_TESTS=ON). Exit codes: 0 verified, 1 mismatch, 2 the kernel wrote
// output while reporting unsupported, 77 no kernel on this CPU (nothing verified).
#include "ljdots.h"
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <random>
#include <vector>
#pragma clang fp contract(off)

static void Portable(const float* m, int dim, const float* q, const int32_t* rows, int count, float* out) {
  for (int r = 0; r < count; ++r) {
    float sum = 0;
    for (int d = 0; d < dim; ++d) sum += m[rows[r] * dim + d] * q[d];
    out[rows[r]] = sum;
  }
}
static uint32_t Bits(float x) { uint32_t bits; memcpy(&bits, &x, 4); return bits; }
static bool Same(float a, float b) { return Bits(a) == Bits(b) || (std::isnan(a) && std::isnan(b)); }

// One anchored pass. The reference uses raw rows and the Kotlin update rule, including
// the first minimum on equal slots. Different summation orders change real queues.
static bool CheckHub(int n, int dim, int anchors, bool ties = false) {
  std::mt19937 rng(9235);
  std::uniform_real_distribution<float> value(-0.5f, 0.5f);
  std::vector<float> matrix(n * dim);
  for (auto& x : matrix) x = ties ? float(int(rng() % 3) - 1) : value(rng);
  std::vector<int32_t> ids(n);
  for (int r = 0; r < n; ++r) ids[r] = r;
  if (n > anchors) std::shuffle(ids.begin(), ids.end(), rng);
  std::vector<float> packed((anchors + 7) / 8 * 8 * dim);
  for (int c = 0; c < anchors; ++c)
    for (int d = 0; d < dim; ++d)
      packed[(c / 8 * dim + d) * 8 + c % 8] = matrix[ids[c] * dim + d];
  const int k = std::min(anchors - 1, 10);
  for (int first = 0; first < n; first += 128) {
    const int count = std::min(128, n - first);
    float result[129] = {};
    result[count] = -99.f;
    if (!LjHubBlock(packed.data(), ids.data(), anchors, dim, matrix.data() + first * dim,
                    first, count, k, result) || result[count] != -99.f) return false;
    for (int r = first; r < first + count; ++r) {
      float top[10];
      std::fill_n(top, k, -std::numeric_limits<float>::infinity());
      for (int c = 0; c < anchors; ++c) {
        if (ids[c] == r) continue;
        float dot = 0;
        for (int d = 0; d < dim; ++d)
          dot += matrix[r * dim + d] * matrix[ids[c] * dim + d];
        auto worst = std::min_element(top, top + k);
        if (dot > *worst) *worst = dot;
      }
      float sum = 0;
      for (int t = 0; t < k; ++t) sum += top[t];
      if (Bits(sum / k) != Bits(result[r - first])) {
        fprintf(stderr, "hub mismatch rows=%d dim=%d anchors=%d row=%d\n", n, dim, anchors, r);
        return false;
      }
    }
  }
  return true;
}

// LjBatchDots has no portable fallback: on a CPU without its kernel it returns 0 and writes nothing, so
// this test has verified nothing and must not look like a pass. 77 is the conventional "skipped" status
// (nothing here registers with CTest, so the shell and the caller are the only readers).
static constexpr int kSkipped = 77;

int main(int argc, char**) {
  std::mt19937 random(71236);
  std::uniform_real_distribution<float> values(-1, 1);
  size_t checked = 0;
  for (int dim : {1, 3, 7, 16, 17, 33, 384, 768, 960}) {
    const int n = 103;
    std::vector<float> matrix(n * dim), query(dim + 7);
    for (float& v : matrix) v = values(random);
    for (float& v : query) v = values(random);
    std::vector<int32_t> rows(n);
    for (int i = 0; i < n; ++i) rows[i] = i;
    std::shuffle(rows.begin(), rows.end(), random);
    for (int count : {0, 1, 7, 8, 9, 15, 16, 17, 101, 103}) {
      for (int variant = 0; variant < 3; ++variant) {
        // Variant 1 aliases query into matrix; variant 2 covers infinities, NaNs and vector/scalar tails.
        auto testMatrix = matrix, testQuery = query;
        const float* q = variant == 1 ? testMatrix.data() + dim : testQuery.data() + 7;
        if (variant == 2) {
          testQuery.back() = std::numeric_limits<float>::infinity();
          testMatrix[rows[0] * dim + dim - 1] = 0.f;
          testMatrix[rows[7] * dim + dim - 1] = -std::numeric_limits<float>::infinity();
        }
        std::vector<float> expected(n, -1234.5f), actual = expected;
        Portable(testMatrix.data(), dim, q, rows.data(), count, expected.data());
        if (!LjBatchDots(testMatrix.data(), dim, q, rows.data(), count, actual.data())) {
          // Reported unsupported: it must have written nothing, and nothing has been checked here.
          if (actual != std::vector<float>(n, -1234.5f)) return 2;
          fprintf(stderr, "LjBatchDots skipped: no kernel on this architecture, output preserved, "
                          "nothing verified (exit %d)\n", kSkipped);
          return kSkipped;
        }
        for (int i = 0; i < n; ++i) {
          if (!Same(expected[i], actual[i])) {
            fprintf(stderr, "Mismatch dim=%d count=%d variant=%d row=%d expected=%08x got=%08x\n",
                    dim, count, variant, i, Bits(expected[i]), Bits(actual[i]));
            return 1;
          }
          ++checked;
        }
      }
    }
  }
  printf("LjBatchDots parity passed: %zu outputs (finite bits exact; nonfinite classes equal)\n", checked);
  if (!CheckHub(8, 1, 8) || !CheckHub(9, 7, 9) || !CheckHub(129, 17, 25, true) ||
      !CheckHub(798, 384, 798) || !CheckHub(2047, 384, 1024) || !CheckHub(2048, 384, 1024)) return 1;
  printf("LjHubBlock parity passed: tails, ties, 798, 2047, 2048 rows and 1024 anchors\n");
  if (argc < 2) return 0;
  for (int n : {3000, 10000}) {
    constexpr int dim = 960;
    std::vector<float> matrix(n * dim), query(dim), output(n);
    std::vector<int32_t> rows(n);
    for (float& v : matrix) v = values(random);
    for (float& v : query) v = values(random);
    for (int r = 0; r < n; ++r) rows[r] = r;
    for (int implementation = 0; implementation < 2; ++implementation) {
      std::vector<double> times;
      double first = 0;
      volatile float consume = 0;
      for (int run = 0; run < 36; ++run) {
        const auto start = std::chrono::steady_clock::now();
        if (implementation) LjBatchDots(matrix.data(), dim, query.data(), rows.data(), n, output.data());
        else Portable(matrix.data(), dim, query.data(), rows.data(), n, output.data());
        const double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count();
        if (run == 0) first = ms;
        if (run >= 5) times.push_back(ms);
        consume = consume + output[run % n];
      }
      std::sort(times.begin(), times.end());
      printf("LjBatchDots bench rows=%d kernel=%s first_ms=%.3f median_ms=%.3f checksum=%.8g\n",
             n, implementation ? "AoS8" : "scalar", first, times[times.size()/2], float(consume));
    }
  }
}
