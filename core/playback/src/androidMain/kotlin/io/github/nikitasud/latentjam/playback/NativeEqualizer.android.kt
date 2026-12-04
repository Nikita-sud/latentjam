/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import java.nio.ByteBuffer

internal actual class NativeEqualizer actual constructor(sampleRate: Int, private val channels: Int, initial: SoftwareEqualizerSettings) {
    private var handle = NativeEqualizerJni.create(sampleRate, channels)
    private var settings = initial.sanitized()
    init {
        NativeEqualizerJni.update(handle, settings.enabled, settings.levels.toIntArray(), settings.bass, settings.preamp)
        NativeEqualizerJni.reset(handle)
    }

    /**
     * A core for a new stream that starts at [startLevel] (the linear level the core it replaces had reached), so a
     * rise under way carries on over its second instead of jumping to [initial]'s level. Lower levels hold at once.
     */
    constructor(sampleRate: Int, channels: Int, initial: SoftwareEqualizerSettings, startLevel: Double) :
        this(sampleRate, channels, initial) {
        NativeEqualizerJni.startLevel(requireHandle(), startLevel)
        NativeEqualizerJni.reset(requireHandle())
    }

    /** The linear output level in force now, mid-ramp included. */
    val level: Double get() = NativeEqualizerJni.level(requireHandle())
    /** The linear output level when a rise is currently under way, or null when steady or falling. */
    val risingLevel: Double? get() = NativeEqualizerJni.risingLevel(requireHandle()).takeIf { it > 0.0 }
    /**
     * The loudest linear output level any frame rendered since this was last asked was given, the frames of a drain
     * included; 0 when none was rendered. Mid-ramp it is what the audio carries, not the level it is heading for.
     * A plain number: it is asked for every block on the playback thread.
     */
    fun takePeakLevel(): Double = NativeEqualizerJni.takePeakLevel(requireHandle())
    /** The loudest linear output level any of the next [frames] frames can carry with the settings given so far. */
    fun levelAhead(frames: Int): Double = NativeEqualizerJni.levelAhead(requireHandle(), frames)
    actual val latencyFrames: Int get() = NativeEqualizerJni.latency(requireHandle())
    actual fun update(settings: SoftwareEqualizerSettings) {
        if (settings == this.settings) return
        val value = settings.sanitized()
        val lowered = value.preamp < this.settings.preamp
        NativeEqualizerJni.update(requireHandle(), value.enabled, value.levels.toIntArray(), value.bass, value.preamp)
        this.settings = value
        if (lowered) settleDownwardIfSilent()
    }
    /** Settles a downward pre-amp immediately at the next rendered block (delayed frames included). */
    fun settlePreamp() = NativeEqualizerJni.settlePreamp(requireHandle())
    /**
     * Seeds [startLevel] as the floor for a raise made while stopped, before this core has rendered anything. A core
     * that has rendered holds a level the listener heard: a raise rises from there and a quieter target falls in its
     * 20 ms, so it takes a plain update; a seed there would step the playing sound down to [startLevel] at once.
     */
    fun seedPendingRaise(startLevel: Double, target: SoftwareEqualizerSettings) {
        val value = target.sanitized()
        val targetGain = if (value.preamp == 0) 1.0 else Math.pow(10.0, value.preamp / 2000.0)
        if (!renderedAny && startLevel > 0.0 && startLevel < level && targetGain > startLevel * 1.0000001) {
            val startMillibels = Math.round(2000.0 * Math.log10(startLevel)).toInt().coerceIn(-3000, 0)
            NativeEqualizerJni.update(requireHandle(), value.enabled, value.levels.toIntArray(), value.bass, startMillibels)
            NativeEqualizerJni.settlePreamp(requireHandle())
            NativeEqualizerJni.update(requireHandle(), value.enabled, value.levels.toIntArray(), value.bass, value.preamp)
            this.settings = value
        } else {
            update(value)
        }
    }
    private var renderedAny = false
    private fun settleDownwardIfSilent() {
        if (!renderedAny) NativeEqualizerJni.settlePreamp(requireHandle())
    }
    actual fun process(interleaved: FloatArray, frames: Int) {
        renderedAny = true
        NativeEqualizerJni.processFloat(requireHandle(), interleaved, frames, channels)
    }
    fun processPcm16(input: ByteBuffer, output: ByteBuffer): Int {
        require(input.remaining() % (channels * 2) == 0)
        val bytes = input.remaining()
        require(output.remaining() >= bytes) { "Output buffer has ${output.remaining()} bytes, needs $bytes" }
        renderedAny = true
        val frames = NativeEqualizerJni.processPcm16(requireHandle(), input, input.position(), output, output.position(), bytes / (channels * 2), channels)
        input.position(input.position() + bytes)
        output.position(output.position() + frames * channels * 2)
        return frames
    }
    fun processPcm16ToFloat(input: ByteBuffer, output: ByteBuffer): Int {
        require(input.remaining() % (channels * 2) == 0)
        val inBytes = input.remaining()
        val outBytes = (inBytes / (channels * 2)) * channels * 4
        require(output.remaining() >= outBytes) { "Output buffer has ${output.remaining()} bytes, needs $outBytes" }
        renderedAny = true
        val frames = NativeEqualizerJni.processPcm16ToFloat(
            requireHandle(), input, input.position(), output, output.position(), inBytes / (channels * 2), channels,
        )
        input.position(input.position() + inBytes)
        output.position(output.position() + frames * channels * 4)
        return frames
    }
    val pendingFrames: Int get() = NativeEqualizerJni.pending(requireHandle())
    fun drainPcm16(output: ByteBuffer): Int {
        val frames = NativeEqualizerJni.drain(requireHandle(), output, output.position(), output.remaining() / (channels * 2), channels)
        output.position(output.position() + frames * channels * 2)
        return frames
    }
    fun drainFloat(output: ByteBuffer): Int {
        val frames = NativeEqualizerJni.drainFloat(requireHandle(), output, output.position(), output.remaining() / (channels * 4), channels)
        output.position(output.position() + frames * channels * 4)
        return frames
    }
    /** The next 5 ms of input rise from silence: a stream resumed mid-waveform must not click. */
    fun fadeIn() = NativeEqualizerJni.fadeIn(requireHandle())
    actual fun takeMeterGain(): Float = NativeEqualizerJni.takeGain(requireHandle())
    actual fun close() { if (handle != 0L) { NativeEqualizerJni.destroy(handle); handle = 0L } }
    private fun requireHandle(): Long = handle.also { check(it != 0L) { "EQ stream is closed" } }
}

