// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.StoredLibraryLayout
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertSame
import kotlin.test.assertTrue
import kotlinx.coroutines.test.runTest

class MapSpacingTest {
    private fun grid(n: Int): List<MapDot> = List(n) {
        MapDot(TrackId("id$it"), 0.1f + (it % 40) * 0.019f, 0.1f + (it / 40) * 0.019f, it % 2, it, 0f)
    }

    @Test
    fun sparseMapsStayUntouchedAndDenseDotsReturnToFullSizeAtTwoTimesZoom() = runTest {
        val small = grid(79)
        assertSame(small, spacedMapDots(small))
        assertEquals(1f, mapOverviewScale(999, 1f))
        assertEquals(0.8f, mapOverviewScale(1204, 1f))
        assertTrue(abs(mapOverviewScale(1000, 1.5f) - 0.9f) < 1e-6f)
        assertEquals(1f, mapOverviewScale(1204, 2f))
        assertEquals(1f, mapOverviewScale(1204, 6f))
    }

    @Test
    fun closePairAcrossAGridBoundaryReceivesSymmetricDisplacement() = runTest {
        val dots = grid(1204).toMutableList()
        dots[0] = dots[0].copy(x = 0.499f, y = 0.95f)
        dots[1] = dots[1].copy(x = 0.501f, y = 0.95f)
        val result = spacedMapDots(dots)
        assertTrue(abs(result[0].x - 0.495f) < 1e-6f)
        assertTrue(abs(result[1].x - 0.505f) < 1e-6f)
        assertEquals(dots.drop(2), result.drop(2))
        assertEquals(dots, result.mapIndexed { i, dot -> dot.copy(x = dots[i].x, y = dots[i].y) })
    }

    @Test
    fun tiesAreStableAcrossInputOrdersAndEdgesHaveAnInset() = runTest {
        val original = grid(100).map { it.copy(x = 0.5f, y = 0.5f) }.toMutableList()
        original[0] = original[0].copy(x = 0f, y = 1f)
        val result = spacedMapDots(original)
        assertEquals(result, spacedMapDots(original.reversed()).reversed())
        assertEquals(0.005f, result[0].x)
        assertEquals(0.995f, result[0].y)
        assertTrue(result.map { it.x to it.y }.distinct().size > 10)
        assertTrue(result.drop(1).all { hypot(it.x - 0.5f, it.y - 0.5f) <= 0.012001f })
    }

    @Test
    fun coincidentLargeMapRetainsEveryTrackAndStaysBounded() = runTest {
        val original = grid(10_000).map { it.copy(x = 0.4f, y = 0.5f) }
        val result = spacedMapDots(original)
        assertEquals(original.map { it.trackId }, result.map { it.trackId })
        assertTrue(result.all { hypot(it.x - 0.4f, it.y - 0.5f) <= 0.012001f })
    }

    @Test
    fun cacheNeverMovesStoredCoordinatesOrAppliesSpacingTwice() = runTest {
        val ids = grid(100).map { it.trackId }
        val positions = ids.associateWith { floatArrayOf(0.5f, 0.5f) }
        val layout = StoredLibraryLayout(positions, 42L)
        val cache = MapPageCache()
        val regions = ids.associateWith { 0 }
        val first = cache.page(layout, regions, listOf("Music"), 1) { emptyMap() }
        val refreshed = cache.page(layout, regions, listOf("Music"), 2) {
            mapOf(ids.first() to TrackStats(8, 0, 0, 0, 0))
        }
        assertEquals(first.dots.map { it.x to it.y }, refreshed.dots.map { it.x to it.y })
        assertSame(first.dotIndex, refreshed.dotIndex)
        assertTrue(first.dots.any { it.x != 0.5f })
        assertEquals(8, refreshed.dots.first().plays)
        assertTrue(positions.values.all { it[0] == 0.5f && it[1] == 0.5f })
    }
}
