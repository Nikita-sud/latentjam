// SPDX-License-Identifier: Apache-2.0
#include "ljmap.h"
#include <jni.h>
#include <algorithm>
#if defined(__aarch64__)
#include <arm_neon.h>
#endif
#include <vector>
namespace {
struct Cancellation { JNIEnv* env; jobject callback; jmethodID method; };
int active(void* opaque) {
    auto* c = static_cast<Cancellation*>(opaque);
    if (c->env->ExceptionCheck()) return 0;
    const bool value = c->env->CallBooleanMethod(c->callback, c->method);
    return !c->env->ExceptionCheck() && value;
}
}
extern "C" JNIEXPORT jint JNICALL
Java_io_github_nikitasud_latentjam_smart_cluster_NativeMapBridge_embed(
    JNIEnv* env, jobject, jfloatArray input, jint n, jint dim, jfloatArray initial,
    jfloatArray output, jobject callback) {
    if (!input || !output || !callback || n < 61 || n > 3000 || dim < 1 || dim > 50) return 2;
    if (env->GetArrayLength(input) != n * dim || env->GetArrayLength(output) != n * 2 ||
        (initial && env->GetArrayLength(initial) != n * 2)) return 2;
    auto clazz = env->GetObjectClass(callback);
    auto method = env->GetMethodID(clazz, "isActive", "()Z");
    env->DeleteLocalRef(clazz);
    if (!method || env->ExceptionCheck()) return 3;
    try {
        std::vector<float> rows(n * dim), y(n * 2), warm(initial ? n * 2 : 0);
        env->GetFloatArrayRegion(input, 0, n * dim, rows.data());
        if (initial) env->GetFloatArrayRegion(initial, 0, n * 2, warm.data());
        if (env->ExceptionCheck()) return 3;
        Cancellation c{env, callback, method};
        int result = LjMapEmbed(rows.data(), n, dim, initial ? warm.data() : nullptr, y.data(), active, &c);
        if (env->ExceptionCheck()) return 3; // Preserve the pending Java exception.
        if (result == 0) env->SetFloatArrayRegion(output, 0, n * 2, y.data());
        return result;
    } catch (...) { return 3; }
}


#if defined(__aarch64__)
namespace {
// Like Desktop's average-linkage ByFours path, compute independent pairs side by
// side. Each pair keeps Kotlin's four Double sums for d % 4 and its scalar tail.
// A product of two widened finite floats is exact in double precision.
void regionDots(const float* query, const float* rows, int count, int dim, double* out) {
    for (int j = 0; j < count; j += 4) {
        const int width = std::min(4, count - j);
        const float* other[4];
        for (int k = 0; k < 4; ++k) other[k] = rows + (j + std::min(k, width - 1)) * dim;
        float64x2_t low[4] = {}, high[4] = {};
        int d = 0;
        for (; d + 4 <= dim; d += 4) {
            const auto q = vld1q_f32(query + d);
            const auto qlow = vcvt_f64_f32(vget_low_f32(q));
            const auto qhigh = vcvt_high_f64_f32(q);
            for (int k = 0; k < 4; ++k) {
                const auto v = vld1q_f32(other[k] + d);
                low[k] = vfmaq_f64(low[k], qlow, vcvt_f64_f32(vget_low_f32(v)));
                high[k] = vfmaq_f64(high[k], qhigh, vcvt_high_f64_f32(v));
            }
        }
        for (int k = 0; k < width; ++k) {
            double dot = vaddvq_f64(low[k]) + vaddvq_f64(high[k]);
            for (int t = d; t < dim; ++t) dot += double(query[t]) * other[k][t];
            out[j + k] = dot;
        }
    }
}
}
#endif

extern "C" JNIEXPORT jint JNICALL
Java_io_github_nikitasud_latentjam_smart_cluster_NativeMapBridge_distances(
    JNIEnv* env, jobject, jfloatArray input, jint n, jint dim, jdoubleArray inverseNorms,
    jdoubleArray output, jobject callback) {
    if (!input || !inverseNorms || !output || !callback || n < 2 || n > 3000 || dim < 1 || dim > 1344 ||
        env->IsSameObject(inverseNorms, output) || env->GetArrayLength(input) < n * dim ||
        env->GetArrayLength(inverseNorms) != n || env->GetArrayLength(output) != n * (n - 1) / 2) return 2;
#if !defined(__aarch64__)
    return 3;
#else
    auto clazz = env->GetObjectClass(callback);
    if (!clazz) return 3;
    auto method = env->GetMethodID(clazz, "isActive", "()Z");
    env->DeleteLocalRef(clazz);
    if (!method || env->ExceptionCheck()) return 3;
    Cancellation c{env, callback, method};
    try {
        // Copy tiles only. No pinned arrays across JNI callbacks, no second distance
        // matrix. Scratch stays under 500 KiB even for 3000 rows of width 1344.
        constexpr int height = 16, width = 64;
        std::vector<float> queries(height * dim), columns(width * dim);
        std::vector<double> inverse(n);
        double dots[width];
        env->GetDoubleArrayRegion(inverseNorms, 0, n, inverse.data());
        if (env->ExceptionCheck()) return 3;
        for (int base = 1; base < n; base += height) {
            const int end = std::min(base + height, n);
            env->GetFloatArrayRegion(input, base * dim, (end - base) * dim, queries.data());
            if (env->ExceptionCheck()) return 3;
            for (int col = 0; col < end - 1; col += width) {
                if (!active(&c)) return 1;
                const int count = std::min(width, end - 1 - col);
                env->GetFloatArrayRegion(input, col * dim, count * dim, columns.data());
                if (env->ExceptionCheck()) return 3;
                for (int i = std::max(base, col + 1); i < end; ++i) {
                    const int length = std::min(count, i - col);
                    regionDots(queries.data() + (i - base) * dim, columns.data(), length, dim, dots);
                    for (int j = 0; j < length; ++j) {
                        dots[j] = std::clamp(1.0 - dots[j] * (inverse[i] * inverse[col + j]), 0.0, 2.0);
                    }
                    env->SetDoubleArrayRegion(output, i * (i - 1) / 2 + col, length, dots);
                    if (env->ExceptionCheck()) return 3;
                }
            }
        }
        return 0;
    } catch (...) {
        return 3;
    }
#endif
}
