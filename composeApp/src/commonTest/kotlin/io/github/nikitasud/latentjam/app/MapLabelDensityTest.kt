// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class MapLabelDensityTest {
    private val dots = List(12) { MapDot(TrackId("v$it"), 0.5f + (it - 6) * .003f, .5f, 0, 0, 0f) }
    private val label = MapLabelAnchor(0, Offset(.5f, .5f), 140f, 40f)

    @Test
    fun labelsMoveOffDenseGroupsAndLeaveATether() {
        val layout = MapLabelLayout(listOf(label), density = MapLabelDensity(dots))
        val result = layout.placements(600f, 400f, 1f, 0f, 0f, 8f).single()
        assertEquals(Offset(300f, 200f), result.leader)
        assertTrue(dots.none { result.bounds.contains(screenPosition(it, 600f, 400f, 1f, 0f, 0f)) })
    }

    @Test
    fun sparseAnchorCanBeReachedAtHighZoom() {
        val single = dots[6]
        val layout = MapLabelLayout(listOf(label), density = MapLabelDensity(listOf(single)))
        val result = layout.placements(600f, 400f, 6f, -1500f, -1000f, 8f).single()
        val point = Offset(300f, 200f)
        assertEquals(point, result.leader)
        assertTrue(!result.bounds.contains(point))
        assertEquals(single, nearest(listOf(single), point, 600, 400, 6f, -1500f, -1000f, 20f, listOf(result)))
    }

    @Test
    fun splitRegionUsesALocalMemberEvenWhenTheMedianIsEmpty() {
        val split = listOf(.1f, .101f, .102f, .8f, .87f, .98f).mapIndexed { i, x -> dots[i].copy(x = x) }
        val anchor = mapRegionAnchor(split)
        assertTrue(anchor.x in 0.1f..0.102f)
        assertEquals(anchor, mapRegionAnchor(split.reversed()))
    }

    @Test
    fun preservesAllLabelsWhenBothGapsAreBlocked() {
        val anchors = listOf(label, label.copy(region = 1, centre = Offset(.5f, .36f)),
            label.copy(region = 2, centre = Offset(.5f, .64f)))
        val layout = MapLabelLayout(anchors, density = MapLabelDensity(dots))
        val result = layout.placements(600f, 400f, 1f, 0f, 0f, 8f)
        assertEquals(3, result.size)
        assertEquals(null, result.first().leader)
    }
}
