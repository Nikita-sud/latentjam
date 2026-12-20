/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
// JNI over LatentJam's AAC decoder (aac/lj_aac.h). One handle decodes one track's access units into interleaved
// little-endian 16-bit PCM, the format the platform's AAC decoder gives.
#include "aac/lj_aac.h"
#include <jni.h>
#include <cmath>
#include <cstdint>
#include <new>
#include <vector>

#define JNI(name) Java_io_github_nikitasud_latentjam_playback_NativeAacJni_##name

namespace {
constexpr jsize kMaxConfigBytes = 256;
// No access unit is larger: 6,144 bits a channel by the standard, 8,191 bytes by the ADTS length field.
constexpr jint kMaxPacketBytes = 16384;
constexpr int kMaxFrameSamples = 2048, kMaxChannels = 2;

struct AacHandle {
    ljaac::Decoder decoder;
    std::vector<uint8_t> input;
    bool damaged = false;
    float pcm[kMaxFrameSamples * kMaxChannels];
    int16_t out[kMaxFrameSamples * kMaxChannels];
};
}  // namespace

/** A decoder for an AudioSpecificConfig, or 0 when this decoder does not take the stream. */
extern "C" JNIEXPORT jlong JNICALL JNI(create)(JNIEnv *env, jobject, jbyteArray config) {
    if (!config) return 0;
    const jsize size = env->GetArrayLength(config);
    if (size < 2 || size > kMaxConfigBytes) return 0;
    uint8_t copy[kMaxConfigBytes];
    env->GetByteArrayRegion(config, 0, size, reinterpret_cast<jbyte *>(copy));
    if (env->ExceptionCheck()) return 0;
    auto *handle = new (std::nothrow) AacHandle();
    if (!handle) return 0;
    if (!handle->decoder.configure(copy, static_cast<size_t>(size))) {
        delete handle;
        return 0;
    }
    return reinterpret_cast<intptr_t>(handle);
}

/** [sample rate, channels, samples per frame, 1 when these are final]. They are final after the first frame. */
extern "C" JNIEXPORT jintArray JNICALL JNI(format)(JNIEnv *env, jobject, jlong handle) {
    if (!handle) return nullptr;
    const ljaac::Decoder &decoder = reinterpret_cast<AacHandle *>(handle)->decoder;
    const jint values[4] = {decoder.sampleRate(), decoder.channels(), decoder.frameSamples(), decoder.formatKnown() ? 1 : 0};
    jintArray result = env->NewIntArray(4);
    if (result) env->SetIntArrayRegion(result, 0, 4, values);
    return result;
}

/**
 * Decodes one access unit into [output]: the bytes written. A damaged access unit gives a frame of silence, so that
 * the track keeps its length; -1 only when the call itself is wrong.
 */
extern "C" JNIEXPORT jint JNICALL JNI(decode)(JNIEnv *env, jobject, jlong handle, jbyteArray input, jint length,
        jbyteArray output) {
    if (!handle || !input || !output || length < 1 || length > kMaxPacketBytes ||
        env->GetArrayLength(input) < length) return -1;
    auto *aac = reinterpret_cast<AacHandle *>(handle);
    aac->input.resize(static_cast<size_t>(length));
    env->GetByteArrayRegion(input, 0, length, reinterpret_cast<jbyte *>(aac->input.data()));
    if (env->ExceptionCheck()) return -1;
    aac->damaged = aac->decoder.decode(aac->input.data(), aac->input.size(), aac->pcm) < 0;
    const int count = aac->decoder.frameSamples() * aac->decoder.channels();
    const jsize bytes = static_cast<jsize>(count * sizeof(int16_t));
    if (count > kMaxFrameSamples * kMaxChannels || env->GetArrayLength(output) < bytes) return -1;
    for (int i = 0; i < count; ++i) {
        float value = aac->pcm[i] * 32768.0f;
        if (!(value > -32768.0f)) value = -32768.0f;  // also catches NaN
        if (value > 32767.0f) value = 32767.0f;
        aac->out[i] = static_cast<int16_t>(std::lrintf(value));
    }
    env->SetByteArrayRegion(output, 0, bytes, reinterpret_cast<const jbyte *>(aac->out));
    return env->ExceptionCheck() ? -1 : bytes;
}

/** Whether the last access unit was damaged, and its frame silence. */
extern "C" JNIEXPORT jboolean JNICALL JNI(damaged)(JNIEnv *, jobject, jlong handle) {
    return handle && reinterpret_cast<AacHandle *>(handle)->damaged ? JNI_TRUE : JNI_FALSE;
}

/** Forgets the signal history, after a seek. */
extern "C" JNIEXPORT void JNICALL JNI(reset)(JNIEnv *, jobject, jlong handle) {
    if (handle) reinterpret_cast<AacHandle *>(handle)->decoder.reset();
}

extern "C" JNIEXPORT void JNICALL JNI(destroy)(JNIEnv *, jobject, jlong handle) {
    delete reinterpret_cast<AacHandle *>(handle);
}
