/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.SharedPreferences
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.DetectedRoute
import java.lang.reflect.Proxy
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking

/**
 * The real controller, with the system replaced by what the test says it is: the output media plays through, the
 * outputs connected, and a clock for the looks that are asked for later.
 */
internal class AndroidEqualizerControllerTest {

    private val speaker = DetectedRoute(EqualizerOutputKind.SPEAKER, null)
    private val dac = DetectedRoute(EqualizerOutputKind.USB, "CX31993")
    private val buds = DetectedRoute(EqualizerOutputKind.BLUETOOTH, "WH-1000XM5")
    private val jack = DetectedRoute(EqualizerOutputKind.WIRED, null)

    private fun key(route: DetectedRoute) = EqualizerPreampRoutes.keyFor(route.kind, route.name)

    /** The system as one test sees it. [detected] is what it answers; it may lag behind where the music really plays. */
    private class Rig(start: DetectedRoute, stored: String? = null) {
        var detected: DetectedRoute = start
        var connected: List<DetectedRoute> = listOf(start)
        var looks = 0
        var nowMs = 0L
        private val later = mutableListOf<Pair<Long, () -> Unit>>()
        val preferences = MemoryPreferences().apply { if (stored != null) values["preamp_routes"] = stored }
        val controller = AndroidEqualizerController(
            preferences = preferences.value,
            detect = { looks++; detected },
            connected = { connected },
            migrateNativeCurve = { null },
            later = { delayMs, block -> later += (nowMs + delayMs) to block },
            editContext = EmptyCoroutineContext,
        )

        /** Lets [ms] pass, running what was asked for by then in its order. */
        fun advance(ms: Long) {
            val until = nowMs + ms
            while (true) {
                val next = later.filter { it.first <= until }.minByOrNull { it.first } ?: break
                later.remove(next)
                nowMs = maxOf(nowMs, next.first)
                next.second()
            }
            nowMs = until
        }

        /** The playback thread processes a buffer at the level it is given now. */
        fun play() = controller.meter.recordProcessed(controller.rendered.preamp, nowMs)

        fun set(millibels: Int) = runBlocking { controller.setPreamp(millibels, controller.state.value.outputRouteKey) }
    }

    /**
     * The level each output may play at, at the most, as the property test works it out for itself from what it
     * did: the levels it set by hand and the backups it restored, by the rules the listener is told. It never reads
     * a level back from the controller or its stored table, so a level the controller raised by mistake (a restore,
     * an eviction, a lookup under another key) is not raised here with it. The one thing taken from the controller
     * is where it says the music is ([meet]): an output takes a level of its own when the music first gets there.
     */
    private class SavedLevels(private val outputs: Map<String, DetectedRoute>) {
        /** Set by hand: by the listener here, or in a backup that was restored. */
        private val byHand = HashMap<String, Int>()

        /** Taken from other headphone outputs when the music first reached this one: its own from then on. */
        private val inherited = HashMap<String, Int>()

        /** What a USB DAC or wired headphones met for the first time start at: the lowest level set by hand for any of them. */
        private fun handedOn(key: String): Int {
            val headphones = setOf(EqualizerOutputKind.USB, EqualizerOutputKind.WIRED)
            if (outputs.getValue(key).kind !in headphones) return 0
            return minOf(0, byHand.filterKeys { outputs.getValue(it).kind in headphones }.values.minOrNull() ?: 0)
        }

        fun ceiling(key: String): Int = byHand[key] ?: inherited[key] ?: handedOn(key)

        fun set(key: String, millibels: Int) {
            byHand[key] = millibels
            inherited -= key
        }

        /** The music is on [key]: without a level of its own it keeps the attenuation it starts at. */
        fun meet(key: String) {
            if (key in byHand || key in inherited) return
            handedOn(key).takeIf { it < 0 }?.let { inherited[key] = it }
        }

        /** A backup: per output the lower level; an output only the backup knows comes in no louder than it would start here. */
        fun restore(backup: Map<String, Int>, inUse: String) {
            val startsHereAt = backup.keys.associateWith(::ceiling)
            for ((key, millibels) in backup) {
                val own = byHand[key]
                val kept = inherited[key]
                when {
                    own != null -> byHand[key] = minOf(own, millibels)
                    // The backup's level was set by hand: once it is the lower one it is the output's own.
                    kept != null -> if (millibels <= kept) set(key, millibels)
                    startsHereAt.getValue(key) < millibels -> inherited[key] = startsHereAt.getValue(key)
                    else -> byHand[key] = millibels
                }
            }
            // The output in use takes its level again at once.
            meet(inUse)
        }
    }

