/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.os.Handler
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Timeline
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.AudioProcessor.StreamMetadata
import androidx.media3.common.audio.AudioProcessorChain
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.Util
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.Renderer
import androidx.media3.exoplayer.audio.AudioOffloadSupport
import androidx.media3.exoplayer.audio.AudioRendererEventListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.exoplayer.audio.ForwardingAudioSink
import androidx.media3.exoplayer.audio.MediaCodecAudioRenderer
import androidx.media3.exoplayer.mediacodec.MediaCodecAdapter
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.MediaSource
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.pow

/**
 * Always stays in the PCM chain, so toggling EQ or changing the output level mid-track never needs
 * a seek or player rebuild. Its input is PCM16 (Media3 reduces 24-bit sources to 16 bits before the
 * chain). Production writes 32-bit float ([C.ENCODING_PCM_FLOAT]) to the AudioTrack, so a deep
 * attenuation (−24 dB for sensitive IEMs) keeps the 16-bit source's quiet detail instead of
 * requantizing it; [C.ENCODING_PCM_16BIT] output remains, with TPDF dither.
 */
internal class EqualizerAudioProcessor(
    private val meter: EqualizerMeter? = null,
    /** Set by the sink when the renderer repositions; the next stream then starts with a fade. */
    private val restart: AtomicBoolean = AtomicBoolean(false),
    private val outputEncoding: Int = C.ENCODING_PCM_16BIT,
    /** Read at each configuration: false turns a float [outputEncoding] into 16-bit (see [AndroidFloatOutput]). */
    private val floatAllowed: () -> Boolean = { true },
    /** Told the encoding this stage writes from each flush on. */
    private val onOutputEncoding: (Int) -> Unit = {},
    /**
     * Whether a louder level set but not yet rendered is the listener's own raise on the output in use (it then rises
     * over its second in the next core, as when playing) rather than a louder output chosen while stopped (which
     * starts at its own level at once).
     */
    private val carryPendingRaise: () -> Boolean = { true },
    /** Takes the start level of a raise made while stopped (no core alive yet), or null. */
    private val takeStoppedRaiseLevel: () -> Double? = { null },
    /** Increments on each output route switch so a level saved across reset never bleeds onto another route. */
    private val routeEpoch: () -> Long = { 0L },
    private val readSettings: () -> SoftwareEqualizerSettings,
) : BaseAudioProcessor() {
    private var equalizer: NativeEqualizer? = null
    private var equalizerFormat = AudioProcessor.AudioFormat.NOT_SET
    /**
     * The stream ended and gave back every frame: an automatic track change. The native drain left
     * the filters and the limiter where its last frame did, so the next stream's first frame meets
     * them as it would inside one stream, instead of filters that have heard nothing.
     */
    private var ended = false
    /**
     * DefaultAudioSink flushes the chain again once the new AudioTrack exists, so one reposition
     * reaches onFlush twice; the fade waits for the first PCM instead of riding on a single flush.
     */
    private var fadePending = false
    /** The level the last core had reached when the stage was reset, and the route epoch it belonged to. */
    private var reachedBeforeReset: Double? = null
    private var reachedEpoch: Long = 0L

    override fun onConfigure(inputAudioFormat: AudioProcessor.AudioFormat): AudioProcessor.AudioFormat {
        if ((outputEncoding != C.ENCODING_PCM_16BIT && outputEncoding != C.ENCODING_PCM_FLOAT) ||
            inputAudioFormat.encoding != C.ENCODING_PCM_16BIT || inputAudioFormat.channelCount <= 0 ||
            inputAudioFormat.channelCount > 32 || inputAudioFormat.sampleRate <= 0 || inputAudioFormat.sampleRate > 768000
        ) {
            throw AudioProcessor.UnhandledAudioFormatException(inputAudioFormat)
        }
        val encoding = if (outputEncoding == C.ENCODING_PCM_FLOAT && !floatAllowed()) C.ENCODING_PCM_16BIT else outputEncoding
        // Also here, not only at flush: a sink's first AudioTrack is built from this configuration before any flush,
        // and a refused float track then must be known as float's.
        onOutputEncoding(encoding)
        return AudioProcessor.AudioFormat(inputAudioFormat.sampleRate, inputAudioFormat.channelCount, encoding)
    }

    override fun onFlush(streamMetadata: StreamMetadata) {
        if (restart.getAndSet(false)) fadePending = true
        onOutputEncoding(outputAudioFormat.encoding)
        if (ended && !fadePending && equalizer != null && equalizerFormat == inputAudioFormat) return
        // A rise under way, or the listener's own raise made while paused/stopped, carries on into the new core:
        // a steady attenuated output never drags a louder new route through a one-second fade.
        val settings = readSettings()
        val resetLevel = reachedBeforeReset.takeIf { reachedEpoch == routeEpoch() }
        reachedBeforeReset = null
        val fromCore = equalizer?.carriedLevel(settings)
        val stoppedRaise = takeStoppedRaiseLevel()
        val reached = fromCore ?: resetLevel ?: stoppedRaise
        equalizer?.close()
        equalizer = (reached?.let { NativeEqualizer(inputAudioFormat.sampleRate, inputAudioFormat.channelCount, settings, it) }
            ?: NativeEqualizer(inputAudioFormat.sampleRate, inputAudioFormat.channelCount, settings))
            .also { if (fadePending) it.fadeIn() }
        equalizerFormat = inputAudioFormat
        ended = false
    }

    override fun onReset() {
        // An error restart or a stop then prepare: keep a rise under way across a second onReset() while equalizer is null.
        equalizer?.let {
            val carried = it.carriedLevel(readSettings())
            reachedBeforeReset = carried
            reachedEpoch = routeEpoch()
            if (carried != null) takeStoppedRaiseLevel()
        }
        equalizer?.close(); equalizer = null; fadePending = false; ended = false
        meter?.forgetProcessed()
    }

    /**
     * The level a new core starts from: a rise under way, or (paused, this core never received the new settings) a
     * louder [next] level than the one reached, when [carryPendingRaise] says the listener raised it on this output.
     */
    private fun NativeEqualizer.carriedLevel(next: SoftwareEqualizerSettings): Double? {
        risingLevel?.let { return it }
        val reachedLevel = level
        val target = if (next.preamp == 0) 1.0 else 10.0.pow(next.sanitized().preamp / 2000.0)
        return reachedLevel.takeIf { target > it * 1.0000001 && carryPendingRaise() }
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        if (!inputBuffer.hasRemaining()) return
        val dsp = checkNotNull(equalizer)
        val settings = readSettings()
        val stoppedRaise = takeStoppedRaiseLevel()
        if (stoppedRaise != null) dsp.seedPendingRaise(stoppedRaise, settings) else dsp.update(settings)
        // What the block will carry, said before it is rendered: a level lowered while it renders must still find
        // it. Two blocks' worth, for the one that may start before that lower level is published.
        val frames = inputBuffer.remaining() / inputAudioFormat.bytesPerFrame
        meter?.expectProcessed(EqualizerMeter.millibelsAtLeast(dsp.levelAhead(2 * frames)))
        val isFloat = outputAudioFormat.encoding == C.ENCODING_PCM_FLOAT
        val output = replaceOutputBuffer(if (isFloat) inputBuffer.remaining() * 2 else inputBuffer.remaining())
        if (isFloat) dsp.processPcm16ToFloat(inputBuffer, output) else dsp.processPcm16(inputBuffer, output)
        recordProcessed(dsp)
        fadePending = false
        ended = false
        output.flip()
        meter?.report(inputAudioFormat.sampleRate, dsp.takeMeterGain())
    }

    override fun onQueueEndOfStream() {
        val dsp = equalizer ?: return
        val pending = dsp.pendingFrames
        ended = true
        if (pending == 0) return
        val isFloat = outputAudioFormat.encoding == C.ENCODING_PCM_FLOAT
        val sampleBytes = if (isFloat) 4 else 2
        val previous = output
        val prefix = ByteArray(previous.remaining()).also { previous.get(it) }
        val output = replaceOutputBuffer(prefix.size + pending * inputAudioFormat.channelCount * sampleBytes)
        output.put(prefix)
        if (isFloat) dsp.drainFloat(output) else dsp.drainPcm16(output)
        recordProcessed(dsp)
        output.flip()
        meter?.report(inputAudioFormat.sampleRate, dsp.takeMeterGain())
    }

    /**
     * Tells the meter the level the frames just rendered really carried: the core's own loudest gain over them. Not
     * the level in the settings, which a rise only reaches after its second: a guard for a level raised by mistake
     * and taken straight back is measured from the little the rise had reached, not from where it was heading.
     */
    private fun recordProcessed(dsp: NativeEqualizer) {
        val meter = meter ?: return
        dsp.takePeakLevel()?.let { meter.recordProcessed(EqualizerMeter.millibelsAtLeast(it)) }
    }
}

