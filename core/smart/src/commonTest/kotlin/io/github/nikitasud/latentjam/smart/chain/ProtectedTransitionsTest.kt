/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import kotlin.test.Test
import kotlin.test.assertEquals

class ProtectedTransitionsTest {
    private class Window {
        val costs = Array(12) { FloatArray(12) }
        val audio = Array(12) { FloatArray(12) }
        val artist = Array(12) { BooleanArray(12) }

        fun edge(a: Int, b: Int, cost: Float = 0f, sound: Float = 0f, shared: Boolean = false) {
            costs[a][b] = cost
            costs[b][a] = cost
            audio[a][b] = sound
            audio[b][a] = sound
            artist[a][b] = shared
            artist[b][a] = shared
        }

        fun improve(order: List<Int>): List<Int> = order.toMutableList().also {
            ProtectedTransitions.improve(it, costs, audio, artist)
        }
    }

    @Test
    fun keepsTheOpeningTopTenAndDestinationOfAnAlreadySequencedWindow() {
        val before = listOf(11, 4, 0, 2, 3, 8, 7, 6, 5, 1, 10, 9)
        val expected = listOf(11, 4, 0, 2, 3, 1, 6, 8, 5, 7, 10, 9)
        val window = Window()
        window.costs.forEach { it.fill(1f) }
        expected.zipWithNext().forEach { (a, b) -> window.edge(a, b, sound = 0.8f) }
        assertEquals(expected, window.improve(before))
        assertEquals(expected, window.improve(expected))
    }

    @Test
    fun shortWindowsTiesAndNegligibleGainsStayPut() {
        val window = Window()
        for (n in 0..12) {
            val before = (0 until n).toList()
            assertEquals(before, window.improve(before))
        }
        window.edge(4, 5, cost = 0.0000005f)
        assertEquals((0..7).toList(), window.improve((0..7).toList()))
        window.edge(4, 5, cost = 1f)
        assertEquals((0..6).toList(), window.improve((0..6).toList()))
        assertEquals(listOf(0, 1, 2, 3, 4, 6, 5, 7), window.improve((0..7).toList()))
    }

    @Test
    fun eachGuardCanRejectTheOnlyCheaperOrderAcrossTheBandEdges() {
        val before = (0..7).toList()
        fun checkGuard(configure: Window.() -> Unit) {
            val window = Window()
            window.edge(4, 5, cost = 1f)
            window.configure()
            assertEquals(before, window.improve(before))
        }
        checkGuard { edge(4, 5, cost = 1f, sound = 0.5f) } // Lower total, unchanged minimum.
        checkGuard {
            edge(4, 6, sound = 0.8f)
            edge(5, 7, sound = -0.1f) // Higher total, worse minimum.
        }
        checkGuard { edge(5, 7, shared = true) }
        checkGuard { edge(3, 6, shared = true) }
    }

    @Test
    fun picksTheCheapestAdmissibleOrderWhenTheAbsoluteBestHasAnAbruptStep() {
        val window = Window()
        window.costs.forEach { it.fill(10f) }
        window.edge(4, 7, sound = -0.9f)
        window.edge(7, 6)
        window.edge(6, 5)
        window.edge(5, 8)
        window.edge(4, 6, cost = 1f)
        window.edge(7, 5, cost = 1f)
        assertEquals(listOf(0, 1, 2, 3, 4, 6, 7, 5, 8), window.improve((0..8).toList()))
    }
}
