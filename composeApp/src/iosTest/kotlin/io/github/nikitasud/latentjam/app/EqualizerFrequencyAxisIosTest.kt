/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import io.github.nikitasud.latentjam.playback.EqualizerBand
import io.github.nikitasud.latentjam.playback.EqualizerFrequencyResponse
import io.github.nikitasud.latentjam.playback.EqualizerResponsePoint
import io.github.nikitasud.latentjam.playback.EqualizerState
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** A frequency axis runs low to high from the left in every language: the curve, its labels and the band sliders. */
class EqualizerFrequencyAxisIosTest {
    private val state = EqualizerState(
        available = true,
        enabled = true,
        bands = listOf(60, 230, 910, 3600, 14000).mapIndexed { index, hz -> EqualizerBand(index, hz, 0) },
    )

    private fun scene(direction: LayoutDirection, content: @Composable () -> Unit) =
        ImageComposeScene(width = 600, height = 220, density = Density(1f)) {
            CompositionLocalProvider(LocalLayoutDirection provides direction) { Column { content() } }
        }

    /** What dragging, then tapping, the slider whose middle is at [x] sets. */
    private fun moved(direction: LayoutDirection, x: Float): List<Pair<Int, Int>> {
        val set = ArrayList<Pair<Int, Int>>()
        val scene = scene(direction) { EqualizerBands(state, renders = { true }) { band, level -> set += band.index to level } }
        try {
            var time = 0L
            fun send(type: PointerEventType, y: Float) {
                time += 16
                scene.sendPointerEvent(type, Offset(x, y), timeMillis = time, type = PointerType.Touch)
                scene.render(time * 1_000_000)
            }
            scene.render(0)
            send(PointerEventType.Press, 100f)
            for (y in listOf(90f, 80f, 60f, 50f)) send(PointerEventType.Move, y)
            send(PointerEventType.Release, 50f)
            assertTrue(set.isNotEmpty(), "the drag set nothing")
            val dragged = set.last()
            set.clear()
            time += 1_000
            send(PointerEventType.Press, 150f)
            send(PointerEventType.Release, 150f)
            return listOf(dragged, set.last())
        } finally {
            scene.close()
        }
    }

    @Test
    fun theLeftmostSliderIsTheLowestBandAndMovesUpAndDownInEveryDirection() {
        val ltr = moved(LayoutDirection.Ltr, 82f)
        assertEquals(listOf(0, 0), ltr.map { it.first })
        assertTrue(ltr[0].second > 0 && ltr[1].second < 0, ltr.toString())
        assertEquals(ltr, moved(LayoutDirection.Rtl, 82f))
        assertEquals(listOf(4, 4), moved(LayoutDirection.Rtl, 518f).map { it.first })
    }

    @Test
    fun theCurveAndItsLabelsAreDrawnTheSameInEveryDirection() {
        val response = EqualizerFrequencyResponse(
            48000, 0f, (0..20).map { EqualizerResponsePoint(20f + it * 1000f, if (it < 5) 9f else 0f) },
        )
        fun drawn(direction: LayoutDirection): ByteArray {
            val scene = scene(direction) { BandCurve(response, enabled = true) }
            try {
                scene.render(0)
                return checkNotNull(scene.render(2_000_000_000).peekPixels()?.buffer?.bytes)
            } finally {
                scene.close()
            }
        }
        val ltr = drawn(LayoutDirection.Ltr)
        assertTrue(ltr.any { it != 0.toByte() }, "nothing was drawn")
        assertTrue(ltr.contentEquals(drawn(LayoutDirection.Rtl)), "the axis is drawn another way round")
    }
}