/**
 * Compressed passthrough/offload would skip ALL PCM processors. Decode locally for every route,
 * even when EQ is currently off, so speaker, Bluetooth and USB respond to live edits equally.
 *
 * In front of the sink, [SeamResamplingAudioSink] keeps one rate across a seam. Inside the sink,
 * [CrossfadeAudioProcessor] (loudness, transitions, overlaps) and Media3's speed/silence stages run
 * on PCM16, followed by [EqualizerAudioProcessor] writing 32-bit float ([C.ENCODING_PCM_FLOAT])
 * to the AudioTrack, so the output level and EQ add no requantization of their own.
 */
internal open class EqualizerRenderersFactory(
    context: Context,
    private val crossfade: CrossfadeSettings = AndroidCrossfade.settings,
) : DefaultRenderersFactory(context) {
    override fun buildAudioSink(
        context: Context,
        enableFloatOutput: Boolean,
        enableAudioOutputPlaybackParams: Boolean,
    ): AudioSink {
        val restart = AtomicBoolean(false)
        val streams = PcmStreams()
        val chain = CrossfadeProcessorChain(
            CrossfadeAudioProcessor(crossfade, streams),
            *buildAudioProcessors(context, restart),
        )
        val sink = DefaultAudioSink.Builder(context)
            // Keep false on DefaultAudioSink itself: Media3 1.10 skips audioProcessorChain when its
            // built-in high-res float branch activates; instead EqualizerAudioProcessor at the tail
            // of CrossfadeProcessorChain emits ENCODING_PCM_FLOAT into DefaultAudioSink's AudioTrack.
            .setEnableFloatOutput(false)
            .setEnableAudioOutputPlaybackParameters(enableAudioOutputPlaybackParams)
            .setAudioProcessorChain(chain)
            .build()
        val controller = AndroidEqualizerController.get(context)
        return PcmOnlyAudioSink(
            SeamResamplingAudioSink(sink, crossfade, streams), restart, streams, crossfade,
            meter = controller.meter,
            currentRouteKey = { controller.routeKey },
            onSinkActivity = controller::refreshOutputRouteFromAudioThread,
            onSinkWrite = { controller.recheckWhilePlaying() },
        )
    }

    protected open fun buildAudioProcessors(context: Context, restart: AtomicBoolean): Array<AudioProcessor> {
        AndroidFloatOutput.load(context)
        val controller = AndroidEqualizerController.get(context)
        return arrayOf(
            EqualizerAudioProcessor(
                meter = controller.meter,
                restart = restart,
                outputEncoding = C.ENCODING_PCM_FLOAT,
                floatAllowed = { AndroidFloatOutput.isAllowed(controller.routeKey) },
                onOutputEncoding = { AndroidFloatOutput.floatInUse = it == C.ENCODING_PCM_FLOAT },
                carryPendingRaise = controller::raisedOnCurrentRoute,
                takeStoppedRaiseLevel = controller::takePendingRaiseLevel,
                routeEpoch = { controller.routeEpoch },
            ) { controller.rendered },
        )
    }

    override fun buildAudioRenderers(
        context: Context,
        extensionRendererMode: Int,
        mediaCodecSelector: MediaCodecSelector,
        enableDecoderFallback: Boolean,
        audioSink: AudioSink,
        eventHandler: Handler,
        eventListener: AudioRendererEventListener,
        out: ArrayList<Renderer>,
    ) {
        val streams = (audioSink as? PcmOnlyAudioSink)?.streams
        if (streams == null) {
            super.buildAudioRenderers(
                context, extensionRendererMode, mediaCodecSelector, enableDecoderFallback, audioSink,
                eventHandler, eventListener, out,
            )
            out += UnsupportedAudioRenderer()
            return
        }
        out += StreamTaggingAudioRenderer(
            context, codecAdapterFactory, mediaCodecSelector, enableDecoderFallback, eventHandler,
            eventListener, audioSink, streams,
        )
        // Last: chosen only for audio no renderer above can decode, which then fails instead of playing silently.
        out += UnsupportedAudioRenderer()
    }
}

