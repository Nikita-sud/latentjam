/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.ParserException
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.UnstableApi
import androidx.media3.common.util.Util
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorInput
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.SniffFailure
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.text.SubtitleParser
import java.util.concurrent.CopyOnWriteArrayList

/**
 * The codecs LatentJam decodes itself on Android, in place of the platform:
 * - Apple Lossless (ALAC), for which Android has no decoder (issue #34). Without one, Media3 selects no audio
 *   renderer for an ALAC track and plays the file silently with its clock running.
 * - AAC, whose system decoder on older Android versions replaces frames of ordinary files with silence (issue #47).
 *
 * Rather than adding a second audio renderer beside the stock one, which carries the crossfade and loudness
 * bookkeeping, such a track is decoded as it is read: it reaches the player as raw PCM, which the stock renderer
 * plays like any other track.
 */
@OptIn(UnstableApi::class)
internal class DecodedPcmExtractorsFactory(
    private val inner: ExtractorsFactory = DefaultExtractorsFactory(),
    private val meter: PcmMeter? = null,
) : ExtractorsFactory {
    override fun createExtractors(): Array<Extractor> = inner.createExtractors().wrap()

    override fun createExtractors(uri: Uri, responseHeaders: Map<String, List<String>>): Array<Extractor> =
        inner.createExtractors(uri, responseHeaders).wrap(uri.toString())

    override fun experimentalSetTextTrackTranscodingEnabled(enabled: Boolean): ExtractorsFactory =
        DecodedPcmExtractorsFactory(inner.experimentalSetTextTrackTranscodingEnabled(enabled), meter)

    override fun setSubtitleParserFactory(factory: SubtitleParser.Factory): ExtractorsFactory =
        DecodedPcmExtractorsFactory(inner.setSubtitleParserFactory(factory), meter)

    override fun experimentalSetCodecsToParseWithinGopSampleDependencies(codecs: Int): ExtractorsFactory =
        DecodedPcmExtractorsFactory(inner.experimentalSetCodecsToParseWithinGopSampleDependencies(codecs), meter)

    private fun Array<Extractor>.wrap(uri: String? = null): Array<Extractor> =
        Array(size) { DecodedPcmExtractor(this[it], meter, uri?.let(::StatedLengthCheck)) }
}

/** How much PCM a file's tracks have put in the queue so far. Written and read on the loading thread only. */
internal class PcmMeter {
    var bytes = 0L
}

/** [inner], with every ALAC and AAC track it outputs decoded to PCM. */
@OptIn(UnstableApi::class)
internal class DecodedPcmExtractor(
    private val inner: Extractor,
    private val meter: PcmMeter? = null,
    private val length: StatedLengthCheck? = null,
) : Extractor {
    // Read by the seek map on the playback thread while the loading thread adds tracks.
    private val tracks = CopyOnWriteArrayList<DecodedPcmTrackOutput>()

    /** How far before a seek's target reading starts, for the decoder to be settled when it gets there. */
    private fun seekWarmUpUs(): Long = tracks.maxOfOrNull { it.seekWarmUpUs } ?: 0L

    override fun sniff(input: ExtractorInput): Boolean = inner.sniff(input)
    override fun getSniffFailureDetails(): List<SniffFailure> = inner.sniffFailureDetails

    override fun init(output: ExtractorOutput) {
        inner.init(object : ExtractorOutput {
            override fun track(id: Int, type: Int): TrackOutput {
                val track = output.track(id, type)
                if (type != C.TRACK_TYPE_AUDIO && type != C.TRACK_TYPE_UNKNOWN) return track
                return DecodedPcmTrackOutput(track, meter, length).also(tracks::add)
            }

            override fun endTracks() = output.endTracks()
            override fun seekMap(seekMap: SeekMap) {
                length?.stated(seekMap.durationUs)
                output.seekMap(WarmUpSeekMap(seekMap))
            }
        })
    }

    override fun read(input: ExtractorInput, seekPosition: PositionHolder): Int = inner.read(input, seekPosition)

    override fun seek(position: Long, timeUs: Long) {
        length?.sought(timeUs)
        // Bytes of a packet cut off by the seek never get their metadata; drop them, and the decoder's history
        // of the signal before the seek with them.
        tracks.forEach(DecodedPcmTrackOutput::discardPending)
        val warmUpUs = seekWarmUpUs()
        if (warmUpUs <= 0 || timeUs <= 0) return inner.seek(position, timeUs)
        // A decoder that starts in the middle of a stream is not settled at once: the first AAC frame lacks the
        // half it shares with the one before, and the high band of HE-AAC stays silent until the stream's next
        // header. Reading starts earlier by the warm-up, and what is decoded before the target is not passed on.
        tracks.forEach { it.dropBefore(timeUs) }
        inner.seek(position, maxOf(0L, timeUs - warmUpUs))
    }

    /** [inner], with every position moved back by the warm-up, as [seek] moves its time. */
    private inner class WarmUpSeekMap(private val inner: SeekMap) : SeekMap {
        override fun isSeekable(): Boolean = inner.isSeekable
        override fun getDurationUs(): Long = inner.durationUs
        override fun getSeekPoints(timeUs: Long): SeekMap.SeekPoints {
            val warmUpUs = seekWarmUpUs()
            return inner.getSeekPoints(if (warmUpUs <= 0 || timeUs <= 0) timeUs else maxOf(0L, timeUs - warmUpUs))
        }
    }

    override fun release() {
        length?.released()
        tracks.forEach(DecodedPcmTrackOutput::release)
        tracks.clear()
        inner.release()
    }

    override fun getUnderlyingImplementation(): Extractor = inner.underlyingImplementation
}

