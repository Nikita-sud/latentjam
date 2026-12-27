// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackId
import java.io.File
import kotlin.test.Test
import kotlinx.coroutines.runBlocking

/** Optional private comparison. Coordinates and track IDs stay beside the local input snapshot. */
class MapSpacingReplay {
    @Test
    fun compare() {
        val dir = System.getenv("LJ_MAP_COMPARE")?.let(::File) ?: return
        val input = File(dir, "layout55.tsv")
        if (!input.exists()) return
        val dots = input.readLines().map { line ->
            val (id, x, y) = line.split('\t')
            MapDot(TrackId(id), x.toFloat(), y.toFloat(), MapDot.NO_REGION, 0, 0f)
        }
        val result = runBlocking { spacedMapDots(dots) }
        val membership = File(dir, "membership.txt")
        if (membership.exists()) {
            val labels = membership.readLines().map(String::toInt)
            require(labels.size == result.size)
            File(dir, "anchors.tsv").bufferedWriter().use { writer ->
                for ((id, indices) in labels.indices.groupBy { labels[it] }) {
                    if (id < 0) continue
                    val point = mapRegionAnchor(indices.map { result[it] })
                    writer.appendLine("$id\t${point.x}\t${point.y}")
                }
            }
        }
        File(dir, "spaced55.tsv").bufferedWriter().use { writer ->
            for (dot in result) writer.appendLine("${dot.trackId.value}\t${dot.x}\t${dot.y}")
        }
    }
}