/**
 * The stock audio renderer, telling [streams] which media item each output stream plays.
 *
 * A stream is registered when the renderer starts reading it and becomes current when its first
 * output follows the previous stream's last — the moment Media3 moves its output stream offset, or
 * a reposition, which makes the most recently read stream the output one.
 */
internal class StreamTaggingAudioRenderer(
    context: Context,
    codecAdapterFactory: MediaCodecAdapter.Factory,
    mediaCodecSelector: MediaCodecSelector,
    enableDecoderFallback: Boolean,
    eventHandler: Handler?,
    eventListener: AudioRendererEventListener?,
    private val sink: AudioSink,
    private val streams: PcmStreams,
) : MediaCodecAudioRenderer(
    context, codecAdapterFactory, mediaCodecSelector, enableDecoderFallback, eventHandler, eventListener, sink,
) {
    private val read = ArrayDeque<PcmStream>()
    private val codecSwitch = CodecStreamSwitch()
    private val window = Timeline.Window()
    private val period = Timeline.Period()

    override fun onStreamChanged(
        formats: Array<out Format>,
        startPositionUs: Long,
        offsetUs: Long,
        mediaPeriodId: MediaSource.MediaPeriodId,
    ) {
        val uid = mediaPeriodId.periodUid
        val mediaId = windowOf(uid)?.mediaItem?.mediaId
        read.addLast(
            PcmStream(
                offsetUs,
                mediaId,
                duration = { windowOf(uid)?.durationUs ?: C.TIME_UNSET },
                windowIndex = { windowIndexOf(uid) },
            ),
        )
        while (read.size > MAX_READ_STREAMS) read.removeFirst()
        super.onStreamChanged(formats, startPositionUs, offsetUs, mediaPeriodId)
    }

    override fun onOutputStreamOffsetUsChanged(outputStreamOffsetUs: Long) {
        read.lastOrNull { it.key == outputStreamOffsetUs }?.let { streams.current = it }
        super.onOutputStreamOffsetUsChanged(outputStreamOffsetUs)
    }

    override fun onPositionReset(positionUs: Long, joining: Boolean, sampleStreamIsResetToKeyFrame: Boolean) {
        // Before the sink flushes inside super: the processor reads the stream at that flush.
        read.lastOrNull()?.let { streams.current = it }
        super.onPositionReset(positionUs, joining, sampleStreamIsResetToKeyFrame)
    }

    override fun onCodecInitialized(
        name: String,
        configuration: MediaCodecAdapter.Configuration,
        initializedTimestampMs: Long,
        initializationDurationMs: Long,
    ) {
        codecSwitch.onCodecInitialized(read.lastOrNull())
        super.onCodecInitialized(name, configuration, initializedTimestampMs, initializationDurationMs)
    }

    override fun processOutputBuffer(
        positionUs: Long,
        elapsedRealtimeUs: Long,
        codec: MediaCodecAdapter?,
        buffer: ByteBuffer?,
        bufferIndex: Int,
        bufferFlags: Int,
        sampleCount: Int,
        bufferPresentationTimeUs: Long,
        isDecodeOnlyBuffer: Boolean,
        isLastBuffer: Boolean,
        format: Format,
    ): Boolean {
        codecSwitch.beforeOutput(streams.current, read)?.let { next ->
            streams.current = next
            sink.setOutputStreamOffsetUs(next.key)
            sink.handleDiscontinuity()
        }
        return super.processOutputBuffer(
            positionUs, elapsedRealtimeUs, codec, buffer, bufferIndex, bufferFlags, sampleCount,
            bufferPresentationTimeUs, isDecodeOnlyBuffer, isLastBuffer, format,
        )
    }

    private fun windowOf(periodUid: Any): Timeline.Window? {
        val index = windowIndexOf(periodUid)
        if (index == C.INDEX_UNSET) return null
        return timeline.getWindow(index, window)
    }

    private fun windowIndexOf(periodUid: Any): Int {
        val timeline = timeline
        val index = timeline.getIndexOfPeriod(periodUid)
        if (index == C.INDEX_UNSET) return C.INDEX_UNSET
        return timeline.getPeriod(index, period).windowIndex
    }

    private companion object {
        const val MAX_READ_STREAMS = 4
    }
}

