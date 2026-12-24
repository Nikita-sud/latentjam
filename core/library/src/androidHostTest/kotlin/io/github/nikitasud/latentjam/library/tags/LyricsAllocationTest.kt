/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** What a damaged lyrics file costs in memory: a phone with a small heap has no room for an object per line break. */
internal class LyricsAllocationTest {

    /** Bytes this thread has allocated so far, as the JVM counts them (not on the Android compile classpath). */
    private fun allocatedBytes(): Long {
        val bean = Class.forName("java.lang.management.ManagementFactory").getMethod("getThreadMXBean").invoke(null)
        val counter = Class.forName("com.sun.management.ThreadMXBean")
            .getMethod("getThreadAllocatedBytes", Long::class.javaPrimitiveType)
        return counter.invoke(bean, Thread.currentThread().id) as Long
    }

    @Test
    fun aFileOfLineBreaksKeepsNoRowPerBreak() {
        val text = "\n".repeat(1_000_000)
        // Once before measuring, so class loading is not counted.
        assertNull(EmbeddedLyrics.parse("\n"))
        val before = allocatedBytes()
        assertNull(EmbeddedLyrics.parse(text))
        val allocated = allocatedBytes() - before
        assertTrue(allocated < 64L * text.length, "allocated $allocated bytes for ${text.length} line breaks")
    }
}
