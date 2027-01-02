/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withContext
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.Dispatchers
import java.util.concurrent.CountDownLatch
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
internal class TemporaryTrackCopyWorkTest {

    @Test
    fun `an asker that is cancelled and asks again joins the copy under way`() = runTest {
        val copies = SharedWork<String>(backgroundScope)
        val finish = CompletableDeferred<Unit>()
        var started = 0
        val work: suspend () -> String? = { started++; finish.await(); "track" }

        val first = launch { copies.run("content://a", work = work) }
        runCurrent()
        first.cancelAndJoin()
        // The screen that asked was rebuilt: the copy goes on, and the new asker waits for the same one.
        val second = async { copies.run("content://a", work = work) }
        val third = async { copies.run("content://a", work = work) }
        runCurrent()
        finish.complete(Unit)

        assertEquals("track", second.await())
        assertEquals("track", third.await())
        assertEquals(1, started)
    }

    @Test
    fun `a copy that ended while nobody waited is handed to the asker who comes back`() = runTest {
        val copies = SharedWork<String>(backgroundScope)
        val finish = CompletableDeferred<Unit>()
        var started = 0
        var good = true
        val work: suspend () -> String? = { started++; finish.await(); "track" }

        // The app went to the background during the copy: the asker is gone, the copy ends without it.
        val first = launch { copies.run("content://a", work = work) }
        runCurrent()
        first.cancelAndJoin()
        finish.complete(Unit)
        runCurrent()

        assertEquals("track", copies.run("content://a", stillGood = { good }, work = work))
        assertEquals("track", copies.run("content://a", stillGood = { good }, work = work))
        assertEquals(1, started)

        // The copy was cleared meanwhile: it is made again.
        good = false
        assertEquals("track", copies.run("content://a", stillGood = { good }, work = work))
        assertEquals(2, started)

        // It has played: opening the same file later reads the file again.
        good = true
        copies.forget()
        assertEquals("track", copies.run("content://a", stillGood = { good }, work = work))
        assertEquals(3, started)
    }

    @Test
    fun `a finished copy nobody came back for is discarded when another file takes its place`() = runTest {
        val discarded = mutableListOf<String>()
        val copies = SharedWork<String>(backgroundScope, onDiscard = { discarded += it })

        assertEquals("a", copies.run("content://a") { "a" })
        assertEquals("a", copies.waiting())
        copies.cancelUnless("content://a")
        assertEquals(emptyList(), discarded)

        // A library file is opened: the copy of the file before it will never be asked for.
        copies.cancelUnless("content://library-file")
        assertEquals(listOf("a"), discarded)
        assertNull(copies.waiting())

        // Another file that needs a copy does the same; a copy that was played is not discarded.
        assertEquals("b", copies.run("content://b") { "b" })
        assertEquals("c", copies.run("content://c") { "c" })
        assertEquals(listOf("a", "b"), discarded)
        copies.forget()
        copies.cancelUnless(null)
        assertEquals(listOf("a", "b"), discarded)

        // The same file again, its copy no longer good: made again in place, nothing to discard.
        assertEquals("d", copies.run("content://d") { "d" })
        assertEquals("d2", copies.run("content://d", stillGood = { false }) { "d2" })
        assertEquals(listOf("a", "b"), discarded)
    }

    @Test
    fun `time the app itself was suspended is not the sender's silence`() = runTest {
        var clock = 0L
        var stopped = 0
        val done = CompletableDeferred<String>()
        val copy = async {
            withStallWatch(limitMs = 1_000, checkMs = 100, now = { clock }, lastProgress = { 0L }, stop = { stopped++ }) {
                done.await()
            }
        }
        // Three ticks awake, then the process is suspended for ten minutes between two ticks.
        repeat(3) { clock += 100; advanceTimeBy(100) }
        clock += 600_000
        advanceTimeBy(100)
        assertEquals(0, stopped)
        // Awake again and still nothing from the sender: cut off a limit later, not at once.
        repeat(9) { clock += 100; advanceTimeBy(100) }
        assertEquals(0, stopped)
        repeat(3) { clock += 100; advanceTimeBy(100) }
        assertEquals(1, stopped)
        done.complete("late")
        assertEquals("late", copy.await())
    }

    @Test
    fun `a copy nobody wants any more is ended and leaves nothing to hand out`() = runTest {
        val copies = SharedWork<String>(backgroundScope)
        var ended = 0
        var started = 0
        val endless: suspend () -> String? = { started++; try { awaitCancellation() } finally { ended++ } }

        val asker = async { copies.run("content://a", work = endless) }
        runCurrent()
        copies.cancelUnless("content://a")
        runCurrent()
        assertEquals(0, ended) // it is the file being opened: left alone

        copies.cancelUnless("content://library-file")
        assertNull(asker.await())
        assertEquals(1, ended)

        // What a finished copy made is forgotten too once another file is the one being opened.
        assertEquals("track", copies.run("content://b") { "track" })
        copies.cancelUnless(null)
        assertEquals("again", copies.run("content://b") { started++; "again" })
        assertEquals(2, started)
    }