/**
 * Tells when output from the audio decoder belongs to the next track before Media3 says so.
 */
internal class CodecStreamSwitch {
    private var codecStream: PcmStream? = null

    /** A decoder was created; [reading] is the stream the renderer reads now. */
    fun onCodecInitialized(reading: PcmStream?) {
        codecStream = reading
    }

    /** Before the decoder's next output buffer: the stream to switch to, when it is not current. */
    fun beforeOutput(current: PcmStream?, read: List<PcmStream>): PcmStream? {
        val stream = codecStream ?: return null
        codecStream = null
        if (stream === current) return null
        val index = read.indexOf(stream)
        // Only forward: never back to a stream before the current one.
        return stream.takeIf { index >= 0 && index > read.indexOf(current) }
    }
}

/**
 * [DefaultAudioSink.DefaultAudioProcessorChain] plus the opening an overlap already played: the sink
 * checkpoints its position at every join and maps later playout through [getMediaDuration], so the
 * dropped frames count as heard and the next track's position reads where its sound is.
 *
 * [tailProcessors] sit AFTER Media3's PCM16-only silence/sonic stages so [EqualizerAudioProcessor]
 * can emit [C.ENCODING_PCM_FLOAT] directly to the output track without upsetting Sonic or SilenceSkipping.
 */