/** One track's decoder: a packet of the container in, interleaved little-endian PCM out. */
internal interface PacketPcmDecoder : AutoCloseable {
    val channels: Int
    val sampleRate: Int
    val pcmEncoding: Int

    /**
     * False while [channels] and [sampleRate] may still change with the first packet: an AAC stream may carry its
     * high band (SBR) and its second channel (parametric stereo) without its configuration saying so.
     */
    val formatKnown: Boolean get() = true

    /** The most bytes one packet decodes to. */
    val maxOutputBytes: Int

    /** The most bytes one packet of the stream can have. */
    val maxPacketBytes: Int

    /** [damaged]: the packet could not be read, and the bytes are a frame of silence in its place. */
    class Pcm(val bytes: ByteArray, val length: Int, val damaged: Boolean = false)

    /** The PCM of the packet at [offset] in [source], or null when it cannot be decoded. */
    fun decode(source: ByteArray, offset: Int, length: Int): Pcm?

    /** Forgets the signal before a seek. */
    fun reset() = Unit

    /**
     * Samples, at the output rate, by which the decoder's own filters delay the sound. The priming a container
     * names is the encoder's and does not count it.
     */
    val ownDelay: Int get() = 0

    /**
     * How much of the stream before a seek's target has to be decoded for the sound at the target to be that of a
     * straight decode. The same from the moment the decoder is opened.
     */
    val seekWarmUpUs: Long get() = 0
}

/**
 * Passes everything through, except that an ALAC or AAC format becomes raw PCM and each of its packets is decoded
 * when its metadata arrives. Packet bytes are held until then: the extractor names a packet's size only
 * in [sampleMetadata], after its data.
 */