    private fun tableOf(vararg levels: Pair<DetectedRoute, Int>): String =
        EqualizerPreampRoutes.encode(levels.associate { (route, level) -> key(route) to level })

    @Test
    fun aLookThatStartedEarlierCannotPutAnOldOutputBack() {
        val rig = Rig(speaker, tableOf(dac to -1800))
        val slowLookStarted = CountDownLatch(1)
        lateinit var fastLook: Thread
        // 0: the speaker, at once (the start). 1: the look that is held up. 2: the DAC is plugged in.
        val phase = AtomicInteger(0)
        val controller = AndroidEqualizerController(
            preferences = rig.preferences.value,
            detect = {
                when {
                    phase.get() == 0 -> speaker
                    phase.compareAndSet(1, 2) -> {
                        // This look reads the speaker, then is held up while the other thread finds the DAC. With
                        // the read inside the lock the other thread cannot get in: wait until it stands at the
                        // lock, or (were the read outside the lock) until it has long finished.
                        slowLookStarted.countDown()
                        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2)
                        while (fastLook.state != Thread.State.BLOCKED && System.nanoTime() < deadline) Thread.sleep(1)
                        speaker
                    }
                    else -> dac
                }
            },
            connected = { emptyList() },
            migrateNativeCurve = { null },
            later = { _, _ -> },
            editContext = EmptyCoroutineContext,
        )
        assertEquals(key(speaker), controller.routeKey)
        fastLook = thread(start = false) {
            slowLookStarted.await()
            controller.refreshOutputRouteFromAudioThread()
        }
        fastLook.start()
        phase.set(1)
        controller.refreshOutputRoute()
        fastLook.join(5_000)
        assertFalse(fastLook.isAlive, "the other look came to an end")
        assertEquals(key(dac), controller.routeKey, "the newer look decides")
        assertEquals(-1800, controller.rendered.preamp, "and the DAC plays at its own level")
    }

    @Test
    fun aLevelLoweredByHandWhilePlayingIsGuardedForBufferedAudio() {
        val rig = Rig(dac)
        rig.play()
        rig.set(-1200)
        assertEquals(LevelDropEvent(0, -1200, byHand = true), rig.controller.levelDrops.take(), "what is buffered was processed at 0 dB")
        rig.play()
        rig.set(-600)
        assertNull(rig.controller.levelDrops.take(), "a raise leaves nothing buffered that is too loud")
        rig.set(-2000)
        assertEquals(
            LevelDropEvent(0, -2000, byHand = true),
            rig.controller.levelDrops.take(),
            "the 0 dB audio of a moment ago may still be buffered",
        )
    }

    @Test
    fun dropsAreFoldedTogetherAndNeverLost() {
        val drops = LevelDropMailbox()
        val before = drops.signal.value
        // Nobody listens yet, and more arrive than any buffer would hold.
        drops.post(LevelDropEvent(-600, -1800))
        repeat(50) { drops.post(LevelDropEvent(-1800, -2000)) }
        drops.post(LevelDropEvent(0, -1200))
        assertTrue(drops.signal.value != before, "a collector that starts now is told at once")
        assertEquals(LevelDropEvent(0, -2000), drops.take(), "the loudest audio buffered, the quietest level wanted")
        assertNull(drops.take())
        val seen = drops.signal.value
        drops.post(LevelDropEvent(0, -300))
        assertTrue(drops.signal.value != seen)
        assertEquals(LevelDropEvent(0, -300), drops.take())
        // A drag of the level is a row of drops by hand; one drop of another kind among them makes the whole no longer one.
        repeat(10) { drops.post(LevelDropEvent(0, -50 * (it + 1), byHand = true)) }
        assertEquals(LevelDropEvent(0, -500, byHand = true), drops.take())
        drops.post(LevelDropEvent(0, -100, byHand = true))
        drops.post(LevelDropEvent(-100, -1800))
        drops.post(LevelDropEvent(-1800, -1900, byHand = true))
        assertEquals(LevelDropEvent(0, -1900, byHand = false), drops.take())
    }

    @Test
    fun theRouteIsLookedAtEveryFiftyMillisecondsForThreeSecondsAfterANotice() {
        val rig = Rig(speaker, tableOf(dac to -1800))
        rig.looks = 0
        rig.controller.routeMayHaveChanged()
        assertEquals(1, rig.looks, "at once")
        rig.advance(49)
        assertEquals(1, rig.looks)
        rig.advance(1)
        assertEquals(2, rig.looks)
        // The system names the new output only after two and a half seconds.
        rig.advance(2_400)
        assertEquals(key(speaker), rig.controller.routeKey)
        rig.detected = dac
        rig.advance(50)
        assertEquals(key(dac), rig.controller.routeKey, "a route that settles late is still found")
        assertEquals(-1800, rig.controller.rendered.preamp)
        rig.advance(10_000)
        assertEquals(61, rig.looks, "then the looking stops")
        // A second notice starts the looking over instead of doubling it.
        rig.looks = 0
        rig.controller.routeMayHaveChanged()
        rig.advance(1_000)
        rig.controller.routeMayHaveChanged()
        rig.advance(10_000)
        assertEquals(1 + 20 + 1 + 60, rig.looks)
    }

    @Test
    fun anOutputPickedInTheAppHoldsTheQuietestConnectedLevelUntilTheRouteIsKnown() {
        val rig = Rig(buds, tableOf(dac to -1800))
        rig.connected = listOf(speaker, buds, dac)
        rig.play()
        rig.controller.outputChangeRequested()
        assertEquals(0, rig.controller.settings.preamp, "the page still shows the headset's own level")
        assertEquals(-1800, rig.controller.rendered.preamp, "but nothing is rendered above the DAC's")
        assertEquals(LevelDropEvent(0, -1800), rig.controller.levelDrops.take(), "and what is buffered is guarded")
        // The music is on the DAC long before the system says so.
        rig.advance(2_000)
        rig.play()
        assertEquals(key(buds), rig.controller.routeKey)
        assertEquals(-1800, rig.controller.rendered.preamp, "held while the route is not known")
        rig.detected = dac
        rig.advance(50)
        assertEquals(key(dac), rig.controller.routeKey)
        assertEquals(-1800, rig.controller.rendered.preamp)
        rig.advance(5_000)
        assertEquals(-1800, rig.controller.rendered.preamp, "the DAC's own level once the hold is over")
        assertEquals(-1800, rig.controller.state.value.preampMillibels)
    }

    @Test
    fun aPickThatChangesNothingGivesTheLevelBackWhenTheLookingEnds() {
        val rig = Rig(buds, tableOf(dac to -1800))
        rig.connected = listOf(speaker, buds, dac)
        rig.controller.outputChangeRequested()
        rig.advance(2_950)
        assertEquals(-1800, rig.controller.rendered.preamp)
        rig.advance(50)
        assertEquals(0, rig.controller.rendered.preamp, "three seconds on the system still names the headset: it is the output")
        // A later notice of any kind does not bring the hold back.
        rig.controller.routeMayHaveChanged()
        assertEquals(0, rig.controller.rendered.preamp)
    }

    @Test
    fun anOutputThatJustConnectedHoldsItsLevelBeforeTheSystemNamesIt() {
        val rig = Rig(speaker, tableOf(jack to -2400))
        rig.play()
        // The same sensitive pair on a DAC never met: it would start at the level set by hand for the jack.
        rig.controller.outputsAdded(listOf(dac))
        assertEquals(key(speaker), rig.controller.routeKey, "the system still says speaker")
        assertEquals(-2400, rig.controller.rendered.preamp)
        assertEquals(LevelDropEvent(0, -2400), rig.controller.levelDrops.take())
        rig.detected = dac
        rig.advance(50)
        assertEquals(-2400, rig.controller.settings.preamp)
        // A louder output connecting holds nothing.
        val loud = Rig(dac, tableOf(dac to -1800))
        loud.controller.outputsAdded(listOf(buds))
        assertEquals(-1800, loud.controller.rendered.preamp)
        assertNull(loud.controller.levelDrops.take())
    }

    @Test
    fun withoutAnyNoticeARouteThatChangedIsFoundWhileMusicPlays() {
        val rig = Rig(buds, tableOf(dac to -1800))
        rig.play()
        rig.detected = dac
        var now = 1_000_000_000L
        rig.controller.recheckWhilePlaying(now)
        rig.advance(0)
        assertEquals(key(dac), rig.controller.routeKey)
        assertEquals(-1800, rig.controller.rendered.preamp)
        assertEquals(LevelDropEvent(0, -1800), rig.controller.levelDrops.take())
        // Asked for every buffer, it looks twice a second, not every time.
        rig.looks = 0
        repeat(100) {
            now += 10_000_000L
            rig.controller.recheckWhilePlaying(now)
        }
        rig.advance(0)
        assertEquals(2, rig.looks)
    }

    @Test
    fun aSavedCurveIsAppliedWholeStoredAndKeepsTheOutputLevel() {
        val rig = Rig(dac, tableOf(dac to -600))
        val curve = listOf(300, 200, 100, 0, -100, -200, 0, 100, 2000, -2000)
        runBlocking { rig.controller.applyCurve(curve, bassBoostStrength = 400) }
        val state = rig.controller.state.value
        assertTrue(state.enabled, "a saved preset is heard at once")
        assertNull(state.activePreset, "a saved curve is no built-in preset")
        assertEquals(listOf(300, 200, 100, 0, -100, -200, 0, 100, 1500, -1500), state.bands.map { it.levelMillibels })
        assertEquals(400, state.bassBoostStrength)
        assertEquals(-600, state.preampMillibels, "the output level is not part of a preset")
        assertEquals(state.bands.map { it.levelMillibels }, rig.controller.rendered.levels, "the audio gets the whole curve in one edit")
        val reread = AndroidEqualizerController(
            preferences = rig.preferences.value,
            detect = { dac },
            connected = { listOf(dac) },
            migrateNativeCurve = { null },
            later = { _, _ -> },
            editContext = EmptyCoroutineContext,
        )
        assertEquals(state.bands, reread.state.value.bands, "the curve is stored")
        assertEquals(400, reread.state.value.bassBoostStrength)
    }

    @Test
    fun aRestoredBackupLowersTheOutputInUseAtOnceAndNeverRaisesIt() {
        val rig = Rig(dac, tableOf(dac to -600))
        rig.play()
        val backup = EqualizerPreampRoutes.encodePortable(mapOf(key(dac) to -1800, key(buds) to -900))
        runBlocking { rig.controller.restoreOutputLevels(backup) }
        assertEquals(-1800, rig.controller.rendered.preamp)
        assertEquals(-1800, rig.controller.state.value.preampMillibels)
        assertEquals(LevelDropEvent(-600, -1800), rig.controller.levelDrops.take())
        runBlocking { rig.controller.restoreOutputLevels(EqualizerPreampRoutes.encodePortable(mapOf(key(dac) to 0))) }
        assertEquals(-1800, rig.controller.rendered.preamp, "a backup with a louder level changes nothing")
        assertEquals(
            mapOf(key(dac) to -1800, key(buds) to -900),
            EqualizerPreampRoutes.decodePortable(assertNotNull(rig.controller.exportOutputLevels())),
        )
    }

    @Test
    fun aStoredTableThatCannotBeReadNeverPlaysADacAtFullLevel() {
        val rig = Rig(dac, "v2|whatever|-1500|future")
        assertEquals(-1500, rig.controller.rendered.preamp, "the lowest level the damaged table shows")
        val nothing = Rig(dac, "not a table at all")
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, nothing.controller.rendered.preamp)
        assertEquals(0, Rig(speaker, "not a table at all").controller.rendered.preamp)
    }

    /**
     * The property the output level exists for, over many random sequences of outputs connecting, being picked,
     * going away, levels set by hand, backups restored and music playing: no audio reaches an output above the
     * level saved for that output.
     *
     * The music moves first and the system names the new output only some looks later, as on a phone. Whenever the
     * move was announced (an output connected, or picked in the app) nothing may be rendered above the new
     * output's level from that moment on; without an announcement, from the first look after the system knows
     * (music playing, that look comes within half a second). Audio processed louder and still in the output's
     * buffer must be covered by a guard: a drop posted after it was processed, from at least its level down to at
     * most the saved one.
     *
     * "Saved" is what the test itself knows it saved ([SavedLevels]), not what the controller's table says.
     */
    @Test
    fun noAudioReachesAnOutputAboveTheLevelSavedForIt() {
        val bigAmp = DetectedRoute(EqualizerOutputKind.USB, "Big Amp")
        val dock = DetectedRoute(EqualizerOutputKind.OTHER, "Dock")
        val outputs = listOf(speaker, dac, buds, jack, bigAmp, dock)
        class Processed(val order: Int, val atMs: Long, val level: Int)
        class Drop(val order: Int, val from: Int, val to: Int)
        repeat(300) { seed ->
            val random = Random(seed)
            val rig = Rig(speaker)
            var live = speaker
            /** Looks left until the system's answer catches up with [live]; -1 when it has. */
            var lag = -1
            /** Whether the move under way was announced to the controller before it happened. */
            var announced = true
            var order = 0
            val buffered = mutableListOf<Processed>()
            val drops = mutableListOf<Drop>()
            val levels = SavedLevels(outputs.associateBy(::key))
            var metKey = rig.controller.routeKey
            levels.meet(metKey)

            fun check(step: String) {
                rig.controller.levelDrops.take()?.let { drops += Drop(order++, it.fromMillibels, it.toMillibels) }
                if (rig.controller.routeKey != metKey) {
                    metKey = rig.controller.routeKey
                    levels.meet(metKey)
                }
                val known = lag < 0 && rig.controller.routeKey == key(live)
                if (!known && !announced) return
                val saved = levels.ceiling(key(live))
                val rendered = rig.controller.rendered.preamp
                assertTrue(rendered <= saved, "seed $seed, $step: $rendered mB rendered on ${key(live)}, saved $saved mB")
                // Media3's largest output buffer holds three quarters of a second.
                for (audio in buffered) {
                    if (rig.nowMs - audio.atMs > 750L || audio.level <= saved) continue
                    assertTrue(
                        drops.any { it.order > audio.order && it.from >= audio.level && it.to <= saved },
                        "seed $seed, $step: ${audio.level} mB still buffered on ${key(live)} (saved $saved mB) and no guard for it",
                    )
                }
            }

            fun moveTo(next: DetectedRoute, announce: Boolean) {
                if (next == live) return
                if (announce) {
                    if (next in rig.connected) rig.controller.outputChangeRequested() else rig.controller.outputsAdded(listOf(next))
                }
                if (next !in rig.connected) rig.connected = rig.connected + next
                live = next
                announced = announce
                // The system answers within two seconds, inside the three the route is looked at after a notice.
                lag = random.nextInt(0, 40)
                if (lag == 0) {
                    rig.detected = live
                    lag = -1
                }
            }

            repeat(60) { step ->
                when (random.nextInt(8)) {
                    0 -> moveTo(outputs[random.nextInt(outputs.size)], announce = true)
                    1 -> moveTo(outputs[random.nextInt(outputs.size)], announce = false)
                    2 -> if (live != speaker) {
                        // Unplugged: the music falls back to the speaker, and the system says only that something changed.
                        rig.connected = rig.connected - live
                        live = speaker
                        announced = false
                        lag = random.nextInt(1, 40)
                        rig.controller.routeMayHaveChanged()
                    }
                    3 -> if (lag < 0 && rig.controller.routeKey == key(live)) {
                        val level = -100 * random.nextInt(0, 31)
                        rig.set(level)
                        levels.set(key(live), level)
                    }
                    4 -> {
                        val backup = outputs.filter { random.nextBoolean() }.associate { key(it) to -100 * random.nextInt(0, 31) }
                        runBlocking { rig.controller.restoreOutputLevels(EqualizerPreampRoutes.encodePortable(backup)) }
                        levels.restore(backup, inUse = metKey)
                    }
                    5 -> {
                        // A new queue or a seek: the output was emptied, nothing old is left in it.
                        rig.controller.meter.forgetProcessed()
                        buffered.clear()
                    }
                    else -> Unit
                }
                check("step $step, after the event")
                // Time passes one look at a time; the music plays throughout.
                repeat(random.nextInt(1, 8)) {
                    if (lag > 0 && --lag == 0) {
                        rig.detected = live
                        lag = -1
                    }
                    rig.advance(50)
                    check("step $step, after a look")
                    // As the sink does for every buffer: process it, and ask for a look now and then.
                    rig.controller.recheckWhilePlaying(rig.nowMs * 1_000_000L)
                    rig.advance(0)
                    val level = rig.controller.rendered.preamp
                    rig.controller.meter.recordProcessed(level, rig.nowMs)
                    buffered += Processed(order++, rig.nowMs, level)
                    check("step $step, after a buffer")
                }
            }
        }
    }
}

