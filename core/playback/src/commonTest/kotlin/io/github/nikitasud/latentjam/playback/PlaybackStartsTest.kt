/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class PlaybackStartsTest {

    private val a = TrackId("a")
    private val b = TrackId("b")
    private val c = TrackId("c")

    @Test
    fun aMusicLibrarySongCountsAsPlayingOnceItsStartIsConfirmed() {
        assertTrue(libraryStartConfirmed(waitedS = null) { false }, "nothing is waited for")
        // Never started: not playing for as long as it is waited for.
        for (waited in listOf(0.0, 0.5, 1.0, 4.9)) assertFalse(libraryStartConfirmed(waited) { false })
        // Right after a load the player may still speak of the song before; later, a missing notice costs no listen.
        assertFalse(libraryStartConfirmed(waitedS = 0.4) { true })
        assertTrue(libraryStartConfirmed(waitedS = 1.0) { true })
    }

    @Test
    fun `a return to the row an error chain began on begins no new play`() {
        val ledger = PlaybackStartLedger()
        ledger.announce(StartCause.USER_PICK, target = a)
        val picked = ledger.begin(a, observed = null)
        // A could no longer be read; the rows after it were tried in turn and none played.
        ledger.announce(StartCause.AUTO_ADVANCE, target = b)
        ledger.begin(b, observed = StartCause.SKIP_NEXT)
        ledger.announce(StartCause.AUTO_ADVANCE, target = c)
        ledger.begin(c, observed = StartCause.SKIP_NEXT)

        // The playhead goes back to A. The player reports the jump as a seek to a row far from the playhead.
        ledger.announceReturn(target = a, earlier = picked)
        val returned = ledger.begin(a, observed = StartCause.USER_PICK)

        // The play that was interrupted, under its own number and with no cause: nobody picked A a second time.
        assertEquals(PlaybackStart(picked.sequence, a, cause = null), returned)
        assertEquals(returned, ledger.current)
        // What begins next is counted on from the rows the chain tried.
        assertEquals(PlaybackStart(4, b, StartCause.AUTO_ADVANCE), ledger.begin(b, observed = StartCause.AUTO_ADVANCE))
    }

    @Test
    fun `a return to a row whose start nobody recorded has no cause either`() {
        val ledger = PlaybackStartLedger()
        ledger.begin(b, observed = StartCause.AUTO_ADVANCE)

        ledger.announceReturn(target = a, earlier = null)
        assertEquals(PlaybackStart(2, a, cause = null), ledger.begin(a, observed = StartCause.USER_PICK))

        // An earlier start of another track is not this row's.
        ledger.announceReturn(target = c, earlier = PlaybackStart(1, b, StartCause.AUTO_ADVANCE))
        assertEquals(PlaybackStart(3, c, cause = null), ledger.begin(c, observed = StartCause.SKIP_PREVIOUS))
    }

    @Test
    fun `a row that takes the place of one taken out begins with no cause`() {
        val ledger = PlaybackStartLedger()
        ledger.begin(a, observed = StartCause.USER_PICK)
        ledger.queuedByHand(b)

        // A is swiped out of the queue while it plays; the player is sent to B, which it reports as a skip.
        ledger.announceUnchosen(target = b)
        assertEquals(PlaybackStart(2, b, cause = null), ledger.begin(b, observed = StartCause.SKIP_NEXT))

        // As where the player makes that move by itself: the mark of a hand-queued row is spent on it.
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(b, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `an unchosen move that never came true labels nothing later`() {
        val ledger = PlaybackStartLedger()
        ledger.announceUnchosen(target = b)
        ledger.begin(c, observed = StartCause.USER_PICK)

        assertEquals(StartCause.SKIP_NEXT, ledger.begin(b, observed = StartCause.SKIP_NEXT).cause)
    }

    @Test
    fun `a new queue forgets an unchosen move that was never made`() {
        val ledger = PlaybackStartLedger()
        ledger.announceUnchosen(target = b)
        ledger.forgetQueued()

        assertEquals(StartCause.USER_PICK, ledger.begin(b, observed = StartCause.USER_PICK).cause)
    }

    @Test
    fun `a return that never came true labels nothing later`() {
        val ledger = PlaybackStartLedger()
        val first = ledger.begin(a, observed = StartCause.USER_PICK)
        ledger.announceReturn(target = a, earlier = first)

        // Another row became current instead; a later pick of A is a pick.
        ledger.begin(b, observed = StartCause.SKIP_NEXT)
        assertEquals(PlaybackStart(3, a, StartCause.USER_PICK), ledger.begin(a, observed = StartCause.USER_PICK))
    }

    @Test
    fun `a return leaves a track queued by hand marked for when it plays`() {
        val ledger = PlaybackStartLedger()
        ledger.queuedByHand(a)
        ledger.announceReturn(target = a, earlier = null)
        ledger.begin(a, observed = StartCause.USER_PICK)

        assertEquals(StartCause.QUEUED, ledger.begin(a, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `an announced start labels the track it named`() {
        val ledger = PlaybackStartLedger()
        ledger.announce(StartCause.USER_PICK, target = a)

        assertEquals(PlaybackStart(1, a, StartCause.USER_PICK), ledger.begin(a, observed = null))
    }

    @Test
    fun `a different track falls back to what the player observed`() {
        val ledger = PlaybackStartLedger()
        // Next was pressed for B, but the current track ended and A began first.
        ledger.announce(StartCause.SKIP_NEXT, target = b)

        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(a, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `an automatic advance onto a track queued by hand is queued only once`() {
        val ledger = PlaybackStartLedger()
        ledger.queuedByHand(b)
        ledger.begin(a, observed = StartCause.AUTO_ADVANCE)

        assertEquals(StartCause.QUEUED, ledger.begin(b, observed = StartCause.AUTO_ADVANCE).cause)
        // The queued row played; the same track coming round again is an ordinary advance.
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(b, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `any other start of a queued track keeps its own cause and spends the mark`() {
        val ledger = PlaybackStartLedger()
        ledger.queuedByHand(b)
        assertEquals(StartCause.SKIP_NEXT, ledger.begin(b, observed = StartCause.SKIP_NEXT).cause)
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(b, observed = StartCause.AUTO_ADVANCE).cause)

        ledger.queuedByHand(c)
        ledger.announce(StartCause.USER_PICK, target = c)
        assertEquals(StartCause.USER_PICK, ledger.begin(c, observed = StartCause.AUTO_ADVANCE).cause)
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(c, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `an announced advance onto a queued track is queued too`() {
        // A row that would not open was passed over; the next one is still the listener's queued track.
        val ledger = PlaybackStartLedger()
        ledger.queuedByHand(b)
        ledger.announce(StartCause.AUTO_ADVANCE, target = b)
        assertEquals(StartCause.QUEUED, ledger.begin(b, observed = null).cause)
    }

    @Test
    fun `a queued track that left the queue or whose queue was replaced is not queued`() {
        val ledger = PlaybackStartLedger()
        ledger.queuedByHand(b)
        ledger.queuedByHand(c)
        ledger.unqueued(b)
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(b, observed = StartCause.AUTO_ADVANCE).cause)

        ledger.forgetQueued()
        assertEquals(StartCause.AUTO_ADVANCE, ledger.begin(c, observed = StartCause.AUTO_ADVANCE).cause)
    }

    @Test
    fun `a track is known as queued by hand until it begins or leaves the queue`() {
        val ledger = PlaybackStartLedger()
        assertFalse(ledger.isQueuedByHand(b))
        ledger.queuedByHand(b)
        ledger.queuedByHand(c)
        assertTrue(ledger.isQueuedByHand(b))
        ledger.begin(b, observed = StartCause.AUTO_ADVANCE)
        assertFalse(ledger.isQueuedByHand(b))
        assertTrue(ledger.isQueuedByHand(c))
        ledger.unqueued(c)
        assertFalse(ledger.isQueuedByHand(c))
    }

    @Test
    fun `a row moved up or brought back ahead of the playhead is asked for sooner`() {
        // Playing row 2: row 6 moved to 3 is promoted; moved to 7, or behind the playhead, is not.
        assertTrue(movedTowardPlayhead(from = 6, to = 3, current = 2))
        assertFalse(movedTowardPlayhead(from = 3, to = 6, current = 2))
        assertFalse(movedTowardPlayhead(from = 6, to = 1, current = 2))
        assertFalse(movedTowardPlayhead(from = 6, to = 2, current = 2))
        assertFalse(movedTowardPlayhead(from = 6, to = 3, current = null))
        // A row already played, dragged ahead of the playhead, is asked for again.
        assertTrue(movedTowardPlayhead(from = 1, to = 4, current = 2))
        // Rows 0..4 playing 2: row 1 taken out makes the playing row 1, so index 2 is right after it.
        assertTrue(movedTowardPlayhead(from = 1, to = 2, current = 2))
        assertFalse(movedTowardPlayhead(from = 1, to = 1, current = 2))
        // The playing row itself is not queued by moving it.
        assertFalse(movedTowardPlayhead(from = 2, to = 4, current = 2))
        assertFalse(movedTowardPlayhead(from = 1, to = 0, current = 2))
    }

    @Test
    fun `an announcement that did not come true cannot label a later start`() {
        val ledger = PlaybackStartLedger()
        ledger.announce(StartCause.SKIP_PREVIOUS, target = b)
        ledger.begin(a, observed = StartCause.AUTO_ADVANCE)

        assertNull(ledger.begin(b, observed = null).cause)
    }

    @Test
    fun `every start is newer than the last even when the same track repeats`() {
        val ledger = PlaybackStartLedger()
        val first = ledger.begin(a, StartCause.USER_PICK)
        val repeat = ledger.begin(a, StartCause.REPEAT)

        assertTrue(repeat.sequence > first.sequence)
        assertEquals(repeat, ledger.current)
    }

    @Test
    fun `a playlist change around the same playing track continues its play`() {
        val ledger = PlaybackStartLedger()
        val picked = ledger.begin(a, StartCause.USER_PICK)
        // A generated cover replaced the current row's metadata; nothing started again.
        ledger.playlistChanged(a)

        assertEquals(picked, ledger.current)
    }

    @Test
    fun `a playlist change a command announced is a new play`() {
        val ledger = PlaybackStartLedger()
        ledger.begin(a, StartCause.AUTO_ADVANCE)
        // The listener tapped the track that was already playing.
        ledger.announce(StartCause.USER_PICK, target = a)
        ledger.playlistChanged(a)

        assertEquals(PlaybackStart(2, a, StartCause.USER_PICK), ledger.current)
    }

    @Test
    fun `a playlist change to another track is a new play nobody explained`() {
        val ledger = PlaybackStartLedger()
        ledger.begin(a, StartCause.USER_PICK)
        // The playing row was removed and the next one took its place.
        ledger.playlistChanged(b)

        assertEquals(PlaybackStart(2, b, cause = null), ledger.current)
    }

    @Test
    fun `an unannounced jump reads as the skip it matches and anywhere else as a direct pick`() {
        assertEquals(StartCause.SKIP_NEXT, seekStartCause(toIndex = 4, nextIndex = 4, previousIndex = 2))
        assertEquals(StartCause.SKIP_PREVIOUS, seekStartCause(toIndex = 2, nextIndex = 4, previousIndex = 2))
        assertEquals(StartCause.USER_PICK, seekStartCause(toIndex = 9, nextIndex = 4, previousIndex = 2))
        // The last row with repeat off has no successor; the first row is then a direct choice.
        assertEquals(StartCause.USER_PICK, seekStartCause(toIndex = 0, nextIndex = null, previousIndex = 5))
    }

    @Test
    fun `a queue set from outside the app starts on the row its controller asked for`() {
        assertEquals(b, externalQueueStart(listOf(a, b, c), startIndex = 1, shuffled = false))
        // A given row wins over shuffle: the player starts there, whatever order follows.
        assertEquals(b, externalQueueStart(listOf(a, b, c), startIndex = 1, shuffled = true))
    }

    @Test
    fun `a queue set from outside without a start row begins on its first`() {
        assertEquals(a, externalQueueStart(listOf(a, b), startIndex = null, shuffled = false))
        // One row comes first in any order.
        assertEquals(a, externalQueueStart(listOf(a), startIndex = null, shuffled = true))
    }

    @Test
    fun `a shuffled queue set from outside without a start row names no track`() {
        // The player draws its first row at random. A guess at row 0 could outlive the change and
        // label a later start of that track as a pick.
        assertNull(externalQueueStart(listOf(a, b), startIndex = null, shuffled = true))
    }

    @Test
    fun `a queue set from outside that cannot start names no track`() {
        // The row asked for did not resolve, and the player rejects a start past its end.
        assertNull(externalQueueStart(listOf(a), startIndex = 1, shuffled = false))
        assertNull(externalQueueStart(emptyList<TrackId>(), startIndex = null, shuffled = false))
    }

    @Test
    fun `an appended recommendation keeps its plan position and a continuation has none`() {
        val positions = mutableMapOf<TrackId, Int>()
        recordSmartPlanPosition(positions, a, SmartChoice(TrackDescriptor(a), planPosition = 2))
        assertEquals(mapOf(a to 2), positions)

        // Later SMART abstained and A came back as a labelled continuation.
        recordSmartPlanPosition(positions, a, choice = null)
        assertEquals(emptyMap(), positions)
    }

    @Test
    fun `a track queued by hand loses the plan position an earlier SMART row left`() {
        val positions = mutableMapOf(a to 3, b to 4)
        val removals = mutableSetOf(a, b)
        // SMART played A from slot 3 earlier; the listener now queues A again with Play next.
        releaseSmartProvenance(positions, mutableSetOf(), removals, a)

        assertEquals(mapOf(b to 4), positions)
        // The listener wants A now, so an earlier removal of it is withdrawn with the position.
        assertEquals(setOf(b), removals)
    }

    @Test
    fun `a track queued by hand is no longer labelled as the filler SMART fell back to`() {
        val positions = mutableMapOf(b to 4)
        val continuations = mutableSetOf(a, b)
        val removals = mutableSetOf(a)
        // SMART found nothing better and queued A as a labelled continuation; the listener now
        // queues A with Add to queue.
        releaseSmartProvenance(positions, continuations, removals, a)

        assertEquals(setOf(b), continuations)
        assertEquals(mapOf(b to 4), positions)
        assertEquals(emptySet(), removals)
    }

    @Test
    fun `a row that left the queue takes its plan position with it`() {
        val snapshot = PlaybackPlanPositionSnapshot()
        val positions = mutableMapOf(a to 1, b to 2)

        assertEquals(mapOf(a to 1), snapshot.get(listOf(TrackDescriptor(a)), positions))
        // Pruned at the source too: B queued again by hand later is not SMART's pick.
        assertEquals(mapOf(a to 1), positions)
    }

    @Test
    fun `a row on its way to the player keeps its plan position until the queue shows it`() {
        val snapshot = PlaybackPlanPositionSnapshot()
        val positions = mutableMapOf(b to 1)
        snapshot.sent(listOf(b))

        // Published only for rows the queue has, however often it is asked before the row lands.
        assertEquals(emptyMap(), snapshot.get(listOf(TrackDescriptor(a)), positions))
        assertEquals(emptyMap(), snapshot.get(listOf(TrackDescriptor(a)), positions))
        assertEquals(mapOf(b to 1), snapshot.get(listOf(TrackDescriptor(a), TrackDescriptor(b)), positions))
        // Shown once, it is a row like any other: it leaves with its position.
        assertEquals(emptyMap(), snapshot.get(listOf(TrackDescriptor(a)), positions))
        assertEquals(emptyMap(), positions)
    }

    @Test
    fun `a row the player never took loses its plan position`() {
        val snapshot = PlaybackPlanPositionSnapshot()
        val positions = mutableMapOf(b to 1)
        val queue = listOf(TrackDescriptor(a))
        snapshot.sent(listOf(b))
        snapshot.get(queue, positions)

        snapshot.notTaken(listOf(b))

        assertEquals(emptyMap(), snapshot.get(queue, positions))
        assertEquals(emptyMap(), positions)
    }

    @Test
    fun `another queue does not wait for the rows sent to the one before it`() {
        val snapshot = PlaybackPlanPositionSnapshot()
        val positions = mutableMapOf(b to 1)
        snapshot.sent(listOf(b))
        snapshot.get(listOf(TrackDescriptor(a)), positions)

        // A new start names a plan position for the same track, whose row its queue does not have.
        snapshot.forgetSent()
        positions.clear()
        positions[b] = 3

        assertEquals(emptyMap(), snapshot.get(listOf(TrackDescriptor(a)), positions))
        assertEquals(emptyMap(), positions)
    }

    @Test
    fun `a track that ends and is followed by its own row is a repeat`() {
        // One song under repeat all.
        assertEquals(StartCause.REPEAT, startCauseAfterMove(previousRow = 0, row = 0, StartCause.AUTO_ADVANCE))
        // Two rows: playback moved on, also from the last back to the first.
        assertEquals(StartCause.AUTO_ADVANCE, startCauseAfterMove(previousRow = 0, row = 1, StartCause.AUTO_ADVANCE))
        assertEquals(StartCause.AUTO_ADVANCE, startCauseAfterMove(previousRow = 1, row = 0, StartCause.AUTO_ADVANCE))
        // Next on the only row is still the listener's Next.
        assertEquals(StartCause.SKIP_NEXT, startCauseAfterMove(previousRow = 0, row = 0, StartCause.SKIP_NEXT))
    }

    @Test
    fun applesPlayerThatPausesAtTheEndOfItsSongHasEndedIt() {
        fun ended(seen: LibraryPosition?, now: Long, after: Double, length: Long? = 200_000) =
            libraryPauseIsEnd(seen, now, length, nowS = (seen?.atS ?: 0.0) + after)
        // Back at the start, or at its very end, half a second after it was last seen playing.
        assertTrue(ended(LibraryPosition(199_400, 10.0), now = 0, after = 0.5))
        assertTrue(ended(LibraryPosition(199_400, 10.0), now = 200_040, after = 0.5))
        // Nobody looked for a minute: the app was not in front.
        assertTrue(ended(LibraryPosition(140_000, 10.0), now = 0, after = 60.0))

        // A pause in the middle, the headphones pulled out near the end, and a control that went back to the start.
        assertFalse(ended(LibraryPosition(90_000, 10.0), now = 90_400, after = 0.5))
        assertFalse(ended(LibraryPosition(198_000, 10.0), now = 198_400, after = 0.5))
        assertFalse(ended(LibraryPosition(90_000, 10.0), now = 0, after = 0.5))
        // Never seen playing, or of no known length.
        assertFalse(ended(null, now = 0, after = 0.5))
        assertFalse(ended(LibraryPosition(199_400, 10.0), now = 0, after = 0.5, length = null))
    }
}
