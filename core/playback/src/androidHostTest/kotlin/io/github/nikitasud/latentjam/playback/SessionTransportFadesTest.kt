/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
internal class SessionTransportFadesTest {

    /**
     * Just enough of an ExoPlayer: a queue of ids, a playhead, the transport flags and the events the
     * envelope listens to. Seeks land at once, as ExoPlayer masks them.
     */
    private class FakeExo {
        val ids = mutableListOf("a", "b", "c", "d")
        var index = 0
        var positionMs = 10_000L
        var playWhenReady = true
        var playbackState = Player.STATE_READY
        var volume = 1f
        val listeners = mutableListOf<Player.Listener>()

        /** When set, the playhead advances with this clock while playing, as a real output drains its buffer. */
        var clock: (() -> Long)? = null
        private var playingSince = 0L

        fun startClock(now: () -> Long) {
            clock = now
            playingSince = now()
        }

        private fun playhead(): Long = clock?.takeIf { isPlaying }?.let { positionMs + (it() - playingSince) } ?: positionMs

        /** Transport commands that reached the player, with their arguments. */
        val calls = mutableListOf<String>()

        val isPlaying get() = playWhenReady && playbackState == Player.STATE_READY

        val player: Player = Proxy.newProxyInstance(
            Player::class.java.classLoader,
            arrayOf(Player::class.java),
        ) { _, method, args ->
            when (method.name) {
                "isPlaying" -> isPlaying
                "getPlayWhenReady" -> playWhenReady
                "getPlaybackState" -> playbackState
                "getCurrentPosition" -> playhead()
                "getPlaybackParameters" -> androidx.media3.common.PlaybackParameters.DEFAULT
                "getCurrentMediaItemIndex" -> index
                "getMediaItemCount" -> ids.size
                "getMediaItemAt" -> MediaItem.Builder().setMediaId(ids[args[0] as Int]).build()
                "hasNextMediaItem" -> index + 1 < ids.size
                "getNextMediaItemIndex" -> if (index + 1 < ids.size) index + 1 else C.INDEX_UNSET
                "hasPreviousMediaItem" -> index > 0
                "getPreviousMediaItemIndex" -> if (index > 0) index - 1 else C.INDEX_UNSET
                "getMaxSeekToPreviousPosition" -> 3_000L
                "getVolume" -> volume
                "setVolume" -> volume = args[0] as Float
                "addListener" -> listeners += args[0] as Player.Listener
                "removeListener" -> listeners -= args[0] as Player.Listener
                "play" -> changePlayWhenReady(true)
                "pause" -> changePlayWhenReady(false)
                "prepare" -> calls += "prepare"
                "seekToNextMediaItem", "seekToNext" -> if (index + 1 < ids.size) moveTo(index + 1, 0L, method.name)
                "seekToPrevious" -> {
                    if (index > 0 && positionMs <= 3_000L) moveTo(index - 1, 0L, "seekToPrevious") else seekWithin(0L, "seekToPrevious")
                }
                "seekToPreviousMediaItem" -> if (index > 0) moveTo(index - 1, 0L, method.name)
                "seekTo" -> if (args.size == 1) {
                    seekWithin(args[0] as Long, "seekTo(${args[0]})")
                } else {
                    moveTo(args[0] as Int, args[1] as Long, "seekTo(${args[0]}, ${args[1]})")
                }
                "seekToDefaultPosition" -> if (args.isNullOrEmpty()) {
                    seekWithin(0L, "seekToDefaultPosition")
                } else {
                    moveTo(args[0] as Int, 0L, "seekToDefaultPosition(${args[0]})")
                }
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Integer.TYPE -> 0
                    java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f
                    else -> null
                }
            }
        } as Player