@OptIn(UnstableApi::class)
internal class DecodedPcmTrackOutput(
    private val inner: TrackOutput,
    private val meter: PcmMeter? = null,
    private val length: StatedLengthCheck? = null,
) : TrackOutput {
    private var decoder: PacketPcmDecoder? = null

    /** The source's format while the decoder's output format waits for its first packet. */
    private var undeclared: Format? = null

    /** The source's format, until a packet has been decoded: proof that the stream is one the decoder reads. */
    private var unproven: Format? = null

    /** The packets that could not be decoded while [unproven], kept for the platform's decoder. */
    private val held = ArrayList<HeldPacket>()

    private class HeldPacket(val bytes: ByteArray, val timeUs: Long, val flags: Int)

    /** The warm-up of this track's decoder, 0 without one. Read on the playback thread too. */
    @Volatile
    var seekWarmUpUs: Long = 0L
        private set

    /** After a seek: PCM that ends at or before this time is warm-up and is not passed on. */
    private var dropBeforeUs = C.TIME_UNSET

    /** The track's length as its container states it. */
    private var durationUs = C.TIME_UNSET

    /** Whether the container names samples to cut off the end: its length is then the one after the cut. */
    private var cutAtEnd = false

    fun dropBefore(timeUs: Long) {
        if (seekWarmUpUs > 0) dropBeforeUs = timeUs
    }
    private var pending = ByteArray(0)
    private var pendingLength = 0
    private val scratch = ParsableByteArray()

    override fun format(format: Format) {
        decoder?.close()
        decoder = null
        seekWarmUpUs = 0
        undeclared = null
        unproven = null
        held.clear()
        val opened = open(format)
        if (opened == null) {
            // Not ours, or an unreadable configuration: passed on unchanged, to the platform's decoder if it has one.
            inner.format(format)
            return
        }
        decoder = opened
        seekWarmUpUs = opened.seekWarmUpUs
        unproven = format
        cutAtEnd = format.encoderPadding > 0
        if (opened.formatKnown) inner.format(pcmFormat(format, opened)) else undeclared = format
    }

    private fun open(format: Format): PacketPcmDecoder? {
        val configuration = format.initializationData.firstOrNull() ?: return null
        return when (format.sampleMimeType) {
            MimeTypes.AUDIO_ALAC -> {
                val opened = AlacPacketDecoder.open(configuration) ?: return null
                // Apple orders surround as C L R Ls Rs LFE, Android as FL FR FC LFE BL BR: decoded here every channel
                // would play on the wrong speaker. Left to the platform's decoder, where the device has one.
                if (opened.channels > 2) opened.close().let { null } else opened
            }
            // Mono and stereo AAC-LC, with or without SBR and parametric stereo. Any other AAC opens no decoder.
            MimeTypes.AUDIO_AAC -> AacPacketDecoder.open(configuration)
            else -> null
        }
    }

    private fun pcmFormat(source: Format, decoder: PacketPcmDecoder): Format {
        val builder = source.buildUpon()
            .setSampleMimeType(MimeTypes.AUDIO_RAW)
            .setCodecs(null)
            .setInitializationData(null)
            .setPcmEncoding(decoder.pcmEncoding)
            .setChannelCount(decoder.channels)
            .setSampleRate(decoder.sampleRate)
            .setMaxInputSize(decoder.maxOutputBytes)
        // The samples to cut off both ends (the encoder's priming and padding) are counted at the rate the container
        // names. With SBR the decoder gives twice that rate where the configuration did not say so.
        val named = source.sampleRate
        val scale = named > 0 && named != decoder.sampleRate
        fun scaled(count: Int) = if (scale) (count.toLong() * decoder.sampleRate / named).toInt() else count
        var delay = scaled(maxOf(source.encoderDelay, 0))
        var padding = scaled(maxOf(source.encoderPadding, 0))
        // The decoder's own delay moves the sound later by as much: more to cut at the start, less at the end. Only
        // where the container names what to cut; without that every decoded sample plays, as before.
        if (decoder.ownDelay > 0 && (delay > 0 || padding > 0)) {
            delay += decoder.ownDelay
            padding = maxOf(0, padding - decoder.ownDelay)
        }
        if (delay != source.encoderDelay) builder.setEncoderDelay(delay)
        if (padding != source.encoderPadding) builder.setEncoderPadding(padding)
        return builder.build()
    }

    override fun durationUs(durationUs: Long) {
        this.durationUs = durationUs
        inner.durationUs(durationUs)
    }

    override fun sampleData(input: DataReader, length: Int, allowEndOfInput: Boolean, sampleDataPart: Int): Int {
        if (decoder == null) return inner.sampleData(input, length, allowEndOfInput, sampleDataPart)
        ensureRoom(length)
        val read = input.read(pending, pendingLength, length)
        if (read == C.RESULT_END_OF_INPUT) {
            if (allowEndOfInput) return C.RESULT_END_OF_INPUT
            throw java.io.EOFException()
        }
        pendingLength += read
        return read
    }

    override fun sampleData(data: ParsableByteArray, length: Int, sampleDataPart: Int) {
        if (decoder == null) return inner.sampleData(data, length, sampleDataPart)
        ensureRoom(length)
        data.readBytes(pending, pendingLength, length)
        pendingLength += length
    }

    override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?) {
        length?.read(timeUs)
        val decoder = decoder ?: return inner.sampleMetadata(timeUs, flags, size, offset, cryptoData)
        // The packet is the [size] bytes that end [offset] bytes before the newest data.
        val end = pendingLength - offset
        val start = end - size
        if (start < 0 || end < start || cryptoData != null) throw ParserException.createForMalformedContainer("Audio packet", null)
        // An empty sample holds no audio, and is passed over as the platform's decoder passes it.
        val pcm = if (size == 0) null else decoder.decode(pending, start, size)
            ?: throw ParserException.createForMalformedContainer("Undecodable audio packet", null)
        val source = unproven
        if (pcm != null && source != null) {
            if (pcm.damaged) {
                // Nothing of this stream has been decoded yet. A few such packets in a row and it is not a stream this
                // decoder reads, whatever its configuration said: it goes to the platform's, with these packets.
                held += HeldPacket(pending.copyOfRange(start, end), timeUs, flags)
                if (held.size >= TRIAL_PACKETS) {
                    this.decoder = null
                    seekWarmUpUs = 0
                    dropBeforeUs = C.TIME_UNSET
                    decoder.close()
                    unproven = null
                    undeclared = null
                    inner.format(source)
                    for (packet in held) {
                        scratch.reset(packet.bytes, packet.bytes.size)
                        inner.sampleData(scratch, packet.bytes.size, TrackOutput.SAMPLE_DATA_PART_MAIN)
                        inner.sampleMetadata(packet.timeUs, packet.flags, packet.bytes.size, 0, null)
                    }
                    held.clear()
                    // Bytes already read past this packet are the start of the next one.
                    val rest = pendingLength - end
                    if (rest > 0) {
                        scratch.reset(pending.copyOfRange(end, pendingLength), rest)
                        inner.sampleData(scratch, rest, TrackOutput.SAMPLE_DATA_PART_MAIN)
                    }
                }
            } else {
                unproven = null
                held.clear()
            }
        }
        // A damaged packet before the first good one settles nothing and is passed over: the next names the format.
        if (pcm != null && unproven == null && this.decoder != null && decoder.formatKnown) {
            undeclared?.let {
                // The first packet has settled the decoder's sample rate and channels.
                undeclared = null
                inner.format(pcmFormat(it, decoder))
            }
            if (!isWarmUp(timeUs, pcm.length, decoder)) {
                val length = if (pcm.damaged && decoder is AlacPacketDecoder) silenceLength(timeUs, pcm.length, decoder) else pcm.length
                scratch.reset(pcm.bytes, length)
                inner.sampleData(scratch, length, TrackOutput.SAMPLE_DATA_PART_MAIN)
                inner.sampleMetadata(timeUs, flags or C.BUFFER_FLAG_KEY_FRAME, length, 0, null)
                meter?.let { it.bytes += length }
            }
        }
        // Keep only the bytes after the packet: they belong to the next one.
        System.arraycopy(pending, end, pending, 0, pendingLength - end)
        pendingLength -= end
    }

    /** The bytes of silence for a damaged packet at [timeUs]: the last packet may be a short one, and ends with the track. */
    private fun silenceLength(timeUs: Long, pcmBytes: Int, decoder: PacketPcmDecoder): Int {
        val leftUs = durationUs - timeUs
        if (durationUs == C.TIME_UNSET || cutAtEnd || leftUs !in 1..C.MICROS_PER_SECOND * 60) return pcmBytes
        val frames = (leftUs * decoder.sampleRate + C.MICROS_PER_SECOND / 2) / C.MICROS_PER_SECOND
        val bytes = maxOf(frames, 1L) * Util.getPcmFrameSize(decoder.pcmEncoding, decoder.channels)
        return minOf(bytes, pcmBytes.toLong()).toInt()
    }

    /** Whether a packet's PCM ends at or before the target of the last seek. The first that does not ends the warm-up. */
    private fun isWarmUp(timeUs: Long, pcmBytes: Int, decoder: PacketPcmDecoder): Boolean {
        if (dropBeforeUs == C.TIME_UNSET) return false
        val frames = pcmBytes / Util.getPcmFrameSize(decoder.pcmEncoding, decoder.channels)
        val endUs = timeUs + frames * C.MICROS_PER_SECOND / decoder.sampleRate
        if (endUs <= dropBeforeUs) return true
        dropBeforeUs = C.TIME_UNSET
        return false
    }

    fun discardPending() {
        pendingLength = 0
        held.clear()
        dropBeforeUs = C.TIME_UNSET
        decoder?.reset()
    }

    fun release() {
        decoder?.close()
        decoder = null
        seekWarmUpUs = 0
        undeclared = null
        unproven = null
        held.clear()
        pendingLength = 0
    }

    private fun ensureRoom(extra: Int) {
        val needed = pendingLength + extra.toLong()
        // The sample size is the file's claim. No packet is longer than its codec allows, and at most one more is
        // ever waiting behind it: a larger claim is refused before it is allocated.
        val limit = decoder?.let { 2L * it.maxPacketBytes } ?: Long.MAX_VALUE
        if (extra < 0 || needed > limit) throw ParserException.createForMalformedContainer("Audio packet larger than its frame", null)
        if (needed > pending.size) pending = pending.copyOf(maxOf(needed.toInt(), pending.size * 2, 8192))
    }

    private companion object {
        /** Undecodable packets at the start of a stream after which it is handed to the platform's decoder. */
        const val TRIAL_PACKETS = 4
    }
}