internal actual fun nativeEqualizerResponse(sampleRate: Int, settings: SoftwareEqualizerSettings, frequencies: FloatArray): NativeEqualizerResponse {
    val gains = FloatArray(frequencies.size)
    val headroom = NativeEqualizerJni.response(sampleRate, settings.enabled, settings.levels.toIntArray(), settings.bass, frequencies, gains)
    return NativeEqualizerResponse(headroom, gains)
}

/** Native method names are preserved by audio-dsp's consumer ProGuard rules. */
internal object NativeEqualizerJni {
    init {
        val host = System.getProperty("latentjam.eq.hostLibrary")
        if (host != null) System.load(host) else System.loadLibrary("lj_equalizer")
    }
    external fun create(rate: Int, channels: Int): Long
    external fun destroy(handle: Long)
    external fun update(handle: Long, enabled: Boolean, levels: IntArray, bass: Int, preamp: Int = 0)
    external fun reset(handle: Long)
    external fun fadeIn(handle: Long)
    external fun latency(handle: Long): Int
    external fun level(handle: Long): Double
    external fun risingLevel(handle: Long): Double
    external fun takePeakLevel(handle: Long): Double
    external fun levelAhead(handle: Long, frames: Int): Double
    external fun startLevel(handle: Long, level: Double)
    external fun settlePreamp(handle: Long)
    external fun processFloat(handle: Long, samples: FloatArray, frames: Int, channels: Int)
    external fun processPcm16(handle: Long, input: ByteBuffer, inputOffset: Int, output: ByteBuffer, outputOffset: Int, frames: Int, channels: Int): Int
    external fun processPcm16ToFloat(handle: Long, input: ByteBuffer, inputOffset: Int, output: ByteBuffer, outputOffset: Int, frames: Int, channels: Int): Int
    external fun pending(handle: Long): Int
    external fun drain(handle: Long, output: ByteBuffer, offset: Int, capacity: Int, channels: Int): Int
    external fun drainFloat(handle: Long, output: ByteBuffer, offset: Int, capacity: Int, channels: Int): Int
    external fun takeGain(handle: Long): Float
    external fun response(rate: Int, enabled: Boolean, levels: IntArray, bass: Int, frequencies: FloatArray, output: FloatArray): Float
}
