// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class MapSpotlightTest {
    private fun dot(id: String, x: Float, y: Float, region: Int = 0): MapDot =
        MapDot(TrackId(id), x, y, region, plays = 0, skipRate = 0f)

    @Test
    fun newSpotlightRevealsGroupedAndUngroupedDotsAtEverySavedScale() {
        for (group in listOf(MapDot.NO_REGION, 2)) for (z in listOf(1f, 2f, 6f)) {
            for (p in listOf(0f, 0.2f, 0.5f, 0.7f, 1f)) {
                val d = dot("here", p, 1f - p, group)
                val view = mapFocusViewport(d, z)
                val pt = screenPosition(d, 400f, 800f, view.zoom, view.panX * 400f, view.panY * 800f)
                assertTrue(pt.x in 0f..400f && pt.y in 0f..800f)
                assertTrue(view.panX in (1f - view.zoom)..0f && view.panY in (1f - view.zoom)..0f)
                if (p == 0.5f) assertEquals(Offset(200f, 400f), pt)
            }
        }
    }

    @Test
    fun labelGivesSpotlightRoomAtTheCentreAndNearEdges() {
        for (y in listOf(0.01f, 0.5f, 0.99f)) {
            val focus = Offset(0.5f, y)
            val layout = MapLabelLayout(listOf(MapLabelAnchor(0, focus, 100f, 30f)), focus)
            val label = layout.placements(300f, 250f, 1f, 0f, 0f, 6f).single()
            assertTrue(!label.bounds.inflate(10f).contains(Offset(150f, y * 250f)))
            assertTrue(label.bounds.top >= 6f && label.bounds.bottom <= 244f)
        }
    }

    @Test
    fun dotUnderLabelCannotStealPressesOnOrBesideLabel() {
        val hidden = dot("hidden", 0.5f, 0.5f)
        val shown = dot("visible", 0.70f, 0.5f)
        val labels = listOf(MapLabelPlacement(0, Rect(45f, 40f, 55f, 60f)))
        fun at(x: Float) = nearest(listOf(hidden, shown), Offset(x, 50f), 100, 100, 1f, 0f, 0f, 24f, labels)
        assertNull(at(50f))
        assertEquals(shown, at(56f))
    }

    @Test
    fun invisibleDotsBeyondViewportCannotStealEdgeTaps() {
        val hidden = dot("outside", 0.49f, 0.5f)
        val shown = dot("visible", 0.56f, 0.5f)
        fun hit(dots: List<MapDot>) = nearest(dots, Offset(1f, 50f), 100, 100, 2f, -100f, -50f, 24f)
        assertNull(hit(listOf(hidden)))
        assertEquals(shown, hit(listOf(hidden, shown)))
    }

    @Test
    fun exactOverlapsUseTheTopPaintedLayer() {
        val plain = dot("plain", 0.5f, 0.5f)
        val active = plain.copy(trackId = TrackId("active"), region = 1)
        val loose = plain.copy(trackId = TrackId("loose"), region = MapDot.NO_REGION)
        for (lens in MapLens.entries) {
            assertTrue(MapLenses.layer(lens, loose, 1) < MapLenses.layer(lens, plain, 1))
        }
        fun hit(dots: List<MapDot>, focus: TrackId? = null) = nearest(
            dots, Offset(50f, 50f), 100, 100, 1f, 0f, 0f, 24f, selected = 1, focus = focus,
        )
        assertEquals(active, hit(listOf(active, plain, loose)))
        assertEquals(plain, hit(listOf(plain, loose)))
        assertEquals(loose, hit(listOf(loose, active, plain), loose.trackId))
    }
}
