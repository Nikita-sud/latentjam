/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import java.io.ByteArrayOutputStream
import kotlin.test.assertEquals

// What the tests of the decoding extractor wrapper share: an extractor run over bytes in memory, and outputs that
// keep what was written to them.

/** Runs [extractor] over [bytes] to the end of input. */
internal fun runExtractor(extractor: Extractor, bytes: ByteArray, output: Capture) {
    extractor.init(output)
    readToEnd(extractor, bytes, 0L)
    extractor.release()
}

/** Reads [bytes] from [start] to the end of input, following the seeks the extractor asks for. */
internal fun readToEnd(extractor: Extractor, bytes: ByteArray, start: Long) {
    var position = start
    val holder = PositionHolder()
    while (true) {
        val input = DefaultExtractorInput(ArrayReader(bytes, position.toInt()), position, bytes.size.toLong())
        var result: Int
        do {
            result = extractor.read(input, holder)
        } while (result == Extractor.RESULT_CONTINUE)
        if (result == Extractor.RESULT_END_OF_INPUT) break
        position = holder.position
    }
}

internal class ArrayReader(private val bytes: ByteArray, private var position: Int) : DataReader {
    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (position >= bytes.size) return C.RESULT_END_OF_INPUT
        val count = minOf(length, bytes.size - position)
        System.arraycopy(bytes, position, buffer, offset, count)
        position += count
        return count
    }
}

internal class Capture : ExtractorOutput {
    val tracks = LinkedHashMap<Int, Track>()
    override fun track(id: Int, type: Int): TrackOutput = tracks.getOrPut(id) { Track() }
    override fun endTracks() = Unit
    var seekMap: SeekMap? = null
    override fun seekMap(seekMap: SeekMap) {
        this.seekMap = seekMap
    }
}

internal class Track : TrackOutput {
    var format: Format? = null
    val data = ByteArrayOutputStream()
    private val sizes = ArrayList<Int>()

    /** The time of each sample, in the order written. */
    val times = ArrayList<Long>()

    override fun format(format: Format) {
        this.format = format
    }

    override fun sampleData(input: DataReader, length: Int, allowEndOfInput: Boolean, sampleDataPart: Int): Int {
        val buffer = ByteArray(length)
        val read = input.read(buffer, 0, length)
        if (read == C.RESULT_END_OF_INPUT) return read
        data.write(buffer, 0, read)
        return read
    }

    override fun sampleData(data: ParsableByteArray, length: Int, sampleDataPart: Int) {
        val buffer = ByteArray(length)
        data.readBytes(buffer, 0, length)
        this.data.write(buffer)
    }

    override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?) {
        assertEquals(0, offset)
        sizes += size
        times += timeUs
    }

    /** Forgets what was written, as a seek empties the player's queue. */
    fun clear() {
        data.reset()
        sizes.clear()
        times.clear()
    }

    /** The samples, cut from the written bytes by their sizes. */
    fun samples(): List<ByteArray> {
        val all = data.toByteArray()
        var at = 0
        return sizes.map { size -> all.copyOfRange(at, at + size).also { at += size } }
    }
}
