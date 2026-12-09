/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.content.SharedPreferences
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaRoute2Info
import android.media.MediaRouter
import android.media.MediaRouter2
import android.media.RouteDiscoveryPreference
import android.media.audiofx.Equalizer
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.CoroutineContext
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.roundToInt

/**
 * Audio already handed to Android was processed at [fromMillibels]; the output now wants [toMillibels]. The service
 * lowers the player volume by the difference until that audio has played out. [byHand]: the listener lowered the
 * level of the output in use, and nothing else did (no other output, no hold for one, no restored backup).
 */
internal data class LevelDropEvent(val fromMillibels: Int, val toMillibels: Int, val byHand: Boolean = false)

/**
 * Level drops on their way to the service. None is ever lost: one posted while another still waits is folded into
 * it (the loudest audio buffered, the quietest level wanted, by hand only when both were), and one posted while nobody
 * listens waits for the next listener. Posted from the main and the playback thread; taken on the main thread.
 */
internal class LevelDropMailbox {
    private val pending = AtomicReference<LevelDropEvent?>(null)
    private val posts = MutableStateFlow(0L)

    /** Changes with every post. A collector that takes on each value, the first included, misses nothing. */
    val signal: StateFlow<Long> = posts.asStateFlow()

    fun post(event: LevelDropEvent) {
        pending.accumulateAndGet(event) { waiting, posted ->
            if (waiting == null || posted == null) posted ?: waiting else LevelDropEvent(
                maxOf(waiting.fromMillibels, posted.fromMillibels),
                minOf(waiting.toMillibels, posted.toMillibels),
                waiting.byHand && posted.byHand,
            )
        }
        posts.update { it + 1 }
    }

    fun take(): LevelDropEvent? = pending.getAndSet(null)
}

/**
 * The service and UI share one app-owned curve and route-keyed pre-amp table, including when
 * playback starts without an Activity or while the screen is off. Playback consumes immutable
 * snapshots on its audio thread. Native effects are only queried once to migrate old
 * device-specific curves; they are never attached to the player's audio session.
 *
 * Everything the system is asked comes in through the constructor, so the whole of the level's logic runs in a
 * host test: [detect] names the output media plays through now, [connected] every output it could move to,
 * [later] runs a block on the main thread after a delay, and edits run in [editContext].
 */