internal class CrossfadeProcessorChain(
    private val crossfade: CrossfadeAudioProcessor,
    vararg tailProcessors: AudioProcessor,
) : AudioProcessorChain {
    private val inner = DefaultAudioSink.DefaultAudioProcessorChain(crossfade)
    private val allProcessors: Array<AudioProcessor> = inner.audioProcessors + tailProcessors
    private var skippedUs = 0L

    override fun getAudioProcessors(): Array<AudioProcessor> = allProcessors
    override fun applyPlaybackParameters(playbackParameters: PlaybackParameters): PlaybackParameters =
        inner.applyPlaybackParameters(playbackParameters)

    // Called on every checkpoint whatever the speed path, right before the processors flush.
    override fun applySkipSilenceEnabled(skipSilenceEnabled: Boolean): Boolean {
        skippedUs = crossfade.prepareSegment()
        return inner.applySkipSilenceEnabled(skipSilenceEnabled)
    }

    override fun getMediaDuration(playoutDuration: Long): Long = inner.getMediaDuration(playoutDuration) + skippedUs
    override fun getSkippedOutputFrameCount(): Long = inner.skippedOutputFrameCount
}

/**
 * Only the renderer calls the public [flush]: a seek, a skip or the first start. DefaultAudioSink's
 * own reconfiguration between tracks flushes internally, so a continuous stream is never faded by
 * the equalizer. Arming before the flush lets the processors' onFlush see it. [streams], when given,
 * learns where each buffer sits in its track and counts those repositions.
 */