    @Test
    fun `another file ends the copy before it and its asker is told nothing`() = runTest {
        val copies = SharedWork<String>(backgroundScope)
        var firstEnded = false
        val old = async {
            copies.run("content://old") {
                try { awaitCancellation() } finally { firstEnded = true }
            }
        }
        runCurrent()

        assertEquals("new", copies.run("content://new") { "new" })

        assertNull(old.await())
        assertTrue(firstEnded)
    }

    @Test
    fun `a failure of the copy reaches the asker and the next asker starts afresh`() = runTest {
        val copies = SharedWork<String>(backgroundScope)
        assertNull(copies.run("content://a") { null })
        assertEquals("track", copies.run("content://a") { "track" })
    }

    @Test
    fun `a sender that stops answering is cut off and one that keeps going is not`() = runTest {
        var clock = 0L
        var progressAt = 0L
        var stopped = 0
        val read = CompletableDeferred<Unit>()
        val ticking = launch { while (true) { delay(100); clock += 100 } }

        // Progress every half second for three seconds: never cut off.
        val steady = withStallWatch(limitMs = 1_000, checkMs = 100, now = { clock }, lastProgress = { progressAt }, stop = { stopped++ }) {
            repeat(6) { delay(500); progressAt = clock }
            "copied"
        }
        assertEquals("copied", steady)
        assertEquals(1, stopped) // the one call after the work has ended

        // No progress at all: stopped once the limit has passed, which is what ends the read.
        progressAt = clock
        val stalled = async {
            assertFailsWith<IOException> {
                withStallWatch(limitMs = 1_000, checkMs = 100, now = { clock }, lastProgress = { progressAt }, stop = {
                    stopped++
                    read.completeExceptionally(IOException("stream closed"))
                }) { read.await() }
            }
        }
        advanceTimeBy(900)
        assertEquals(1, stopped)
        advanceTimeBy(400)
        assertEquals(2, stopped)
        stalled.await()
        ticking.cancelAndJoin()
    }

    @Test
    fun `a call that cannot be stopped holds nobody`() = runBlocking {
        val since = System.nanoTime()
        fun now() = (System.nanoTime() - since) / 1_000_000
        val hangs = CountDownLatch(1)
        try {
            withContext(Dispatchers.IO) {
                assertFailsWith<IOException> {
                    withStallWatch(100, 10, ::now, { 0L }, stop = { }, graceMs = 50) { hangs.await() }
                }
                val asker = launch { withStallWatch(60_000, 10, ::now, { 0L }, stop = { }) { hangs.await() } }
                delay(50)
                withTimeout(5_000) { asker.cancelAndJoin() }
            }
        } finally {
            hangs.countDown()
        }
    }

    @Test
    fun `cancelling the asker closes what is being read`() = runTest {
        var stopped = 0
        val job = launch {
            withStallWatch(limitMs = 60_000, checkMs = 1_000, now = { 0L }, lastProgress = { 0L }, stop = { stopped++ }) {
                awaitCancellation()
            }
        }
        runCurrent()
        assertEquals(0, stopped)
        job.cancelAndJoin()
        assertEquals(1, stopped)
        assertTrue(job.isCancelled)
    }

    @Test
    fun `what was made for an asker who left is handed back to be deleted`() = runTest {
        val undelivered = mutableListOf<String>()
        suspend fun copy(made: CompletableDeferred<String>) = withStallWatch(
            limitMs = 60_000, checkMs = 1_000, now = { 0L }, lastProgress = { 0L }, stop = {},
            onUndelivered = { undelivered += it },
        ) { withContext(NonCancellable) { made.await() } }

        // The copy ends after the asker has gone.
        val late = CompletableDeferred<String>()
        val first = launch { copy(late) }
        runCurrent()
        first.cancelAndJoin()
        late.complete("late")
        runCurrent()
        assertEquals(listOf("late"), undelivered)

        // It has ended, and the asker is cancelled before hearing of it.
        val made = CompletableDeferred<String>()
        val second = launch { copy(made) }
        runCurrent()
        made.complete("unheard")
        second.cancelAndJoin()
        runCurrent()
        assertEquals(listOf("late", "unheard"), undelivered)

        val heard = CompletableDeferred("heard")
        assertEquals("heard", copy(heard))
        assertEquals(listOf("late", "unheard"), undelivered)
    }
}