internal class AndroidEqualizerController internal constructor(
    preferences: SharedPreferences,
    private val detect: () -> DetectedRoute,
    private val connected: () -> List<DetectedRoute>,
    migrateNativeCurve: () -> List<Int>?,
    private val later: (delayMs: Long, block: () -> Unit) -> Unit,
    private val editContext: CoroutineContext = Dispatchers.Main.immediate,
) : EqualizerController {
    private val store = AndroidEqualizerSettingsStore(preferences, migrateNativeCurve)
    private val lock = Any()

    private var currentRoute: DetectedRoute = detect()
    @Volatile private var currentRouteKey: String = EqualizerPreampRoutes.keyFor(currentRoute.kind, currentRoute.name)
    internal val routeKey: String get() = currentRouteKey

    /** The curve and the level of the output in use, as the listener set them and as the pages show them. */
    @Volatile internal var settings: SoftwareEqualizerSettings = store.restore(currentRoute.kind, currentRouteKey)
        private set

    /**
     * The level of a quieter output the music may be moving to (one just connected, or any of those connected when
     * the listener picks another output in the app), or [NO_HOLD]. Until the re-checks that follow such a notice
     * are over, nothing is rendered above it: the system often says where media plays only after it plays there,
     * and the moment in between must be too quiet, never too loud. Guarded by [lock].
     */
    private var routeHold = NO_HOLD

    /** What the audio thread renders: [settings], at no more than [routeHold]. */
    @Volatile internal var rendered: SoftwareEqualizerSettings = settings
        private set

    /**
     * A new output or a manual drop took a lower level than the newest processed audio carries.
     * Audio already handed to Android plays through at the old level; the service lowers the player volume by the
     * difference until that audio has played out.
     */
    internal val levelDrops = LevelDropMailbox()
    private val mutableState = MutableStateFlow(settings.asState(currentRoute.kind, currentRoute.name, currentRouteKey))
    override val state: StateFlow<EqualizerState> = mutableState.asStateFlow()
    internal val meter = EqualizerMeter()
    override val processing: Flow<EqualizerProcessingState> = flow {
        while (currentCoroutineContext().isActive) {
            emit(meter.snapshot())
            delay(100)
        }
    }.distinctUntilChanged()

    private val recheckGeneration = AtomicInteger()

    /** Playback thread only: when [recheckWhilePlaying] last asked for a look. */
    private var lastPlayingRecheckNanos = Long.MIN_VALUE

    /** [settings] replaced, on every surface that reads them. Under [lock]. */
    private fun publish(updated: SoftwareEqualizerSettings) {
        settings = updated
        rendered = if (routeHold != NO_HOLD && routeHold < updated.preamp) updated.copy(preamp = routeHold) else updated
        mutableState.value = updated.asState(currentRoute.kind, currentRoute.name, currentRouteKey)
    }

    /**
     * Something says the output may have changed. The system's notice can come before its own answer changes, by
     * milliseconds or, for a Bluetooth device handing over to a wired one, by much longer: look now, then every
     * [ROUTE_RECHECK_INTERVAL_MS] for [ROUTE_RECHECK_WINDOW_MS]. A newer notice starts the looking over.
     */
    internal fun routeMayHaveChanged() {
        refreshOutputRoute()
        val generation = recheckGeneration.incrementAndGet()
        scheduleRecheck(generation, (ROUTE_RECHECK_WINDOW_MS / ROUTE_RECHECK_INTERVAL_MS).toInt())
    }

    private fun scheduleRecheck(generation: Int, left: Int) {
        later(ROUTE_RECHECK_INTERVAL_MS) {
            if (generation == recheckGeneration.get()) {
                // The last look of the window ends a hold: by now the output is the one the system names.
                refreshOutputRoute(settled = left <= 1)
                if (left > 1) scheduleRecheck(generation, left - 1)
            }
        }
    }

    /** Outputs that connected just now: the music may be about to move to one of them. */
    internal fun outputsAdded(added: List<DetectedRoute>) {
        holdFor(added)
        routeMayHaveChanged()
    }

    /** The listener picks another output in the app: the music is about to move to one of those connected. */
    override fun outputChangeRequested() {
        holdFor(runCatching(connected).getOrDefault(emptyList()))
        routeMayHaveChanged()
    }

    /**
     * Holds the level at the quietest of [candidates] while the route settles, and guards what is buffered against
     * it at once. On Android 13+ the notice that a device was added often arrives a few milliseconds before the
     * system's own answer switches away from the speaker; an output picked in the app can take seconds.
     */
    private fun holdFor(candidates: List<DetectedRoute>) {
        synchronized(lock) {
            val quietest = candidates.filter { it.kind != null }.minOfOrNull { route ->
                store.preamps.levelFor(route.kind, EqualizerPreampRoutes.keyFor(route.kind, route.name))
            } ?: return
            val buffered = meter.bufferedPreamp()
            // Also when the level in use is lower still: the looks that follow may first find another, louder
            // output (one that changed without notice), and the hold must cap that one too.
            routeHold = if (routeHold == NO_HOLD) quietest else minOf(routeHold, quietest)
            publish(settings)
            val carried = carriedSince(buffered)
            if (levelDrop(carried, quietest)) levelDrops.post(LevelDropEvent(carried, quietest))
        }
    }

    /**
     * What the buffered audio carries, for a guard: [before], read ahead of publishing a lower level, and what the
     * meter says once it is published, whichever is louder. A block the audio thread began in between, with the old
     * settings, is in the second reading; it may be longer than the one the first reading looked ahead for.
     */
    private fun carriedSince(before: Int): Int = maxOf(before, meter.bufferedPreamp())

    /**
     * Linear level before the listener's own unconsumed raise on [currentRouteKey], or 0.0 when none.
     * Cleared on any route change, downward edit, or once [EqualizerAudioProcessor] takes it into a core.
     */
    @Volatile private var pendingRaiseFromLevel: Double = 0.0
    @Volatile private var routeEpochCounter: Long = 0L

    internal val routeEpoch: Long get() = routeEpochCounter

    /** Whether the listener's last edit on the output in use is an unconsumed raise. */
    internal fun raisedOnCurrentRoute(): Boolean = pendingRaiseFromLevel > 0.0

    /** Takes the linear start level of an unconsumed raise on the current route (including when stopped), or null. */
    internal fun takePendingRaiseLevel(): Double? {
        // Called for every buffer on the playback thread: skip the lock while no raise waits (almost always).
        if (pendingRaiseFromLevel <= 0.0) return null
        return synchronized(lock) { pendingRaiseFromLevel.takeIf { it > 0.0 }?.also { pendingRaiseFromLevel = 0.0 } }
    }

    // A page that asks is usually one the listener just changed the output on: keep looking, as after any notice.
    override fun refreshRoute() = routeMayHaveChanged()
    internal fun refreshOutputRouteFromAudioThread() = refreshOutputRoute()

    /**
     * Playback thread, for every buffer the output is offered: asks for a look at the route twice a second while
     * music plays, and about once a second while paused (when Media3 offers the waiting buffer again). No notice is
     * trusted to arrive: without one, a route that changed is still found before long, and one that changed a
     * second or more before Play is known by then.
     */
    internal fun recheckWhilePlaying(nowNanos: Long = System.nanoTime()) {
        if (lastPlayingRecheckNanos != Long.MIN_VALUE && nowNanos - lastPlayingRecheckNanos < PLAYING_RECHECK_NANOS) return
        lastPlayingRecheckNanos = nowNanos
        later(0L) { refreshOutputRoute() }
    }

    /**
     * Reads the output and moves to its level. The read happens inside the lock: the main thread and the playback
     * thread both look, and a look that started earlier must not finish later and put an output back that the
     * music has already left. [settled] ends a hold.
     */
    internal fun refreshOutputRoute(settled: Boolean = false) {
        synchronized(lock) {
            val detected = detect()
            // What the buffered audio carries, read BEFORE the new level is published: the audio thread may pick the
            // new level up at once, and a later read would see it and skip the guard the buffer still needs.
            val buffered = meter.bufferedPreamp()
            val switch = switchRoute(currentRouteKey, detected, buffered, store.preamps::enter)
            val holdEnds = settled && routeHold != NO_HOLD
            if (holdEnds) routeHold = NO_HOLD
            if (switch == null) {
                // Same device; its name's spelling may still have changed.
                val renamed = detected.kind != null && detected != currentRoute
                if (renamed) currentRoute = detected
                if (renamed || holdEnds) publish(settings)
                return
            }
            currentRoute = detected
            currentRouteKey = switch.key
            pendingRaiseFromLevel = 0.0
            routeEpochCounter++
            publish(settings.copy(preamp = switch.preamp).sanitized())
            val carried = carriedSince(buffered)
            if (levelDrop(carried, switch.preamp)) levelDrops.post(LevelDropEvent(carried, switch.preamp))
        }
    }

    private suspend fun edit(
        replaceCurve: Boolean = false,
        change: (SoftwareEqualizerSettings) -> SoftwareEqualizerSettings,
    ) =
        withContext(editContext) {
            synchronized(lock) {
                val updated = change(settings).sanitized()
                if (updated != settings || (replaceCurve && store.migrationPending)) {
                    store.persist(updated, replaceCurve)
                    publish(updated)
                }
            }
        }

    override suspend fun setEnabled(enabled: Boolean) { edit { it.copy(enabled = enabled) } }
    override suspend fun setBandLevel(bandIndex: Int, levelMillibels: Int) {
        if (bandIndex !in SoftwareEqualizerSettings.FREQUENCIES.indices) return
        edit(replaceCurve = true) { old -> old.copy(levels = old.levels.mapIndexed { index, level ->
            if (index == bandIndex) levelMillibels else level
        }, preset = null) }
    }
    override suspend fun applyPreset(presetIndex: Int) {
        if (presetIndex in SoftwareEqualizerSettings.PRESETS.indices) edit(replaceCurve = true) { it.withPreset(presetIndex) }
    }
    override suspend fun setBassBoost(strength: Int) { edit { it.copy(bass = strength, preset = null) } }
    override suspend fun applyCurve(levelsMillibels: List<Int>, bassBoostStrength: Int) {
        edit(replaceCurve = true) { it.withCurve(levelsMillibels, bassBoostStrength) }
    }
    override suspend fun setPreamp(levelMillibels: Int, routeKey: String?) {
        withContext(editContext) {
            synchronized(lock) {
                if (routeKey != null && routeKey != currentRouteKey) return@withContext
                val buffered = meter.bufferedPreamp()
                val clamped = store.preamps.set(currentRouteKey, levelMillibels)
                val updated = settings.copy(preamp = clamped).sanitized()
                if (updated != settings || mutableState.value.preampMillibels != clamped) {
                    val lowered = clamped < settings.preamp
                    when {
                        clamped > settings.preamp && pendingRaiseFromLevel <= 0.0 -> {
                            pendingRaiseFromLevel = if (settings.preamp == 0) 1.0 else 10.0.pow(settings.preamp / 2000.0)
                        }
                        lowered && pendingRaiseFromLevel > 0.0 -> {
                            val newGain = if (clamped == 0) 1.0 else 10.0.pow(clamped / 2000.0)
                            if (newGain <= pendingRaiseFromLevel * 1.0000001) pendingRaiseFromLevel = 0.0
                        }
                    }
                    publish(updated)
                    // Playing or paused: what is buffered was processed at the louder level either way.
                    val level = rendered.preamp
                    val carried = carriedSince(buffered)
                    if (lowered && levelDrop(carried, level)) levelDrops.post(LevelDropEvent(carried, level, byHand = true))
                }
            }
        }
    }

    override fun exportOutputLevels(): String? = synchronized(lock) { store.preamps.exportHandSet() }

    override suspend fun restoreOutputLevels(encoded: String) {
        withContext(editContext) {
            synchronized(lock) {
                val buffered = meter.bufferedPreamp()
                val before = rendered.preamp
                store.preamps.mergeLowest(encoded)
                // The output a hold stands in for is not known by name: no restored level may undercut the hold.
                if (routeHold != NO_HOLD) {
                    routeHold = minOf(routeHold, EqualizerPreampRoutes.decodePortable(encoded).values.minOrNull() ?: 0)
                }
                // A restore only ever lowers: the output in use takes a lower level at once, as a drop by hand does.
                val level = minOf(settings.preamp, store.preamps.enter(currentRoute.kind, currentRouteKey))
                if (level < settings.preamp) pendingRaiseFromLevel = 0.0
                publish(settings.copy(preamp = level).sanitized())
                val now = rendered.preamp
                val carried = carriedSince(buffered)
                if (now < before && levelDrop(carried, now)) levelDrops.post(LevelDropEvent(carried, now))
            }
        }
    }
    override suspend fun reset() {
        edit(replaceCurve = true) { SoftwareEqualizerSettings(enabled = it.enabled, preset = 0, preamp = it.preamp) }
    }

    internal data class DetectedRoute(val kind: EqualizerOutputKind?, val name: String?)

    companion object {
        @Volatile private var instance: AndroidEqualizerController? = null
        fun get(context: Context): AndroidEqualizerController = instance ?: synchronized(this) {
            instance ?: create(context.applicationContext).also { instance = it }
        }

        private fun create(appContext: Context): AndroidEqualizerController {
            val preferences = appContext.getSharedPreferences("equalizer", Context.MODE_PRIVATE)
            val outputs = SystemOutputs(appContext)
            val handler = Handler(Looper.getMainLooper())
            val controller = AndroidEqualizerController(
                preferences = preferences,
                detect = outputs::detect,
                connected = outputs::connected,
                migrateNativeCurve = { migrateNativeCurve(appContext, preferences) },
                later = { delayMs, block -> handler.postDelayed(block, delayMs) },
            )
            outputs.register(handler, onChange = controller::routeMayHaveChanged, onAdded = controller::outputsAdded)
            return controller
        }

        /** No hold: levels are at most 0 mB. */
        private const val NO_HOLD = 1
        private const val ROUTE_RECHECK_INTERVAL_MS = 50L
        private const val ROUTE_RECHECK_WINDOW_MS = 3_000L
        private const val PLAYING_RECHECK_NANOS = 500_000_000L

        private val MEDIA_ATTRIBUTES: AudioAttributes by lazy {
            AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
        }

        /** One output as the system lists it: its type constant and product name. */
        internal data class OutputDevice(val type: Int, val productName: String?, val id: Int = 0)

        // Plain constants (a type a device's Android does not know never appears), so the choice is host-testable.
        private val BLUETOOTH_TYPES: Set<Int> = setOf(
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_HEARING_AID,
            AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER, AudioDeviceInfo.TYPE_BLE_BROADCAST,
        )

        /** Bluetooth LE and hearing-aid sinks that legacy MediaRouter does not report as DEVICE_TYPE_BLUETOOTH. */
        private val LE_BLUETOOTH_TYPES: Set<Int> = setOf(
            AudioDeviceInfo.TYPE_HEARING_AID, AudioDeviceInfo.TYPE_BLE_HEADSET,
            AudioDeviceInfo.TYPE_BLE_SPEAKER, AudioDeviceInfo.TYPE_BLE_BROADCAST,
        )

        /** Headphone DACs. */
        private val USB_TYPES: Set<Int> = setOf(AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET)

        /** Headphones on a jack. */
        private val WIRED_TYPES: Set<Int> = setOf(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET)

        /** Wired outputs in the order Android's audio policy routes media to them (AOSP engine, media strategy). */
        private val WIRED_MEDIA_ORDER: List<Int> = listOf(
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_LINE_ANALOG, AudioDeviceInfo.TYPE_LINE_DIGITAL,
            AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_ACCESSORY,
            AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_DOCK, AudioDeviceInfo.TYPE_HDMI,
        )

        /** What a built-in jack reports as its product name on many phones (the kernel switch's name): no device. */
        private val JACK_SWITCH_NAMES = setOf("h2w", "headset", "headphone", "headphones", "wired headset", "wired headphones")

        /** [model] is the phone's own model: a built-in jack reports it as its product name, which names no device. */
        internal fun describe(device: OutputDevice, model: String?): DetectedRoute {
            val kind = when (device.type) {
                in BLUETOOTH_TYPES -> EqualizerOutputKind.BLUETOOTH
                in USB_TYPES -> EqualizerOutputKind.USB
                in WIRED_TYPES -> EqualizerOutputKind.WIRED
                AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
                AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
                -> EqualizerOutputKind.SPEAKER
                // Line outputs, docks and USB accessories (a car head unit) are no headphones: kept apart, so a
                // first one never inherits a headphone DAC's attenuation.
                else -> EqualizerOutputKind.OTHER
            }
            val name = if (kind == EqualizerOutputKind.SPEAKER) null else {
                device.productName?.trim()?.takeIf {
                    it.isNotEmpty() && it != model && !(kind == EqualizerOutputKind.WIRED && it.lowercase() in JACK_SWITCH_NAMES)
                }
            }
            return DetectedRoute(kind, name)
        }

        /**
         * [device] as the output its level is kept under: the one place a listed device gets the kind and name of
         * its key, for the output in use ([chooseRoute]) and for one the music may move to ([SystemOutputs.connected])
         * alike. A Bluetooth device without a product name of its own goes by [bluetoothRouteName], the media
         * router's name for its Bluetooth route, where the router is what says that media plays there (before
         * Android 13); null where the system names the output itself.
         */
        internal fun routeOf(device: OutputDevice, model: String?, bluetoothRouteName: String?): DetectedRoute {
            val route = describe(device, model)
            if (route.kind != EqualizerOutputKind.BLUETOOTH || route.name != null) return route
            return DetectedRoute(EqualizerOutputKind.BLUETOOTH, bluetoothRouteName?.trim()?.takeIf { it.isNotEmpty() })
        }

        /**
         * The output media plays through, from what the system offers. [mediaDevice] is Android 13+'s own answer
         * (null before 13, or when it fails). Otherwise the device list decides, in the system's own media order:
         * Bluetooth when the media route is Bluetooth ([bluetoothRouteName], the router's name for it), then the
         * wired outputs in [WIRED_MEDIA_ORDER], then the speaker. Names come from the device list, as on 13+, so an
         * OS upgrade keeps the keys; never a translated route name. A null kind means nothing could be read.
         */
        internal fun chooseRoute(
            mediaDevice: OutputDevice?,
            bluetoothRouteName: String?,
            bluetoothRouteSelected: Boolean,
            outputs: List<OutputDevice>?,
            model: String?,
            /** Android 11–12: the removable output connected last wins, as the system routes media there first. */
            lastConnectedId: Int? = null,
            /** Pre-13: true when MediaRouter explicitly says built-in speaker is selected over connected peripherals. */
            speakerRouteSelected: Boolean = false,
            /** Pre-13: true when MediaRouter's default route is non-speaker (unknown/wired/BLE/hearing-aid). */
            nonSpeakerDefaultRoute: Boolean = false,
        ): DetectedRoute {
            mediaDevice?.let { device ->
                val route = describe(device, model)
                if (route.kind != EqualizerOutputKind.OTHER || route.name != null) return route
            }
            if (bluetoothRouteSelected) {
                val listed = outputs?.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP }
                    ?: outputs?.firstOrNull { it.type in BLUETOOTH_TYPES }
                // No device listed: the route alone says a headset plays, and names it.
                return routeOf(listed ?: OutputDevice(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, null), model, bluetoothRouteName)
            }
            if (outputs == null) return DetectedRoute(null, null)
            if (speakerRouteSelected) return DetectedRoute(EqualizerOutputKind.SPEAKER, null)
            val external = outputs.firstOrNull { it.id == lastConnectedId && it.type in WIRED_MEDIA_ORDER }
                ?: WIRED_MEDIA_ORDER.firstNotNullOfOrNull { type -> outputs.firstOrNull { it.type == type } }
                ?: if (nonSpeakerDefaultRoute) outputs.firstOrNull { it.type in LE_BLUETOOTH_TYPES } else null
            return when {
                external != null -> describe(external, model)
                outputs.isEmpty() -> DetectedRoute(null, null)
                else -> DetectedRoute(EqualizerOutputKind.SPEAKER, null)
            }
        }

        /** A route change: the new key and level, and the volume guard it needs as (buffered level, new level). */
        internal data class RouteSwitch(val key: String, val preamp: Int, val drop: Pair<Int, Int>?)

        /**
         * Decides a route change. [buffered] is the level the newest processed audio carries (read before anything
         * new is published), [enter] the route table's lookup that records the use. Null: no change.
         */
        internal fun switchRoute(
            currentKey: String,
            detected: DetectedRoute,
            buffered: Int,
            enter: (EqualizerOutputKind?, String) -> Int,
        ): RouteSwitch? {
            val key = EqualizerPreampRoutes.switchTo(currentKey, detected.kind, detected.name) ?: return null
            val preamp = EqualizerPreampRoutes.sanitize(enter(detected.kind, key))
            // Measured from what the buffer carries, not the previous route's setting: audio processed for a device
            // unplugged earlier may already be at the new level, and nothing buffered needs nothing.
            return RouteSwitch(key, preamp, (buffered to preamp).takeIf { levelDrop(buffered, preamp) })
        }

        /** Whether a route change needs the volume guard: only buffered audio louder than the new level does. */
        internal fun levelDrop(bufferedMillibels: Int, newMillibels: Int): Boolean =
            bufferedMillibels != EqualizerMeter.NOTHING_PROCESSED && newMillibels < bufferedMillibels

        /** Linear gain from one level to another, both in millibels. */
        internal fun levelRatio(fromMillibels: Int, toMillibels: Int): Float =
            10.0.pow((toMillibels - fromMillibels) / 2000.0).toFloat()

        private fun AudioDeviceInfo.asOutput() = OutputDevice(type, productName?.toString(), id)

        /** Each system call fails on its own: one OEM exception must not stop the level following the output. */
        private fun detectOutputRoute(manager: AudioManager?, router: MediaRouter?, lastAddedId: Int? = null): DetectedRoute {
            val mediaDevice = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                runCatching { manager?.getAudioDevicesForAttributes(MEDIA_ATTRIBUTES)?.firstOrNull()?.asOutput() }.getOrNull()
            } else {
                null
            }
            // Android 13+'s own answer, when it names an output, is the whole answer ([chooseRoute] would return
            // it): the route is looked at many times a second while it settles, and this is one call, not three.
            mediaDevice?.let { device ->
                val route = describe(device, Build.MODEL)
                if (route.kind != EqualizerOutputKind.OTHER || route.name != null) return route
            }
            val selected = runCatching { router?.getSelectedRoute(MediaRouter.ROUTE_TYPE_LIVE_AUDIO) }.getOrNull()
            val outputs = runCatching {
                manager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS)?.map { it.asOutput() }
            }.getOrNull()
            val lastConnected = if (Build.VERSION.SDK_INT in Build.VERSION_CODES.R..Build.VERSION_CODES.S_V2) {
                // AudioPolicyManager assigns device port IDs monotonically on attachment: at cold start the highest ID wins.
                lastAddedId ?: outputs?.filter { it.type in WIRED_MEDIA_ORDER }?.maxByOrNull { it.id }?.id
            } else {
                null
            }
            return chooseRoute(
                mediaDevice = mediaDevice,
                bluetoothRouteName = runCatching { selected?.name?.toString() }.getOrNull(),
                bluetoothRouteSelected = selected?.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH,
                outputs = outputs,
                model = Build.MODEL,
                lastConnectedId = lastConnected,
                speakerRouteSelected = selected != null && selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_SPEAKER,
                nonSpeakerDefaultRoute = selected != null && selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_UNKNOWN,
            )
        }

        private fun migrateNativeCurve(context: Context, preferences: SharedPreferences): List<Int>? {
            var effect: Equalizer? = null
            return try {
                val session = (context.getSystemService(Context.AUDIO_SERVICE) as AudioManager).generateAudioSessionId()
                if (session <= 0) return null
                val native = Equalizer(0, session).also { effect = it }
                val preset = preferences.getInt("preset", -1)
                if (preset in 0 until native.numberOfPresets) native.usePreset(preset.toShort())
                val bands = (0 until native.numberOfBands).map { band ->
                    val level = if (preset in 0 until native.numberOfPresets) native.getBandLevel(band.toShort()).toInt()
                        else preferences.getInt("band_$band", 0)
                    native.getCenterFreq(band.toShort()) / 1000.0 to level
                }.filter { it.first > 0 }.sortedBy { it.first }
                if (bands.isEmpty()) return null
                SoftwareEqualizerSettings.FREQUENCIES.map { frequency ->
                    val upper = bands.indexOfFirst { it.first >= frequency }
                    when {
                        upper == 0 -> bands.first().second
                        upper < 0 -> bands.last().second
                        else -> {
                            val (lowHz, low) = bands[upper - 1]
                            val (highHz, high) = bands[upper]
                            val fraction = ln(frequency / lowHz) / ln(highHz / lowHz)
                            (low + fraction * (high - low)).roundToInt()
                        }
                    }
                }
            } catch (failure: Exception) {
                Log.w("LatentJamEQ", "Could not migrate the device-specific curve; using flat bands", failure)
                null
            } finally {
                runCatching { effect?.release() }
            }
        }
    }

    /** The system's side of the route: what media plays through, what is connected, and its notices of change. */
    private class SystemOutputs(private val appContext: Context) {
        private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        private val mediaRouter = appContext.getSystemService(Context.MEDIA_ROUTER_SERVICE) as? MediaRouter

        /** The output device this process saw connect last: Android 11 and 12 route media to it first. */
        @Volatile private var lastAddedOutputId: Int? = null

        fun detect(): DetectedRoute = detectOutputRoute(audioManager, mediaRouter, lastAddedOutputId)

        /** Every output media could play through now, each named as [detect] names it once the music is there. */
        fun connected(): List<DetectedRoute> {
            val bluetoothName = bluetoothRouteName()
            return runCatching { audioManager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS) }.getOrNull().orEmpty()
                .filter { it.carriesMedia() }.map { routeOf(it.asOutput(), Build.MODEL, bluetoothName) }
        }

        /**
         * The media router's name for its Bluetooth route, selected or not, where [detect] goes by it: before
         * Android 13. There the route exists as soon as a headset is connected, and carries the headset's name.
         */
        private fun bluetoothRouteName(): String? {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return null
            val router = mediaRouter ?: return null
            return runCatching {
                (0 until router.routeCount).map(router::getRouteAt)
                    .firstOrNull { it.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH }?.name?.toString()
            }.getOrNull()
        }

        private fun AudioDeviceInfo.carriesMedia(): Boolean = isSink &&
            (type in WIRED_MEDIA_ORDER || type in BLUETOOTH_TYPES || type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)

        /** [onChange]: the output may have changed. [onAdded]: these outputs connected just now. Both on [handler]. */
        fun register(handler: Handler, onChange: () -> Unit, onAdded: (List<DetectedRoute>) -> Unit) {
            runCatching {
                var initialListing = true
                audioManager?.registerAudioDeviceCallback(
                    object : AudioDeviceCallback() {
                        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
                            // The first call lists what was there already: nothing connected just now.
                            if (initialListing) {
                                initialListing = false
                                onChange()
                                return
                            }
                            // Only a wired output: a Bluetooth watch or a remote submix joining says nothing about them.
                            addedDevices?.lastOrNull { it.isSink && it.type in WIRED_MEDIA_ORDER }?.let { lastAddedOutputId = it.id }
                            val bluetoothName = bluetoothRouteName()
                            onAdded(
                                addedDevices.orEmpty()
                                    .filter { it.isSink && (it.type in WIRED_MEDIA_ORDER || it.type in BLUETOOTH_TYPES) }
                                    .map { routeOf(it.asOutput(), Build.MODEL, bluetoothName) },
                            )
                        }
                        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) = onChange()
                    },
                    handler,
                )
                mediaRouter?.addCallback(
                    MediaRouter.ROUTE_TYPE_LIVE_AUDIO,
                    object : MediaRouter.SimpleCallback() {
                        override fun onRouteSelected(router: MediaRouter, type: Int, info: MediaRouter.RouteInfo) = onChange()
                        override fun onRouteChanged(router: MediaRouter, info: MediaRouter.RouteInfo) = onChange()
                    },
                )
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) registerMediaRouter2Callbacks(handler, onChange)
            }
        }

        @androidx.annotation.RequiresApi(Build.VERSION_CODES.R)
        private fun registerMediaRouter2Callbacks(handler: Handler, onChange: () -> Unit) {
            // System UI's Media Output Switcher switches between already-connected Speaker / USB / Wired / BLE outputs
            // through MediaRouter2's system controller without firing AudioDeviceCallback or legacy MediaRouter.
            val router2 = runCatching { MediaRouter2.getInstance(appContext) }.getOrNull() ?: return
            val executor = java.util.concurrent.Executor { command -> handler.post(command) }
            // Each registration fails on its own: one the system refuses must not cost the other two.
            runCatching {
                // A router is connected to the system's media router service only while it has a route callback
                // registered; until then its controller and transfer callbacks are told nothing. Passive: no scan
                // is asked for, and the system's own routes are listed without one.
                router2.registerRouteCallback(
                    executor,
                    object : MediaRouter2.RouteCallback() {
                        @Suppress("OVERRIDE_DEPRECATION")
                        override fun onRoutesAdded(routes: List<MediaRoute2Info>) = onChange()
                        @Suppress("OVERRIDE_DEPRECATION")
                        override fun onRoutesRemoved(routes: List<MediaRoute2Info>) = onChange()
                        @Suppress("OVERRIDE_DEPRECATION")
                        override fun onRoutesChanged(routes: List<MediaRoute2Info>) = onChange()
                        // Android 14+, where the three above are on their way out.
                        override fun onRoutesUpdated(routes: List<MediaRoute2Info>) = onChange()
                    },
                    RouteDiscoveryPreference.Builder(listOf(MediaRoute2Info.FEATURE_LIVE_AUDIO), false).build(),
                )
            }
            runCatching {
                router2.registerControllerCallback(
                    executor,
                    object : MediaRouter2.ControllerCallback() {
                        override fun onControllerUpdated(controller: MediaRouter2.RoutingController) = onChange()
                    },
                )
            }
            runCatching {
                router2.registerTransferCallback(
                    executor,
                    object : MediaRouter2.TransferCallback() {
                        override fun onTransfer(
                            oldController: MediaRouter2.RoutingController,
                            newController: MediaRouter2.RoutingController,
                        ) = onChange()
                    },
                )
            }
        }
    }
}

public actual fun equalizerModule(): Module = module {
    single<EqualizerController> { AndroidEqualizerController.get(get()) }
}