internal class PcmOnlyAudioSink(
    sink: AudioSink,
    private val restart: AtomicBoolean = AtomicBoolean(false),
    internal val streams: PcmStreams? = null,
    private val crossfade: CrossfadeSettings = AndroidCrossfade.settings,
    /** Told the AudioTrack's buffer size, which sizes the volume guard after an output change. */
    private val meter: EqualizerMeter? = null,
    private val currentRouteKey: () -> String? = { null },
    private val onSinkActivity: () -> Unit = {},
    /**
     * For every buffer the output is offered while it plays. Cheap: it only asks for a look at the route now and
     * then. Not while paused, when Media3 still offers the waiting buffer about once a second: nothing sounds then,
     * and [play] looks at the route itself before anything does.
     */
    private val onSinkWrite: () -> Unit = {},
) : ForwardingAudioSink(sink) {
    private var outputStreamOffsetUs = 0L
    private var frameBytes = 0
    private var sampleRate = 0
    private var offeredTimeUs = C.TIME_UNSET

    /** Playback thread only: the output was told to play and not since to pause, as DefaultAudioSink keeps it. */
    private var playRequested = false

    override fun configure(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
        onSinkActivity()
        // A format whose frames cannot be sized gives no end of buffer; the guard then goes by played time alone.
        frameBytes = if (inputFormat.sampleMimeType == MimeTypes.AUDIO_RAW && inputFormat.channelCount > 0) {
            runCatching { Util.getPcmFrameSize(inputFormat.pcmEncoding, inputFormat.channelCount) }.getOrDefault(0)
        } else {
            0
        }
        sampleRate = inputFormat.sampleRate
        try {
            super.configure(inputFormat, specifiedBufferSize, outputChannels)
        } catch (failure: AudioSink.ConfigurationException) {
            val route = currentRouteKey()
            if (streams == null || !AndroidFloatOutput.floatInUse || !AndroidFloatOutput.onConfigureFailed(route)) {
                if (streams != null && !AndroidFloatOutput.floatInUse) AndroidFloatOutput.onSixteenBitFailed()
                throw failure
            }
            retryConfigureSixteenBit(inputFormat, specifiedBufferSize, outputChannels)
        } catch (failure: IllegalStateException) {
            // AudioTrackAudioOutputProvider.getAudioTrackMinBufferSize throws IllegalStateException on ERROR_BAD_VALUE (-2).
            val route = currentRouteKey()
            if (streams == null || !AndroidFloatOutput.floatInUse || !AndroidFloatOutput.onConfigureFailed(route)) {
                throw failure
            }
            retryConfigureSixteenBit(inputFormat, specifiedBufferSize, outputChannels)
        }
    }

    private fun retryConfigureSixteenBit(inputFormat: Format, specifiedBufferSize: Int, outputChannels: IntArray?) {
        try {
            super.configure(inputFormat, specifiedBufferSize, outputChannels)
        } catch (failure: Exception) {
            AndroidFloatOutput.onSixteenBitFailed()
            throw failure
        }
    }

    override fun play() {
        onSinkActivity()
        playRequested = true
        super.play()
    }

    override fun pause() {
        playRequested = false
        super.pause()
    }

    override fun reset() {
        playRequested = false
        super.reset()
    }

    override fun flush() {
        restart.set(true)
        streams?.let { it.repositions++ }
        super.flush()
        offeredTimeUs = C.TIME_UNSET
        meter?.onOutputFlushed()
    }

    override fun getCurrentPositionUs(sourceEnded: Boolean): Long =
        super.getCurrentPositionUs(sourceEnded).also { if (it != AudioSink.CURRENT_POSITION_NOT_SET) meter?.outputPlayedUs = it }

    override fun setOutputStreamOffsetUs(outputStreamOffsetUs: Long) {
        this.outputStreamOffsetUs = outputStreamOffsetUs
        super.setOutputStreamOffsetUs(outputStreamOffsetUs)
    }

    override fun handleBuffer(buffer: ByteBuffer, presentationTimeUs: Long, encodedAccessUnitCount: Int): Boolean {
        streams?.bufferMediaUs = (presentationTimeUs - outputStreamOffsetUs).coerceAtLeast(0L)
        streams?.let { it.repositionsAtData = it.repositions }
        if (playRequested) onSinkWrite()
        // The same buffer is offered again until all of it is taken, each time with less left: its end is where it
        // ended when first offered.
        if (presentationTimeUs != offeredTimeUs && frameBytes > 0 && sampleRate > 0) {
            offeredTimeUs = presentationTimeUs
            meter?.outputOfferedUs = presentationTimeUs + buffer.remaining().toLong() / frameBytes * 1_000_000L / sampleRate
        }
        return try {
            super.handleBuffer(buffer, presentationTimeUs, encodedAccessUnitCount).also { accepted ->
                meter?.outputBufferUs = audioTrackBufferSizeUs
                // Accepted means a track plays: false also covers a track still failing to start (for up to 200 ms).
                if (accepted && streams != null) AndroidFloatOutput.onTrackWorking(currentRouteKey())
            }
        } catch (failure: AudioSink.WriteException) {
            // Media3 may recover from this by itself, restarting the track it reads at 0:00: see CrossfadeSettings.interruptedJoin.
            if (streams != null) crossfade.onSinkError()
            throw failure
        } catch (failure: AudioSink.InitializationException) {
            if (streams != null) crossfade.onSinkError()
            // A float track that would not start: 16-bit from now on; the service restarts in place.
            if (streams != null) {
                val route = currentRouteKey()
                if (AndroidFloatOutput.floatInUse) AndroidFloatOutput.onTrackFailed(route) else AndroidFloatOutput.onSixteenBitFailed()
            }
            throw failure
        }
    }

    override fun supportsFormat(format: Format): Boolean = getFormatSupport(format) != AudioSink.SINK_FORMAT_UNSUPPORTED
    override fun getFormatSupport(format: Format): Int =
        if (format.sampleMimeType == MimeTypes.AUDIO_RAW) super.getFormatSupport(format)
        else AudioSink.SINK_FORMAT_UNSUPPORTED
    override fun getFormatOffloadSupport(format: Format): AudioOffloadSupport = AudioOffloadSupport.DEFAULT_UNSUPPORTED
}
