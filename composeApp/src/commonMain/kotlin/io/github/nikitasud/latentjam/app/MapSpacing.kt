// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import kotlin.math.PI
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

/** A small overview mark in dense libraries. Zoom restores the original radius without scaling the hit target. */
internal fun mapOverviewScale(count: Int, zoom: Float): Float =
    if (count < 1000) 1f else 0.8f + 0.2f * (zoom - 1f).coerceIn(0f, 1f)

/**
 * Separate nearly coincident marks for display only. Every pair pushes both endpoints equally
 * before the displacement cap and viewport inset. The original embedding, saved positions,
 * clustering and nearest-neighbour retrieval never consume these display coordinates.
 */
internal suspend fun spacedMapDots(dots: List<MapDot>): List<MapDot> {
    val count = dots.size
    if (count < 80 || dots.any { it.x !in 0f..1f || it.y !in 0f..1f }) return dots
    val spacing = 0.010 * sqrt(1500.0 / maxOf(count, 1500))
    val cap = 0.012
    // One-cell border keeps all nine neighbour lookups valid, including a point exactly at 1.
    val stride = ceil(1.0 / spacing).toInt() + 3
    val head = IntArray(stride * stride)
    val next = IntArray(count)
    val x = DoubleArray(count) { dots[it].x.toDouble() }
    val y = DoubleArray(count) { dots[it].y.toDouble() }
    val dx = DoubleArray(count)
    val dy = DoubleArray(count)
    // Track order in the disk snapshot is not contractual. Stable traversal also fixes exact ties.
    val order = dots.indices.sortedBy { dots[it].trackId.value }
    repeat(10) {
        currentCoroutineContext().ensureActive()
        head.fill(-1)
        dx.fill(0.0)
        dy.fill(0.0)
        for (rank in order.indices) {
            val i = order[rank]
            val cell = (1 + (y[i] / spacing).toInt()) * stride + 1 + (x[i] / spacing).toInt()
            // Bound work even when all 10,000 positions coincide. Each linked list contains
            // only earlier rows, so a neighbouring pair gets exactly one symmetric update.
            var budget = 64
            neighbours@ for (row in -1..1) for (col in -1..1) {
                var prior = head[cell + row * stride + col]
                while (prior >= 0) {
                    if (budget-- == 0) break@neighbours
                    val previousRank = prior
                    val j = order[previousRank]
                    prior = next[prior]
                    val a = x[i] - x[j]
                    val b = y[i] - y[j]
                    val square = a * a + b * b
                    if (square >= spacing * spacing) continue
                    val pushX: Double
                    val pushY: Double
                    if (square == 0.0) {
                        // Exactly equal points have no direction. Vary it by the pair's stable ranks.
                        val slot = ((rank * 73856093) xor (previousRank * 19349663)).ushr(16) and 255
                        pushX = tieCos[slot] * 0.48 * spacing
                        pushY = tieSin[slot] * 0.48 * spacing
                    } else {
                        val magnitude = 0.48 * (spacing / maxOf(sqrt(square), 1e-8) - 1)
                        pushX = a * magnitude
                        pushY = b * magnitude
                    }
                    dx[i] += pushX
                    dy[i] += pushY
                    dx[j] -= pushX
                    dy[j] -= pushY
                }
            }
            next[rank] = head[cell]
            head[cell] = rank
        }
        for (i in dots.indices) {
            val origin = dots[i]
            val a = x[i] - origin.x + dx[i]
            val b = y[i] - origin.y + dy[i]
            val ratio = minOf(1.0, cap / maxOf(1e-6, sqrt(a * a + b * b)))
            x[i] = (origin.x + a * ratio).coerceIn(0.005, 0.995)
            y[i] = (origin.y + b * ratio).coerceIn(0.005, 0.995)
        }
    }
    return dots.mapIndexed { i, dot -> dot.copy(x = x[i].toFloat(), y = y[i].toFloat()) }
}

private val tieCos = DoubleArray(256) { cos(it * (2 * PI / 256)) }
private val tieSin = DoubleArray(256) { sin(it * (2 * PI / 256)) }
