// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
#include "lj_infer.h"
#include <jni.h>
#include <cstdint>

namespace {
constexpr int width = 384;
constexpr int scores = 27;
constexpr int samples = 320000;

// No critical sections during an inference call. No buffers survive the call. Kotlin
// guards handle lifetime and Rust serializes the session's reusable work buffers.
void* session(jlong handle) {
    return reinterpret_cast<void*>(static_cast<uintptr_t>(handle));
}

template<typename Forward>
jboolean run(JNIEnv* env, jlong handle, jfloatArray input, jfloatArray output,
             jint inCount, jint outCount, Forward forward) {
    if (!handle || !input || !output || env->GetArrayLength(input) != inCount ||
        env->GetArrayLength(output) != outCount || env->IsSameObject(input, output)) return JNI_FALSE;
    auto x = env->GetFloatArrayElements(input, nullptr);
    if (!x) return JNI_FALSE;
    auto y = env->GetFloatArrayElements(output, nullptr);
    const bool ok = y && forward(session(handle), x, y);
    if (y) env->ReleaseFloatArrayElements(output, y, ok ? 0 : JNI_ABORT);
    env->ReleaseFloatArrayElements(input, x, JNI_ABORT);
    return ok ? JNI_TRUE : JNI_FALSE;
}
} // namespace

#define LJ_METHOD(name) Java_io_github_nikitasud_latentjam_smart_InferenceNative_##name

extern "C" JNIEXPORT jlong JNICALL LJ_METHOD(open)(JNIEnv* env, jobject, jbyteArray model, jint kind, jboolean parallel) {
    if (!model || kind < 1 || kind > 3) return 0;
    const auto length = env->GetArrayLength(model);
    if (length <= 0 || length > 16 * 1024 * 1024) return 0;
    auto bytes = env->GetByteArrayElements(model, nullptr);
    if (!bytes) return 0;
    auto data = reinterpret_cast<const uint8_t*>(bytes);
    auto handle = parallel && kind == 1 ? lj_infer_open_audio_parallel(data, length)
                                        : lj_infer_open(data, length, kind);
    env->ReleaseByteArrayElements(model, bytes, JNI_ABORT);
    return static_cast<jlong>(reinterpret_cast<uintptr_t>(handle));
}

extern "C" JNIEXPORT jboolean JNICALL LJ_METHOD(audio)(
        JNIEnv* env, jobject, jlong handle, jfloatArray input, jfloatArray output, jboolean callerOnly) {
    return run(env, handle, input, output, samples, width, callerOnly ? lj_infer_audio_serial : lj_infer_audio);
}

extern "C" JNIEXPORT jboolean JNICALL LJ_METHOD(text)(
        JNIEnv* env, jobject, jlong handle, jintArray ids, jfloatArray output) {
    if (!handle || !ids || !output) return JNI_FALSE;
    const int count = env->GetArrayLength(ids);
    if (count < 1 || count > 48 || env->GetArrayLength(output) != count * width) return JNI_FALSE;
    jint tokens[48];
    int64_t input[48];
    env->GetIntArrayRegion(ids, 0, count, tokens);
    if (env->ExceptionCheck()) return JNI_FALSE;
    for (int i = 0; i < count; i++) input[i] = tokens[i];
    auto out = env->GetFloatArrayElements(output, nullptr);
    if (!out) return JNI_FALSE;
    const bool ok = lj_infer_text(session(handle), input, count, out);
    env->ReleaseFloatArrayElements(output, out, ok ? 0 : JNI_ABORT);
    return ok ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL LJ_METHOD(semantic)(
        JNIEnv* env, jobject, jlong handle, jfloatArray input, jint rows, jfloatArray output) {
    if (rows < 1 || rows > 4096) return JNI_FALSE;
    return run(env, handle, input, output, rows * width, rows * scores,
               [rows](void* model, const float* x, float* y) {
                   return lj_infer_semantic(model, x, rows, y);
               });
}

extern "C" JNIEXPORT void JNICALL LJ_METHOD(close)(JNIEnv*, jobject, jlong handle) {
    lj_infer_close(session(handle));
}
