/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import java.io.IOException
import java.nio.ByteBuffer
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException

/**
 * What a file's bytes say of it without reading them all: its exact size, and 16 bytes of a SHA-256 over the size
 * and [SLICES] slices of [SLICE] bytes spread evenly from its start to its end (all of it when it is no longer than
 * the slices together). Evidence for following a file that carries no MusicBrainz id. Never an id, and never proof.
 *
 * Equal marks mean equal size and equal bytes at the sampled places, and nothing more: two files that differ only
 * between those places have one mark. For compressed audio of different content that is not expected, since the
 * bytes of every frame follow from the sound and two different recordings rarely come to the same size; it is not
 * excluded either (two encodes at a constant bitrate of takes that differ in one short passage). So a mark only
 * ever counts under the registry's vetoes, beside volume, format, length and recording id, and the registry takes
 * the stricter reading wherever a match would give one track's history to another file. A retag changes the mark,
 * like any other change to the size or to a sampled place.
 *
 * Audio that is not compressed has no mark at all ([NONE]). The header of such a container says nothing of the
 * sound, and the size follows from the length alone, so different music as long to the sample is as large to the
 * byte and can agree at every sampled place: two bounces of one mix, a clean and an explicit edit, click tracks at
 * two tempos (two 60-second 16-bit stereo WAV files of 10,584,044 bytes had one mark under the scheme of three
 * slices). Such files are not followed by their content, as before marks existed. They are told by their first
 * bytes, never by their names ([holdsUncompressedAudio]): RIFF, RIFX, RF64 and BW64 of type WAVE, AIFF and AIFF-C,
 * Sun .au, DSD as DSF or DFF, and CAF unless its description names a format that is compressed. All of WAVE, AIFF-C
 * and .au are left out, also the few that hold compressed sound: telling them apart is not worth a wrong match.
 */
internal data class ContentMark(val size: Long, val high: Long, val low: Long) {
    companion object {
        /**
         * A file that was read and has no mark: one with no bytes in it, or uncompressed audio. Evidence of
         * nothing, and no reason to open the file again while it does not change.
         */
        val NONE = ContentMark(0, 0, 0)

        /** 8 x 32 KiB: a quarter of a megabyte a file, whatever its size, in eight reads. */
        const val SLICE = 32 * 1024
        const val SLICES = 8
    }
}

/**
 * [source]'s mark, [ContentMark.NONE] for an empty file and for uncompressed audio (of which only the first slice
 * is read); an IOException when a slice cannot be read.
 */
internal fun contentMarkOf(source: RandomAccessSource): ContentMark {
    val size = source.length
    if (size <= 0) return ContentMark.NONE
    val digest = MessageDigest.getInstance("SHA-256")
    digest.update(MARK_DOMAIN)
    digest.update(ByteBuffer.allocate(Long.SIZE_BYTES).putLong(size).array())
    fun slice(offset: Long, count: Int): ByteArray {
        val bytes = source.read(offset, count)
        if (bytes == null || bytes.size != count) throw IOException("Could not read the file for its content mark")
        digest.update(bytes)
        return bytes
    }
    val slice = ContentMark.SLICE
    val slices = ContentMark.SLICES
    if (size <= slices.toLong() * slice) {
        if (holdsUncompressedAudio(slice(0, size.toInt()))) return ContentMark.NONE
    } else {
        if (holdsUncompressedAudio(slice(0, slice))) return ContentMark.NONE
        // The first at the start, the last at the end, the others at even steps between: none overlaps another.
        for (index in 1 until slices) slice((size - slice) * index / (slices - 1), slice)
    }
    val bytes = ByteBuffer.wrap(digest.digest())
    return ContentMark(size, bytes.getLong(), bytes.getLong())
}

/**
 * Whether a file that begins with [head] is a container of audio that is not compressed (see [ContentMark]), by
 * the container's own first bytes. A file that only resembles one (a RIFF that is not WAVE) is not.
 */
internal fun holdsUncompressedAudio(head: ByteArray): Boolean {
    fun at(offset: Int, magic: String): Boolean {
        if (head.size < offset + magic.length) return false
        for (index in magic.indices) if (head[offset + index] != magic[index].code.toByte()) return false
        return true
    }
    return when {
        // RIFF, the same with the other byte order, and its two 64-bit forms.
        at(0, "RIFF") || at(0, "RIFX") || at(0, "RF64") || at(0, "BW64") -> at(8, "WAVE")
        at(0, "FORM") -> at(8, "AIFF") || at(8, "AIFC")
        at(0, ".snd") -> true
        // DSD is one bit a sample, uncompressed: DSF, and DFF (FRM8, a size, then DSD).
        at(0, "DSD ") || at(0, "FRM8") -> true
        // A CAF file's first chunk describes its audio: 8 bytes of file header, 12 of chunk header, the sample rate
        // as 8, then the format. Linear and companded PCM are uncompressed. A file whose description is not where
        // the format puts it is taken for one of them.
        at(0, "caff") -> !at(8, "desc") || head.size < 32 || at(28, "lpcm") || at(28, "ulaw") || at(28, "alaw")
        else -> false
    }
}

/** Sets these digests apart from any other SHA-256 of the same bytes, and from the marks of three slices before. */
private val MARK_DOMAIN = "latentjam-content-mark-v2".encodeToByteArray()

/**
 * What one opening of a file found, of what was asked: its [mark] (null when it could not be read) and its identity
 * [tags] (null when they could not be read, with what stopped the read in [tagsFailure]). The two fail apart: a
 * file whose tags the reader gives up on still has bytes to mark.
 */
internal class FileEvidence(val mark: ContentMark?, val tags: TrackIdentityTags?, val tagsFailure: Throwable? = null)

/**
 * [FileEvidence] from two reads of one open file. A [mark] that fails is unknown, whatever stopped it; what stops
 * [tags] is kept for the registry, which treats a file too large to read differently in a scan and in the
 * background pass. A null [mark] or [tags] is "not asked for".
 */
internal fun fileEvidence(mark: (() -> ContentMark?)?, tags: (() -> TrackIdentityTags?)?): FileEvidence {
    val marked = try {
        mark?.invoke()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        null
    }
    if (tags == null) return FileEvidence(marked, null)
    return try {
        FileEvidence(marked, tags())
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        FileEvidence(marked, null, failure)
    }
}

/**
 * [FileEvidence] of one open file: its content mark when [mark] asks, its identity tags when [tags] asks. What is
 * not asked for is not read: a file opened for its tags alone does not pay for the slices of a mark.
 */
internal fun fileEvidenceOf(
    source: RandomAccessSource,
    mark: Boolean,
    tags: Boolean,
    readTags: (RandomAccessSource) -> TrackIdentityTags? = { identityTagsOf(it) },
): FileEvidence = fileEvidence(
    mark = if (mark) ({ contentMarkOf(source) }) else null,
    tags = if (tags) ({ readTags(source) }) else null,
)