/**
 * One track's native ALAC decoder; [decode] returns interleaved little-endian PCM.
 *
 * A packet that cannot be read is null while none has been: nothing shows yet that this is a stream it reads. After a
 * good one it is a frame of silence, marked as damaged, as AAC's is, so that the rest of the track plays on in time.
 */
internal class AlacPacketDecoder private constructor(private var handle: Long) : PacketPcmDecoder {
    val frameLength: Int
    val bitDepth: Int
    override val channels: Int
    override val sampleRate: Int

    init {
        val config = checkNotNull(NativeAlacJni.config(handle))
        frameLength = config[0]
        bitDepth = config[1]
        channels = config[2]
        sampleRate = config[3]
    }

    /** 16-bit stays 16-bit; Apple's decoder packs 20- and 24-bit into three bytes, and 32-bit into four. */
    override val pcmEncoding: Int = when (bitDepth) {
        16 -> C.ENCODING_PCM_16BIT
        20, 24 -> C.ENCODING_PCM_24BIT
        else -> C.ENCODING_PCM_32BIT
    }

    private val bytesPerSample = when (bitDepth) {
        16 -> 2
        20, 24 -> 3
        else -> 4
    }

    override val maxOutputBytes: Int = frameLength * channels * bytesPerSample

    /** A packet is at most its frame stored uncompressed, plus the element header and the end tag. */
    override val maxPacketBytes: Int = maxOutputBytes + PACKET_HEADROOM
    private val output = ByteArray(maxOutputBytes)
    private var input = ByteArray(0)