        fun changePlayWhenReady(value: Boolean) {
            calls += if (value) "play" else "pause"
            if (playWhenReady == value) return
            val wasPlaying = isPlaying
            positionMs = playhead()
            clock?.let { playingSince = it() }
            playWhenReady = value
            listeners.toList().forEach {
                it.onPlayWhenReadyChanged(value, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            }
            if (wasPlaying != isPlaying) listeners.toList().forEach { it.onIsPlayingChanged(isPlaying) }
        }

        fun moveTo(target: Int, position: Long, call: String) {
            calls += call
            val changed = target != index
            index = target
            positionMs = position
            if (changed) {
                listeners.toList().forEach {
                    it.onMediaItemTransition(null, Player.MEDIA_ITEM_TRANSITION_REASON_SEEK)
                }
            }
        }

        fun seekWithin(position: Long, call: String) {
            calls += call
            positionMs = position
        }

        /** A row added at the end, as the app's SMART top-up does. */
        fun append(id: String) {
            ids += id
            listeners.toList().forEach {
                it.onTimelineChanged(Timeline.EMPTY, Player.TIMELINE_CHANGE_REASON_PLAYLIST_CHANGED)
            }
        }

        /** The last row played out. */
        fun end() {
            playbackState = Player.STATE_ENDED
            listeners.toList().forEach { it.onPlaybackStateChanged(playbackState) }
            listeners.toList().forEach { it.onIsPlayingChanged(false) }
        }

        /** The track ran out and the player moved on by itself (gapless or a crossfade). */
        fun advanceByItself() {
            index++
            positionMs = 0L
            listeners.toList().forEach {
                it.onMediaItemTransition(null, Player.MEDIA_ITEM_TRANSITION_REASON_AUTO)
            }
        }
    }

    private class Rig(scope: TestScope, output: EqualizerMeter? = null) {
        val exo = FakeExo()
        val announced = mutableListOf<Pair<StartCause, Int>>()
        val published = mutableListOf<Boolean>()
        var fromApp = false
        var noCaller = false
        var inCall = false
        val fades = SessionTransportFades(
            player = exo.player,
            scope = scope.backgroundScope,
            nowMs = { scope.currentTime },
            announce = { cause, index -> announced += cause to index },
            publishPausePending = { published += it },
            output = output,
            heldByCall = { inCall },
        )
        val session = TransportFadingPlayer(exo.player, fades) { !fromApp && !noCaller }
    }

    @Test
    fun theHoldFollowsTheRealOutputBuffer() {
        assertEquals(950L, routeGuardHoldMs(250_000L), "Media3's usual 250 ms buffer")
        assertEquals(1450L, routeGuardHoldMs(750_000L), "Media3's largest")
        assertEquals(ROUTE_GUARD_PLAYED_MS, routeGuardHoldMs(Long.MIN_VALUE + 1), "unknown: the safe default")
    }

    @Test
    fun theGuardFollowsWhatIsBufferedNotThePreviousRoute() {
        assertFalse(AndroidEqualizerController.levelDrop(EqualizerMeter.NOTHING_PROCESSED, -1800), "nothing buffered")
        assertFalse(AndroidEqualizerController.levelDrop(-1800, -1800), "replugged while paused: buffer is already quiet")
        assertFalse(AndroidEqualizerController.levelDrop(-1800, 0), "a louder output needs no guard")
        assertTrue(AndroidEqualizerController.levelDrop(0, -1800))
    }

