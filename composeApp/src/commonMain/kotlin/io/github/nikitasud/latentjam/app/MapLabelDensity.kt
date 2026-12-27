// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import kotlin.math.roundToInt

/**
 * Count track centres hidden by a label in constant time, including at high zoom. A 128 × 128
 * summed-area table costs 65 KiB per visible map and never contains tags or listening history.
 * Rounding only guides placement. Actual taps and collision checks use the same pixel rectangles.
 */
internal class MapLabelDensity(dots: List<MapDot>) {
    private val stride = 129
    private val prefix = IntArray(stride * stride)

    init {
        for (dot in dots) {
            if (!dot.x.isFinite() || !dot.y.isFinite()) continue
            val x = (dot.x * 128).toInt().coerceIn(0, 127)
            val y = (dot.y * 128).toInt().coerceIn(0, 127)
            prefix[(y + 1) * stride + x + 1]++
        }
        for (y in 1..128) {
            var row = 0
            for (x in 1..128) {
                val at = y * stride + x
                row += prefix[at]
                prefix[at] = row + prefix[at - stride]
            }
        }
    }

    fun sideStep(
        labels: List<MapLabelPlacement>, width: Float, height: Float, zoom: Float,
        panX: Float, panY: Float, margin: Float, focus: Offset?,
    ): List<MapLabelPlacement> {
        if (width <= 0 || height <= 0 || zoom <= 0 || labels.isEmpty()) return labels
        fun x(px: Float) = ((px - panX) * 128f / (width * zoom)).roundToInt().coerceIn(0, 128)
        fun y(px: Float) = ((px - panY) * 128f / (height * zoom)).roundToInt().coerceIn(0, 128) * stride
        fun hidden(box: Rect): Int {
            val left = x(box.left)
            val right = x(box.right)
            val top = y(box.top)
            val bottom = y(box.bottom)
            return prefix[bottom + right] - prefix[top + right] - prefix[bottom + left] + prefix[top + left]
        }
        val output = labels.toMutableList()
        // Keep every admitted label. Try the two immediately adjacent gaps, never displace
        // another caption or cover a spotlight. Require a clear improvement to avoid jitter.
        for ((i, label) in labels.withIndex()) {
            val box = label.bounds
            // At high zoom even an isolated anchor should be reachable. A grid cell may
            // be wider than the label, so protect the actual point regardless of rounding.
            val protect = zoom >= 2f && label.labelId >= 0 && box.contains(label.target)
            val original = maxOf(hidden(box), if (protect) 1 else 0)
            if (!protect && original < 4) continue
            var best = original
            for (sign in -1..1 step 2) {
                val candidate = box.translate(Offset(0f, sign * (box.height + margin * 0.5f)))
                if (candidate.top < margin || candidate.bottom > height - margin) continue
                if (focus != null && candidate.inflate(2f * margin).contains(focus)) continue
                val next = hidden(candidate)
                if (next >= best || next * 2 > original) continue
                val padded = candidate.inflate(margin)
                if (padded.contains(label.target)) continue
                if (output.indices.any { it != i && output[it].bounds.overlaps(padded) }) continue
                output[i] = label.copy(bounds = candidate, leader = label.target)
                best = next
            }
        }
        return output
    }
}
