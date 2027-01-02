// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
#ifndef LATENTJAM_LJ_INFER_H_
#define LATENTJAM_LJ_INFER_H_
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

// Accepts only the trusted app asset. The handle owns its model after open.
// kind = 1 for S384-C audio, 2 for text, 3 for the semantic head. NULL on error.
void *lj_infer_open(const uint8_t *bytes, size_t len, int32_t kind);

// Optional audio-only entry point, sharing all run/close contracts above.
// Uses the caller and one persistent helper. The helper sleeps between runs.
void *lj_infer_open_audio_parallel(const uint8_t *bytes, size_t len);

// Provide aligned, nonoverlapping input and output arrays. Output is left
// untouched on failure. Calls sharing a handle are serialized internally.
// 320000 mono floats -> 384 floats.
bool lj_infer_audio(void *handle, const float *input, float *output);
// Same buffers and result as lj_infer_audio. Keep any helper asleep for this call only.
bool lj_infer_audio_serial(void *handle, const float *input, float *output);
// 1..48 unpadded token IDs -> count * 384 floats, before mean pooling.
bool lj_infer_text(void *handle, const int64_t *ids, size_t count, float *tokens);
// 1..4096 rows, each with 384 floats -> rows * 27 floats.
bool lj_infer_semantic(void *handle, const float *input, size_t rows, float *output);

// Call once, when no other call can access the handle. NULL is accepted.
void lj_infer_close(void *handle);

#ifdef __cplusplus
}
#endif
#endif