    @Test
    fun aQuieterOutputLowersTheBufferedAudioAtOnceAndOnlyCountsPlayedTime() = runTest {
        val rig = Rig(this)
        rig.exo.startClock { currentTime }
        val ratio = AndroidEqualizerController.levelRatio(0, -1800)
        rig.exo.playWhenReady = false
        rig.fades.guardLevelDrop(0, -1800)
        assertEquals(ratio, rig.exo.volume, 1e-6f, "the paused buffer already plays at the new level")
        advanceTimeBy(5_000L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "time paused does not play the buffer out")
        rig.exo.changePlayWhenReady(true)
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS - 100L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "held until the old buffer has played")
        advanceTimeBy(100L + ROUTE_GUARD_RISE_MS / 2)
        runCurrent()
        assertTrue(rig.exo.volume > ratio && rig.exo.volume < 1f, "rises, does not jump: ${rig.exo.volume}")
        advanceTimeBy(ROUTE_GUARD_RISE_MS)
        runCurrent()
        assertEquals(1f, rig.exo.volume)
        rig.fades.guardLevelDrop(-1800, 0)
        assertEquals(1f, rig.exo.volume, "a louder output needs no guard")
    }

    @Test
    fun aStalledOutputDoesNotCountAsPlayed() = runTest {
        val rig = Rig(this)
        // Playing but the playhead stands still (the new device is opening): nothing drains, the guard holds.
        rig.fades.guardLevelDrop(0, -1800)
        advanceTimeBy(5_000L)
        runCurrent()
        assertEquals(AndroidEqualizerController.levelRatio(0, -1800), rig.exo.volume, 1e-6f)
        rig.exo.startClock { currentTime }
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS + ROUTE_GUARD_RISE_MS + 100L)
        runCurrent()
        assertEquals(1f, rig.exo.volume, "once the playhead moves a second, it lifts")
    }

    @Test
    fun guardsDoNotMultiplyAndASeekEndsThem() = runTest {
        val rig = Rig(this)
        rig.fades.guardLevelDrop(0, -1800)
        rig.fades.guardLevelDrop(-1800, -1800)
        rig.fades.guardLevelDrop(0, -1800)
        assertEquals(AndroidEqualizerController.levelRatio(0, -1800), rig.exo.volume, 1e-6f, "a DAC that drops out and back")
        rig.fades.guardLevelDrop(-1800, -3000)
        assertEquals(AndroidEqualizerController.levelRatio(0, -3000), rig.exo.volume, 1e-6f, "the 0 dB audio may still be buffered")
        val here = Player.PositionInfo(null, 0, null, null, 0, 5_000L, 5_000L, C.INDEX_UNSET, C.INDEX_UNSET)
        val there = Player.PositionInfo(null, 0, null, null, 0, 9_000L, 9_000L, C.INDEX_UNSET, C.INDEX_UNSET)
        rig.exo.listeners.toList().forEach { it.onPositionDiscontinuity(here, here, Player.DISCONTINUITY_REASON_SEEK) }
        assertTrue(rig.exo.volume < 1f, "a seek to the same place may flush nothing: still guarded")
        rig.exo.listeners.toList().forEach { it.onPositionDiscontinuity(here, there, Player.DISCONTINUITY_REASON_SEEK) }
        assertTrue(rig.exo.volume < 1f, "the playback thread flushes just after the seek call")
        advanceTimeBy(300L)
        runCurrent()
        assertEquals(1f, rig.exo.volume, "a seek emptied the buffer")
        rig.fades.guardLevelDrop(0, -1800)
        rig.fades.replaceQueue()
        assertTrue(rig.exo.volume < 1f, "the new queue empties the buffer just after")
        advanceTimeBy(300L)
        runCurrent()
        assertEquals(1f, rig.exo.volume, "then the guard ends")
        // A guard that starts after the new queue's flush (the route re-checked late) is not the one to end.
        rig.fades.guardLevelDrop(0, -1800)
        rig.fades.replaceQueue()
        advanceTimeBy(100L)
        rig.fades.guardLevelDrop(0, -1800)
        advanceTimeBy(300L)
        runCurrent()
        assertTrue(rig.exo.volume < 1f, "the newer guard holds")
        rig.exo.listeners.toList().forEach { it.onPlaybackStateChanged(Player.STATE_IDLE) }
        assertEquals(1f, rig.exo.volume, "a stop released the buffer: the guard ends")
    }

    @Test
    fun aLaterWeakerDropNeverRelaxesAGuardThatHolds() = runTest {
        val rig = Rig(this)
        rig.exo.startClock { currentTime }
        val deep = AndroidEqualizerController.levelRatio(0, -3000)
        // A sensitive DAC connects (0 dB audio buffered, the DAC wants -30 dB); a moment later a smaller drop
        // arrives, a level lowered by hand on the output the system still names. The first audio is still buffered.
        rig.fades.guardLevelDrop(0, -3000)
        rig.fades.guardLevelDrop(0, -1800)
        assertEquals(deep, rig.exo.volume, 1e-6f, "the deeper guard stays")
        rig.fades.guardLevelDrop(-600, -900)
        assertEquals(deep, rig.exo.volume, 1e-6f)
        // The weaker drop does start the hold over: the guard lasts until what it covers has played.
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS - 100L)
        runCurrent()
        assertEquals(deep, rig.exo.volume, 1e-6f)
        advanceTimeBy(100L + ROUTE_GUARD_RISE_MS + 100L)
        runCurrent()
        assertEquals(1f, rig.exo.volume)
        // Once it is over, a new drop is measured on its own.
        rig.fades.guardLevelDrop(0, -1800)
        assertEquals(AndroidEqualizerController.levelRatio(0, -1800), rig.exo.volume, 1e-6f)
    }

    /** The last stage takes [count] blocks of a tenth of a second and puts each out whole, as while music plays. */
    private fun EqualizerMeter.takeTenths(count: Int) = repeat(count) {
        onStageBlock(100_000L)
        onStageOutput(100_000L)
    }

    @Test
    fun whereTheOutputReportsTheGuardWaitsForAWholeBufferOfNewAudio() = runTest {
        val output = EqualizerMeter()
        val rig = Rig(this, output)
        rig.exo.startClock { currentTime }
        val ratio = AndroidEqualizerController.levelRatio(0, -1800)
        output.outputBufferUs = 250_000L
        // Music has been playing; then the drop, and the new device opening stalls the output: it takes nothing
        // more. The playhead Media3 reports keeps moving all the same.
        output.takeTenths(50)
        rig.fades.guardLevelDrop(0, -1800)
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS + 1_000L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "played time alone does not end it: the old audio is still in the buffer")
        // The output takes audio again. A block counts once the next one is asked for, so five blocks are 0.4 s the
        // output is known to have: short of its quarter-second buffer and the quarter second on top.
        output.takeTenths(5)
        advanceTimeBy(100L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "not a whole buffer of new audio yet")
        output.takeTenths(1)
        advanceTimeBy(50L + ROUTE_GUARD_RISE_MS + 50L)
        runCurrent()
        assertEquals(1f, rig.exo.volume, "the buffer holds only audio rendered after the drop: the guard rises")

        // New audio taken long before the least time is over: the least time still holds.
        rig.fades.guardLevelDrop(0, -1800)
        output.takeTenths(20)
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS - 100L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f)
        advanceTimeBy(100L + ROUTE_GUARD_RISE_MS + 50L)
        runCurrent()
        assertEquals(1f, rig.exo.volume)

        // A larger buffer needs more new audio; one that never said its size counts as Media3's largest.
        val unknown = EqualizerMeter()
        val other = Rig(this, unknown)
        other.exo.startClock { currentTime }
        unknown.takeTenths(50)
        other.fades.guardLevelDrop(0, -1800)
        unknown.takeTenths(10)
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS + 500L)
        runCurrent()
        assertEquals(ratio, other.exo.volume, 1e-6f, "0.9 s of new audio is less than 0.75 s and a quarter")
        unknown.takeTenths(1)
        advanceTimeBy(50L + ROUTE_GUARD_RISE_MS + 50L)
        runCurrent()
        assertEquals(1f, other.exo.volume)

        // What the stage put out before a flush may never have reached the output: it is not counted.
        rig.fades.guardLevelDrop(0, -1800)
        repeat(20) {
            output.onStageBlock(100_000L)
            output.onStageOutput(100_000L)
            output.onStageFlushed()
        }
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS + 1_000L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "nothing is known to have been taken")

        // A stalled output is given nothing while the playhead runs on, for as long as a device takes to open: the
        // old audio is still in its buffer, and no amount of such time ends the guard.
        advanceTimeBy(ROUTE_GUARD_OVERTIME_MS + 5_000L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f, "a stall is not audio that never comes")

        // Audio that flows and is never known to be taken does not hold the music down for good: three seconds of
        // it beyond the buffer and its margin end the guard. Twenty tenths were given above.
        val enoughTenths = ((250_000L + 250_000L) / 100_000L + ROUTE_GUARD_OVERTIME_MS / 100L).toInt()
        repeat(enoughTenths - 20 - 1) {
            output.onStageBlock(100_000L)
            output.onStageOutput(100_000L)
            output.onStageFlushed()
        }
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f)
        output.onStageBlock(100_000L)
        output.onStageOutput(100_000L)
        output.onStageFlushed()
        advanceTimeBy(100L + ROUTE_GUARD_RISE_MS + 50L)
        runCurrent()
        assertEquals(1f, rig.exo.volume)
    }

    @Test
    fun aLevelLoweredByHandIsGuardedOnlyUntilTheOldAudioIsGone() = runTest {
        val output = EqualizerMeter()
        val rig = Rig(this, output)
        rig.exo.startClock { currentTime }
        output.outputBufferUs = 250_000L
        output.takeTenths(50)
        /** Music plays for [tenths] tenths of a second. */
        suspend fun play(tenths: Int) = repeat(tenths) {
            output.takeTenths(1)
            advanceTimeBy(100L)
            runCurrent()
        }
        // Dragged down by 6 dB in steps of half a dB, a step every tenth of a second: each step is a drop.
        for (step in 1..12) {
            rig.fades.guardLevelDrop(0, -50 * step, byHand = true)
            play(1)
        }
        val ratio = AndroidEqualizerController.levelRatio(0, -600)
        assertEquals(ratio, rig.exo.volume, 1e-6f, "held through the drag: the 0 dB audio is in the buffer until then")
        // After the last step the output needs its quarter-second buffer and a quarter second more of new audio.
        // The step's own tenth is in; four more are not enough, the fifth is.
        play(3)
        assertEquals(ratio, rig.exo.volume, 1e-6f)
        play(2)
        assertTrue(rig.exo.volume > ratio, "no least time for a drop by hand: it rises after 0.6 s, not 1.5: ${rig.exo.volume}")
        play(4)
        assertEquals(1f, rig.exo.volume)

        // A drop by hand never shortens a guard that has a least time: the output it covers may still be opening.
        val deep = AndroidEqualizerController.levelRatio(0, -1800)
        rig.fades.guardLevelDrop(0, -1800)
        rig.fades.guardLevelDrop(-600, -900, byHand = true)
        assertEquals(deep, rig.exo.volume, 1e-6f)
        play(10)
        assertEquals(deep, rig.exo.volume, 1e-6f, "a second of new audio, but the least time is not over")
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS - 1_000L + ROUTE_GUARD_RISE_MS + 100L)
        runCurrent()
        assertEquals(1f, rig.exo.volume)
        // Once that guard is over, a drop by hand is one by hand again.
        rig.fades.guardLevelDrop(0, -600, byHand = true)
        play(7)
        assertTrue(rig.exo.volume > ratio)
        play(4)

        // Paused, nothing is taken and nothing plays: the guard stays for as long as the pause.
        rig.fades.guardLevelDrop(0, -600, byHand = true)
        rig.exo.changePlayWhenReady(false)
        advanceTimeBy(20_000L)
        runCurrent()
        assertEquals(ratio, rig.exo.volume, 1e-6f)

        // Where no output reports, played time is all there is: it holds for a drop by hand too.
        val blind = Rig(this)
        blind.exo.startClock { currentTime }
        blind.fades.guardLevelDrop(0, -600, byHand = true)
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS - 100L)
        runCurrent()
        assertEquals(ratio, blind.exo.volume, 1e-6f)
        advanceTimeBy(100L + ROUTE_GUARD_RISE_MS + 100L)
        runCurrent()
        assertEquals(1f, blind.exo.volume)
    }

    @Test
    fun aSeekEndsTheGuardOnlyOnceTheOutputWasEmptied() = runTest {
        val output = EqualizerMeter()
        val rig = Rig(this, output)
        output.takeTenths(50)
        val here = Player.PositionInfo(null, 0, null, null, 0, 5_000L, 5_000L, C.INDEX_UNSET, C.INDEX_UNSET)
        val there = Player.PositionInfo(null, 0, null, null, 0, 9_000L, 9_000L, C.INDEX_UNSET, C.INDEX_UNSET)
        rig.fades.guardLevelDrop(0, -1800)
        rig.exo.listeners.toList().forEach { it.onPositionDiscontinuity(here, there, Player.DISCONTINUITY_REASON_SEEK) }
        // The playback thread is busy: the output still holds the old audio long after the seek was asked for.
        advanceTimeBy(1_000L)
        runCurrent()
        assertTrue(rig.exo.volume < 1f, "not by the clock: the output has not been emptied yet")
        output.onOutputFlushed()
        advanceTimeBy(50L)
        runCurrent()
        assertEquals(1f, rig.exo.volume, "emptied: nothing old is left to guard")

        // A seek after which the output is never emptied leaves the guard to its own course.
        rig.fades.guardLevelDrop(0, -1800)
        rig.exo.listeners.toList().forEach { it.onPositionDiscontinuity(here, there, Player.DISCONTINUITY_REASON_SEEK) }
        advanceTimeBy(10_000L)
        runCurrent()
        assertTrue(rig.exo.volume < 1f, "the playhead stands still and nothing was flushed: still guarded")
        // An emptied output ends a guard by itself too, seek or not: its count says so whoever asked for it.
        output.onOutputFlushed()
        rig.exo.startClock { currentTime }
        advanceTimeBy(ROUTE_GUARD_PLAYED_MS + ROUTE_GUARD_RISE_MS + 100L)
        runCurrent()
        assertEquals(1f, rig.exo.volume)
    }

    @Test
    fun anOutsidePauseLetsTheSoundLeaveBeforeThePlayerStops() = runTest {
        val rig = Rig(this)
        rig.session.pause()
        assertTrue(rig.exo.playWhenReady, "the player keeps playing while the sound leaves")
        assertTrue(rig.fades.pausePending)
        assertEquals(listOf(true), rig.published)
        advanceTimeBy(80L)
        assertTrue(rig.exo.volume in 0.01f..0.99f, "mid-fade, got ${rig.exo.volume}")
        advanceTimeBy(100L)
        runCurrent()
        assertFalse(rig.exo.playWhenReady)
        assertFalse(rig.fades.pausePending)
        assertEquals(false, rig.published.last())
        assertEquals(1f, rig.exo.volume, "full level again for the next start")
    }

    @Test
    fun aSecondPauseDuringTheFadeKeepsItAndPlayTurnsItBack() = runTest {
        val rig = Rig(this)
        rig.session.pause()
        advanceTimeBy(60L)
        rig.session.pause()
        assertTrue(rig.exo.playWhenReady, "a double PAUSE from a car does not cut the fade")
        rig.session.play()
        assertFalse(rig.fades.pausePending)
        assertTrue(rig.exo.volume in 0.01f..0.99f, "turns back from the gain reached, not from silence")
        advanceTimeBy(1_000L)
        runCurrent()
        assertTrue(rig.exo.playWhenReady, "the pause never lands")
        assertEquals(1f, rig.exo.volume)
    }

    @Test
    fun aRedundantPlayNeverDipsTheMusic() = runTest {
        val rig = Rig(this)
        rig.session.play()
        assertEquals(1f, rig.exo.volume)
        // Nor does it cut short a change on its way.
        rig.session.seekToNext()
        advanceTimeBy(75L)
        rig.session.play()
        assertTrue(rig.exo.volume < 1f)
        assertEquals(0, rig.exo.index)
        advanceTimeBy(100L)
        runCurrent()
        assertEquals(1, rig.exo.index)
    }

    @Test
    fun aRepeatedPlayDoesNotReachThePlayerInAPhoneCall() = runTest {
        val rig = Rig(this)
        rig.inCall = true
        rig.exo.calls.clear()
        rig.session.play()
        assertFalse("play" in rig.exo.calls)
        // Paused by hand, a Play is the listener's own wish.
        rig.exo.changePlayWhenReady(false)
        rig.session.play()
        assertTrue("play" in rig.exo.calls)
    }

    @Test
    fun aPausedRowResumesRisingAndAStartFromTheOpeningPlaysAtFull() = runTest {
        val rig = Rig(this)
        rig.exo.changePlayWhenReady(false)
        rig.session.play()
        assertEquals(0f, rig.exo.volume, "a resume starts from silence")
        advanceTimeBy(110L)
        assertTrue(rig.exo.volume in 0.01f..0.99f)
        advanceTimeBy(200L)
        assertEquals(1f, rig.exo.volume)

        rig.exo.changePlayWhenReady(false)
        rig.fromApp = true
        rig.session.setMediaItems(listOf(MediaItem.Builder().setMediaId("x").build()), 0, 0L)
        rig.exo.positionMs = 0L
        rig.session.play()
        assertEquals(1f, rig.exo.volume, "a new queue plays its opening as it is")
    }

    @Test
    fun outsideNextsWaitForTheSilenceAndTwoQuickOnesSkipTwoRows() = runTest {
        val rig = Rig(this)
        rig.session.seekToNext()
        runCurrent()
        assertEquals(0, rig.exo.index, "not before the sound has left")
        advanceTimeBy(100L)
        rig.session.seekToNextMediaItem()
        advanceTimeBy(60L)
        runCurrent()
        assertEquals(2, rig.exo.index)
        assertTrue(rig.exo.volume < 0.2f)
        advanceTimeBy(200L)
        assertEquals(1f, rig.exo.volume)
        assertEquals(emptyList(), rig.announced, "the history reads an outside Next from the seek")
    }

    @Test
    fun aPauseDuringAChangeRunsTheChangeFirst() = runTest {
        val rig = Rig(this)
        rig.session.seekToNext()
        advanceTimeBy(50L)
        rig.session.pause()
        assertEquals(1, rig.exo.index)
        assertTrue(rig.fades.pausePending)
        advanceTimeBy(200L)
        runCurrent()
        assertFalse(rig.exo.playWhenReady)
    }

    @Test
    fun pausedEveryCommandRunsAtOnce() = runTest {
        val rig = Rig(this)
        rig.exo.changePlayWhenReady(false)
        rig.session.seekToNext()
        rig.session.seekTo(5_000L)
        assertEquals(1, rig.exo.index)
        assertEquals(5_000L, rig.exo.positionMs)
        assertEquals(1f, rig.exo.volume)
    }

    @Test
    fun aNextWithNowhereToGoDoesNotDip() = runTest {
        val rig = Rig(this)
        rig.exo.index = 3
        rig.session.seekToNext()
        assertEquals(1f, rig.exo.volume)
        advanceTimeBy(500L)
        assertEquals(1f, rig.exo.volume)
        assertEquals(3, rig.exo.index)
    }

    @Test
    fun twoQuickPreviousPressesPastTheThresholdRestartThenGoBack() = runTest {
        val rig = Rig(this)
        rig.exo.index = 2
        rig.session.seekToPrevious()
        advanceTimeBy(50L)
        rig.session.seekToPrevious()
        advanceTimeBy(150L)
        runCurrent()
        assertEquals(1, rig.exo.index)
        assertEquals(0L, rig.exo.positionMs)
    }

    @Test
    fun theFirstPreviousDecidesAtThePress() = runTest {
        val rig = Rig(this)
        rig.exo.index = 2
        rig.exo.positionMs = 2_950L
        rig.session.seekToPrevious()
        // The playhead runs on while the sound leaves, past the 3 s threshold.
        rig.exo.positionMs = 3_100L
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(1, rig.exo.index, "still the row before, as pressed")
    }

    @Test
    fun nextThenPreviousComesBack() = runTest {
        val rig = Rig(this)
        rig.exo.index = 1
        rig.session.seekToNext()
        advanceTimeBy(40L)
        rig.session.seekToPrevious()
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(1, rig.exo.index)
    }

    @Test
    fun anAutomaticAdvanceDuringTheFadeTakesThePlaceOfTheNext() = runTest {
        val rig = Rig(this)
        rig.session.seekToNext()
        advanceTimeBy(100L)
        rig.exo.advanceByItself()
        advanceTimeBy(100L)
        runCurrent()
        assertEquals(1, rig.exo.index, "the listener already got the next track")
        advanceTimeBy(200L)
        assertEquals(1f, rig.exo.volume, "and the sound comes back")
    }

    @Test
    fun aPickFindsItsRowByIdAfterAnInsertAndIsDroppedWhenTheRowLeft() = runTest {
        val rig = Rig(this)
        rig.session.seekTo(2, 0L)
        rig.exo.ids.add(0, "new")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals("c", rig.exo.ids[rig.exo.index])

        rig.session.seekToDefaultPosition(0)
        rig.exo.ids.remove("new")
        val before = rig.exo.index
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(before, rig.exo.index)
    }

    @Test
    fun aQueueInstalledDuringAPendingPauseDoesNotStartByItself() = runTest {
        val rig = Rig(this)
        rig.session.pause()
        advanceTimeBy(40L)
        rig.session.setMediaItems(listOf(MediaItem.Builder().setMediaId("x").build()))
        assertFalse(rig.exo.playWhenReady)
        assertFalse(rig.fades.pausePending)
        assertEquals(1f, rig.exo.volume)
    }

    @Test
    fun theLoadedQueueStandInTouchesNothing() = runTest {
        val rig = Rig(this)
        rig.session.pause()
        rig.session.setMediaItems(listOf(KeepLoadedQueue))
        assertTrue(rig.fades.pausePending, "a voice request for the loaded queue keeps the pause")
    }

    @Test
    fun theAppsOwnCommandsNeverWaitButComeAfterWhatWasAsked() = runTest {
        val rig = Rig(this)
        rig.session.seekToNext()
        advanceTimeBy(50L)
        rig.fromApp = true
        rig.session.seekTo(2_000L)
        assertEquals(1, rig.exo.index, "the queued Next ran first")
        assertEquals(2_000L, rig.exo.positionMs)
        advanceTimeBy(200L)
        assertEquals(1f, rig.exo.volume, "and the sound came back")

        rig.session.pause()
        assertFalse(rig.exo.playWhenReady, "the app's plain pause lands at once")
    }

    @Test
    fun withoutACallerEverythingRunsAtOnce() = runTest {
        val rig = Rig(this)
        rig.noCaller = true
        rig.session.pause()
        assertFalse(rig.exo.playWhenReady)
        assertFalse(rig.fades.pausePending)
    }

    @Test
    fun theAppsOpsWaitForTheFadeAndTellTheHistoryAtTheChange() = runTest {
        val rig = Rig(this)
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        assertEquals(emptyList(), rig.announced)
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(listOf(StartCause.SKIP_NEXT to 1, StartCause.SKIP_NEXT to 2), rig.announced)

        rig.fades.pick(0, 0L, deferrable = true, mediaId = "a", appOp = true)
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(StartCause.USER_PICK to 0, rig.announced.last())
        assertEquals(0, rig.exo.index)
    }

    /** The tail wait is SMART's: it plans the row after the tail. */
    private fun smartTest(body: suspend TestScope.() -> Unit) = runTest {
        AndroidShuffleModeRegistry.set(ShuffleMode.SMART)
        try {
            body()
        } finally {
            AndroidShuffleModeRegistry.set(ShuffleMode.OFF)
        }
    }

    @Test
    fun outsideSmartANextAtTheTailWaitsForNothing() = runTest {
        val rig = Rig(this)
        rig.exo.index = 3
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        advanceTimeBy(200L)
        runCurrent()
        // Added to the queue by hand: not where the earlier Next was going.
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index)
    }

    @Test
    fun aQueueEditByTheListenerDropsTheNextWaitingAtTheTail() = smartTest {
        val rig = Rig(this)
        rig.exo.index = 3
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        advanceTimeBy(200L)
        runCurrent()
        rig.fades.dropNextAtTail()
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index)
    }

    @Test
    fun theAppsNextBehindAPickOfTheLastRowWaitsForThePlannedRow() = smartTest {
        val rig = Rig(this)
        rig.fades.pick(3, 0L, deferrable = true, mediaId = "d", appOp = true)
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index, "nothing after the picked row yet")
        assertEquals(StartCause.USER_PICK to 3, rig.announced.last())
        advanceTimeBy(500L)
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(4, rig.exo.index, "the Next lands on the row planned after the pick")
        assertEquals(StartCause.SKIP_NEXT to 4, rig.announced.last())
    }

    @Test
    fun aRowQueuedLongAfterANextAtTheTailIsNotSkippedTo() = smartTest {
        val rig = Rig(this)
        rig.exo.index = 3
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        advanceTimeBy(200L)
        runCurrent()
        // SMART had nothing; the listener queues a song by hand a minute later.
        advanceTimeBy(60_000L)
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index)
    }

    @Test
    fun twoQuickAppNextsAtTheTailWaitForThePlannedRow() = smartTest {
        val rig = Rig(this)
        rig.exo.index = 2
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index)
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(4, rig.exo.index)
    }

    @Test
    fun manyNextsAtTheTailSkipOneRowOnceSmartHasPlannedIt() = smartTest {
        val rig = Rig(this)
        rig.exo.index = 3
        repeat(4) { rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() } }
        rig.exo.append("e")
        rig.exo.append("f")
        rig.exo.append("g")
        advanceTimeBy(500L)
        runCurrent()
        assertEquals(4, rig.exo.index)
        assertEquals(listOf(StartCause.SKIP_NEXT to 4), rig.announced)
    }

    @Test
    fun aSongThatEndsDropsTheNextWaitingAtTheTail() = smartTest {
        // The app moves on from the end by itself once SMART has planned: one move, not a second one into the same row.
        val rig = Rig(this)
        rig.exo.index = 3
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        rig.exo.end()
        rig.exo.append("e")
        advanceTimeBy(500L)
        runCurrent()
        assertEquals(3, rig.exo.index)
        assertEquals(emptyList(), rig.announced)
    }

    @Test
    fun aPauseDropsTheNextWaitingAtTheTail() = smartTest {
        val rig = Rig(this)
        rig.exo.index = 3
        rig.fades.next(deferrable = true, appOp = true) { rig.exo.player.seekToNextMediaItem() }
        rig.session.pause()
        advanceTimeBy(200L)
        runCurrent()
        rig.exo.append("e")
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(3, rig.exo.index)
        assertFalse(rig.exo.playWhenReady)
    }

    @Test
    fun aSystemPauseDuringThePicksFadeKeepsThePickedRowPaused() = runTest {
        val rig = Rig(this)
        rig.fades.pick(2, 0L, deferrable = true, mediaId = "c", appOp = true)
        advanceTimeBy(60L)
        // Becoming noisy: ExoPlayer pauses itself, not through the session player.
        rig.exo.changePlayWhenReady(false)
        advanceTimeBy(200L)
        runCurrent()
        assertEquals(2, rig.exo.index, "the row is still picked")
        assertFalse(rig.exo.playWhenReady, "but the unplug's pause holds")
    }

    @Test
    fun theBaseVolumeScalesTheEnvelope() = runTest {
        val rig = Rig(this)
        rig.session.volume = 0.5f
        assertEquals(0.5f, rig.exo.volume)
        assertEquals(0.5f, rig.session.volume)
        rig.session.pause()
        advanceTimeBy(80L)
        assertTrue(rig.exo.volume < 0.5f)
        rig.session.play()
        advanceTimeBy(500L)
        assertEquals(0.5f, rig.exo.volume)
        rig.session.mute()
        assertEquals(0f, rig.exo.volume)
        rig.session.unmute()
        assertEquals(0.5f, rig.exo.volume)
    }
}