    /** A packet of the stream has been decoded. */
    private var proven = false

    override fun decode(source: ByteArray, offset: Int, length: Int): PacketPcmDecoder.Pcm? {
        check(handle != 0L) { "ALAC decoder closed" }
        if (length < 1) return null
        if (input.size < length) input = ByteArray(length)
        System.arraycopy(source, offset, input, 0, length)
        val written = NativeAlacJni.decode(handle, input, length, output)
        if (written >= 0) {
            proven = true
            return PacketPcmDecoder.Pcm(output, written)
        }
        if (!proven) return null
        val silence = namedFrames(length) * channels * bytesPerSample
        output.fill(0, 0, silence)
        return PacketPcmDecoder.Pcm(output, silence, damaged = true)
    }

    /**
     * The samples per channel the packet in [input] says it holds, where its header can still be read; else a whole
     * frame. The header: element type (3 bits), instance (4), 12 zero bits, whether a count follows (1), the bytes
     * shifted off (2), whether it is uncompressed (1), the count (32).
     */
    private fun namedFrames(length: Int): Int {
        if (length < 7) return frameLength
        fun byte(at: Int) = input[at].toLong() and 255
        val header = (byte(0) shl 16) or (byte(1) shl 8) or byte(2)
        val type = (header shr 21).toInt()
        val audio = type == 0 || type == 1 || type == 3 // one channel, a pair, the low-frequency channel
        if (!audio || (header shr 5) and 0xFFF != 0L || (header shr 4) and 1 == 0L) return frameLength
        val count = ((header and 1) shl 31) or (byte(3) shl 23) or (byte(4) shl 15) or (byte(5) shl 7) or (byte(6) shr 1)
        return if (count in 1..frameLength.toLong()) count.toInt() else frameLength
    }

    override fun close() {
        if (handle != 0L) NativeAlacJni.destroy(handle)
        handle = 0
    }

    companion object {
        const val PACKET_HEADROOM = 1024

        /** A decoder for [cookie] (the track's ALAC configuration, as the container stores it), or null. */
        fun open(cookie: ByteArray): AlacPacketDecoder? {
            val handle = NativeAlacJni.create(cookie)
            return if (handle == 0L) null else AlacPacketDecoder(handle)
        }
    }
}

internal object NativeAlacJni {
    init {
        val host = System.getProperty("latentjam.eq.hostLibrary")
        if (host != null) System.load(host) else System.loadLibrary("lj_equalizer")
    }
    external fun create(cookie: ByteArray): Long
    external fun config(handle: Long): IntArray?
    external fun decode(handle: Long, input: ByteArray, length: Int, output: ByteArray): Int
    external fun destroy(handle: Long)
}