/** Implements only the preferences operations the equalizer's store uses; no Android runtime needed. */
internal class MemoryPreferences {
    val values = mutableMapOf<String, Any>()
    val value = Proxy.newProxyInstance(
        SharedPreferences::class.java.classLoader,
        arrayOf(SharedPreferences::class.java),
    ) { _, method, args ->
        when (method.name) {
            "contains" -> values.containsKey(args!![0])
            "getInt", "getBoolean", "getString" -> values[args!![0]] ?: args[1]
            "edit" -> editor()
            else -> error("Unexpected preferences call: ${method.name}")
        }
    } as SharedPreferences

    private fun editor(): SharedPreferences.Editor {
        val pending = mutableMapOf<String, Any?>()
        return Proxy.newProxyInstance(
            SharedPreferences.Editor::class.java.classLoader,
            arrayOf(SharedPreferences.Editor::class.java),
        ) { proxy, method, args ->
            when (method.name) {
                "putInt", "putBoolean", "putString" -> { pending[args!![0] as String] = args[1]; proxy }
                "apply" -> {
                    pending.forEach { (k, v) -> if (v == null) values.remove(k) else values[k] = v }
                    null
                }
                else -> error("Unexpected editor call: ${method.name}")
            }
        } as SharedPreferences.Editor
    }
}
