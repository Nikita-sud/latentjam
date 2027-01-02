/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#include <jni.h>
#include <cstdint>

#ifdef LJ_DESKTOP_CODECS
extern "C" void lj_analyze_windows_fd(int32_t, int64_t, int64_t, const int64_t*, int32_t, int32_t,
                                       int32_t (*)(void*), int32_t (*)(void*, const float*), void*);
namespace {
struct Probe {
    JNIEnv* env;
    jobject token;
    jmethodID method;
    jobjectArray output;
    int count;
    int written;
};

int32_t cancelled(void* context) {
    auto* p = static_cast<Probe*>(context);
    if (p->env->ExceptionCheck()) return 1;
    const auto stop = p->env->CallBooleanMethod(p->token, p->method);
    return p->env->ExceptionCheck() || stop ? 1 : 0;
}

// Copy a complete PCM window straight from the Rust slice into its final Java array.
// A rejected or partial window leaves its slot and all later slots null.
int32_t emit(void* context, const float* pcm) {
    constexpr int samples = 320000;
    auto* p = static_cast<Probe*>(context);
    auto* env = p->env;
    if (p->written >= p->count || env->ExceptionCheck()) return 0;
    auto out = env->NewFloatArray(samples);
    if (!out) return 0;
    env->SetFloatArrayRegion(out, 0, samples, pcm);
    if (!env->ExceptionCheck()) env->SetObjectArrayElement(p->output, p->written++, out);
    env->DeleteLocalRef(out);
    return env->ExceptionCheck() ? 0 : 1;
}
}
#endif

extern "C" JNIEXPORT jboolean JNICALL
Java_io_github_nikitasud_latentjam_smart_DesktopAnalysis_available(JNIEnv*, jobject) {
#ifdef LJ_DESKTOP_CODECS
    return JNI_TRUE;
#else
    return JNI_FALSE;
#endif
}

// Runs synchronously on the decode worker. No global JNI references, Java array pins,
// file cursor changes or external ownership of the caller's descriptor.
extern "C" JNIEXPORT void JNICALL
Java_io_github_nikitasud_latentjam_smart_DesktopAnalysis_windows(
        JNIEnv* env, jobject, jint fd, jlong offset, jlong length, jlongArray starts,
        jint kind, jobjectArray out, jobject token) {
#ifdef LJ_DESKTOP_CODECS
    if (!token || fd < 0 || !starts || !out) return;
    const int count = env->GetArrayLength(starts);
    if (count < 1 || count > 3 || env->GetArrayLength(out) != count) return;
    jlong positions[3];
    env->GetLongArrayRegion(starts, 0, count, positions);
    if (env->ExceptionCheck()) return;
    int64_t ms[3];
    for (int i = 0; i < count; ++i) ms[i] = positions[i];
    auto cls = env->GetObjectClass(token);
    if (!cls) return;
    auto method = env->GetMethodID(cls, "cancelled", "()Z");
    if (!method) return;
    Probe probe{env, token, method, out, count, 0};
    lj_analyze_windows_fd(fd, offset, length, ms, count, kind, cancelled, emit, &probe);
#endif
}
