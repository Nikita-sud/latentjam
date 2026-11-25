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
 * What says two files hold the same bytes: the exact size, and 16 bytes of a SHA-256 over the size and three slices
 * of the file ([SLICE] bytes at its start, its middle and its end; all of it when it is no longer than the three).
 * Evidence for following a file that carries no MusicBrainz id, never an id itself. A retag changes it, like any
 * other change to the first, middle or last slice or to the size.
 *
 * Two files with one mark are the same file for every practical purpose. Two different pieces of music would need
 * the same number of bytes and the same bytes in all three places: uncompressed audio that is digital silence at
 * its start, exact middle and end, and as long to the sample, is the one such case there is.
 */
internal data class ContentMark(val size: Long, val high: Long, val low: Long) {
    companion object {
        /** A file with no bytes in it: read, and evidence of nothing. */
        val NONE = ContentMark(0, 0, 0)

        const val SLICE = 64 * 1024
    }
}

/** [source]'s mark, [ContentMark.NONE] for an empty file; an IOException when a slice cannot be read. */
internal fun contentMarkOf(source: RandomAccessSource): ContentMark {
    val size = source.length
    if (size <= 0) return ContentMark.NONE
    val digest = MessageDigest.getInstance("SHA-256")
    digest.update(MARK_DOMAIN)
    digest.update(ByteBuffer.allocate(Long.SIZE_BYTES).putLong(size).array())
    fun slice(offset: Long, count: Int) {
        val bytes = source.read(offset, count)
        if (bytes == null || bytes.size != count) throw IOException("Could not read the file for its content mark")
        digest.update(bytes)
    }
    val slice = ContentMark.SLICE
    if (size <= 3L * slice) {
        slice(0, size.toInt())
    } else {
        slice(0, slice)
        slice((size - slice) / 2, slice)
        slice(size - slice, slice)
    }
    val bytes = ByteBuffer.wrap(digest.digest())
    return ContentMark(size, bytes.getLong(), bytes.getLong())
}

/** Sets these digests apart from any other SHA-256 of the same bytes. */
private val MARK_DOMAIN = "latentjam-content-mark-v1".encodeToByteArray()

/**
 * What one opening of a file found: its [mark] (null when it could not be read) and, when they were asked for, its
 * identity [tags] (null when they could not be read, with what stopped the read in [tagsFailure]). The two fail
 * apart: a file whose tags the reader gives up on still has bytes to mark.
 */
internal class FileEvidence(val mark: ContentMark?, val tags: TrackIdentityTags?, val tagsFailure: Throwable? = null)

/**
 * [FileEvidence] from two reads of one open file. A [mark] that fails is unknown, whatever stopped it; what stops
 * [tags] is kept for the registry, which treats a file too large to read differently in a scan and in the
 * background pass. A null [tags] is "not asked for".
 */
internal fun fileEvidence(mark: () -> ContentMark?, tags: (() -> TrackIdentityTags?)?): FileEvidence {
    val marked = try {
        mark()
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
