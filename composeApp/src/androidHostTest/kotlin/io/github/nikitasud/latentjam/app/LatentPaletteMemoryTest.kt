/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.TrackId
import java.lang.reflect.Proxy
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertSame
import kotlinx.coroutines.test.runTest

class LatentPaletteMemoryTest {
    /** An engine that only answers for embeddings. */
    private fun engine(embedding: () -> FloatArray): SimilarityEngine = Proxy.newProxyInstance(
        SimilarityEngine::class.java.classLoader,
        arrayOf(SimilarityEngine::class.java),
    ) { _, method, _ ->
        // A value class parameter mangles the name.
        check(method.name.startsWith("embedding")) { method.name }
        embedding()
    } as SimilarityEngine

    @Test
    fun coloursTheHeapHasNoRoomForStayAsTheyWereAndAnyOtherErrorGoesOn() = runTest {
        val ids = List(40) { TrackId("t$it") }
        val random = Random(1)
        LatentPalette.refresh(engine { FloatArray(16) { random.nextFloat() } }, ids, indexed = 40)
        val before = assertNotNull(LatentPalette.axes.value)
        LatentPalette.refresh(engine { throw OutOfMemoryError("no room for the sample") }, ids, indexed = 80)
        assertSame(before, LatentPalette.axes.value)
        assertFailsWith<AssertionError> { LatentPalette.refresh(engine { throw AssertionError("a bug") }, ids, indexed = 80) }
    }
}
