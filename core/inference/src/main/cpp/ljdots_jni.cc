/* Copyright (c) 2026 LatentJam Project; SPDX-License-Identifier: Apache-2.0 */
#include <jni.h>
#include "ljdots.h"
extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_nikitasud_latentjam_smart_chain_AndroidBatchDotProducts_nativeCompute(
    JNIEnv* env, jobject, jfloatArray matrix, jint dim, jfloatArray query, jint offset,
    jintArray rows, jint count, jfloatArray output) {
#if defined(__aarch64__)
  // All JNI metadata reads happen before entering the nested critical region. Row bounds have
  // already been checked by the Kotlin adapter; this entry point is private to that adapter.
  const jsize matrixSize = env->GetArrayLength(matrix);
  const jsize querySize = env->GetArrayLength(query);
  const jsize rowSize = env->GetArrayLength(rows);
  const jsize outputSize = env->GetArrayLength(output);
  if (dim <= 0 || offset < 0 || offset > querySize - dim || count < 0 || count > rowSize ||
      matrixSize % dim != 0 || (count > 0 && outputSize == 0)) return JNI_FALSE;
  auto* m = static_cast<float*>(env->GetPrimitiveArrayCritical(matrix, nullptr));
  if (!m) return JNI_FALSE;
  auto* q = static_cast<float*>(env->GetPrimitiveArrayCritical(query, nullptr));
  if (!q) { env->ReleasePrimitiveArrayCritical(matrix, m, JNI_ABORT); return JNI_FALSE; }
  auto* r = static_cast<jint*>(env->GetPrimitiveArrayCritical(rows, nullptr));
  if (!r) {
    env->ReleasePrimitiveArrayCritical(query, q, JNI_ABORT);
    env->ReleasePrimitiveArrayCritical(matrix, m, JNI_ABORT); return JNI_FALSE;
  }
  auto* out = static_cast<float*>(env->GetPrimitiveArrayCritical(output, nullptr));
  if (!out) {
    env->ReleasePrimitiveArrayCritical(rows, r, JNI_ABORT);
    env->ReleasePrimitiveArrayCritical(query, q, JNI_ABORT);
    env->ReleasePrimitiveArrayCritical(matrix, m, JNI_ABORT); return JNI_FALSE;
  }
  const int result = LjBatchDots(m, dim, q + offset, r, count, out);
  env->ReleasePrimitiveArrayCritical(output, out, 0);
  env->ReleasePrimitiveArrayCritical(rows, r, JNI_ABORT);
  env->ReleasePrimitiveArrayCritical(query, q, JNI_ABORT);
  env->ReleasePrimitiveArrayCritical(matrix, m, JNI_ABORT);
  return result ? JNI_TRUE : JNI_FALSE;
#else
  return JNI_FALSE;
#endif
}

extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_nikitasud_latentjam_smart_chain_AndroidBatchDotProducts_nativeHasHub(JNIEnv*, jobject) {
#if defined(__aarch64__)
  return JNI_TRUE;
#else
  return JNI_FALSE;
#endif
}

extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_nikitasud_latentjam_smart_chain_AndroidBatchDotProducts_nativeHub(
    JNIEnv* env, jobject, jobject packed, jintArray ids, jint dim, jfloatArray rows, jint start,
    jint count, jint k, jfloatArray output) {
#if defined(__aarch64__)
  if (!packed || !ids || !rows || !output) return JNI_FALSE;
  const int anchors = env->GetArrayLength(ids);
  if (anchors < 2 || anchors > 1024 || dim < 1 || dim > 384 || start < 0 || count < 1 ||
      count > 128 || count * dim > env->GetArrayLength(rows) || start > env->GetArrayLength(output) - count ||
      env->GetDirectBufferCapacity(packed) < ((anchors + 7) / 8) * 8 * dim * 4) return JNI_FALSE;
  auto* groups = static_cast<const float*>(env->GetDirectBufferAddress(packed));
  if (!groups || reinterpret_cast<uintptr_t>(groups) % alignof(float) != 0) return JNI_FALSE;
  // Copy the small index list and release the row block before publishing the result.
  // No critical region spans the potentially expensive scoring loop.
  jint indices[1024];
  float result[128];
  env->GetIntArrayRegion(ids, 0, anchors, indices);
  if (env->ExceptionCheck()) return JNI_FALSE;
  auto* data = env->GetFloatArrayElements(rows, nullptr);
  if (!data) return JNI_FALSE;
  const int ok = LjHubBlock(groups, indices, anchors, dim, data, start, count, k, result);
  env->ReleaseFloatArrayElements(rows, data, JNI_ABORT);
  if (!ok) return JNI_FALSE;
  env->SetFloatArrayRegion(output, start, count, result);
  return env->ExceptionCheck() ? JNI_FALSE : JNI_TRUE;
#else
  return JNI_FALSE;
#endif
}

#if defined(__aarch64__)
#include <cstdint>
extern "C" bool lj_smart_half_dots(const uint16_t* const* rows, const float* scales,
                                    const float* query, const float* mean, float* out, size_t count);
#endif

// The mapped ShortBuffers stay reachable through segments for the entire call.
// Copy only small tile metadata. Never pin the heap during a scan.
extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_nikitasud_latentjam_smart_chain_AndroidBatchDotProducts_nativeHalfDots(
        JNIEnv* env, jobject, jobjectArray segments, jintArray locations, jfloatArray scales,
        jfloatArray query, jint offset, jfloatArray mean, jfloatArray output, jint count) {
#if defined(__aarch64__)
  constexpr int dim = 384;
  constexpr int block = 256;
  if (!segments || !locations || !scales || !query || !output || count <= 0 || count > block ||
      env->GetArrayLength(locations) < count || env->GetArrayLength(scales) < count * 2 ||
      offset < 0 || env->GetArrayLength(query) - dim < offset ||
      (mean && env->GetArrayLength(mean) != dim) || env->GetArrayLength(output) < count) return JNI_FALSE;
  const int n = env->GetArrayLength(segments);
  if (n < 1 || n > 256) return JNI_FALSE;
  jint refs[block];
  float weights[block*2], q[dim], centre[dim], result[block] = {};
  env->GetIntArrayRegion(locations, 0, count, refs);
  env->GetFloatArrayRegion(scales, 0, count * 2, weights);
  env->GetFloatArrayRegion(query, offset, dim, q);
  if (mean) env->GetFloatArrayRegion(mean, 0, dim, centre);
  if (env->ExceptionCheck()) return JNI_FALSE;
  const uint16_t* bases[256] = {};
  jlong capacities[256];
  const uint16_t* rows[block];
  for (int i = 0; i < count; ++i) {
    const int segment = static_cast<uint32_t>(refs[i]) >> 24;
    const int start = refs[i] & 0xffffff;  // native short index, not a byte offset
    if (segment >= n) return JNI_FALSE;
    if (!bases[segment]) {
      jobject buffer = env->GetObjectArrayElement(segments, segment);
      if (!buffer) return JNI_FALSE;
      const auto* base = static_cast<const uint16_t*>(env->GetDirectBufferAddress(buffer));
      capacities[segment] = env->GetDirectBufferCapacity(buffer);
      env->DeleteLocalRef(buffer);
      if (!base || reinterpret_cast<uintptr_t>(base) % alignof(uint16_t) != 0) return JNI_FALSE;
      bases[segment] = base;
    }
    if (start + dim > capacities[segment]) return JNI_FALSE;
    rows[i] = bases[segment] + start;
  }
  if (!lj_smart_half_dots(rows, weights, q, mean ? centre : nullptr, result, count)) return JNI_FALSE;
  env->SetFloatArrayRegion(output, 0, count, result);
  return env->ExceptionCheck() ? JNI_FALSE : JNI_TRUE;
#else
  return JNI_FALSE;
#endif
}
