/* Copyright (c) 2026 LatentJam Project; SPDX-License-Identifier: Apache-2.0 */
#pragma once
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
// out[rows[r]] = ascending-d sum(matrix[rows[r]*dim+d] * query[d]).
// Borrowed pointers, valid lengths and row indices are the caller's responsibility; no allocations.
// Returns 0 without writing output on unsupported CPUs, 1 when computed. Arrays must not overlap output.
int LjBatchDots(const float* matrix, int32_t dim, const float* query, const int32_t* rows, int32_t count, float* out);

// Packed groups of eight anchors: [group][dimension][lane], zero-padded at the end.
// Rows are local to this block, anchor ids are global. Returns 0 without writing on
// unsupported CPUs or out-of-range shapes. No pointers are retained.
int LjHubBlock(const float* groups, const int32_t* anchor_ids, int32_t anchors, int32_t dim,
               const float* rows, int32_t start, int32_t count, int32_t k, float* out);
#ifdef __cplusplus
}
#endif
