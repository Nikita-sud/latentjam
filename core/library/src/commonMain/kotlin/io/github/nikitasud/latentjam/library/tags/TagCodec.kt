/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * One container format's tags: read them, and plan the smallest safe write of an edit.
 *
 * A codec never writes. It reads through [RandomAccessSource] and returns a [WritePlan] that a
 * platform executes — which is what lets the same code run, and be tested, everywhere.
 */
public interface TagCodec {
    /** True when [head] — the first [HEAD_BYTES] bytes, or fewer for a tiny file — is this container. */
    public fun recognizes(head: ByteArray): Boolean

    /** What the file says; a snapshot with [TagSnapshot.refusal] set when it cannot be edited. */
    public fun read(source: RandomAccessSource): TagSnapshot

    public fun plan(source: RandomAccessSource, edits: TagEdits): WritePlan

    /** CRC-32 over exactly the bytes no edit may change (the audio); null when unreadable. */
    public fun audioDigest(source: RandomAccessSource): Long?

    /**
     * Where the audio lies, in file order; null when that cannot be told for certain. An in-place write may touch
     * none of it ([TagCodecs.planSafely]) and must leave it where it was.
     */
    public fun audioRanges(source: RandomAccessSource): List<LongRange>?

    /** An identity for everything the editor does not own, in file order; equal before and after any edit. */
    public fun inventory(source: RandomAccessSource): List<String>

    /**
     * The picture [read]'s [TagSnapshot.cover] describes, as stored; null when there is none or the
     * tags cannot be read. Reads no more than [read] does.
     *
     * A codec holds no size rule of its own: whatever its size, the picture is the one the snapshot
     * names. [TagCodecs.readCover] adds the caller's ceiling to the bytes it hands out.
     */
    public fun readCover(source: RandomAccessSource): CoverPicture?

    public companion object {
        public const val HEAD_BYTES: Int = 64
    }
}

/** Checks that do not depend on the format, run before any format work. */
internal object EditChecks {
    fun refusal(edits: TagEdits): TagRefusal? {
        val cover = edits.cover
        return when {
            !edits.numbersAreValid -> TagRefusal.INVALID_NUMBER
            cover is CoverEdit.Replace && CoverTarget.replacement(cover) == null -> TagRefusal.UNSUPPORTED_IMAGE
            else -> null
        }
    }
}

internal object Digests {
    /** CRC-32 of [length] bytes at [offset], read in chunks; null when the range is not readable. */
    fun crc32(source: RandomAccessSource, offset: Long, length: Long): Long? {
        if (offset < 0 || length < 0 || offset > source.length || length > source.length - offset) return null
        val crc = Crc32()
        var position = offset
        val end = offset + length
        while (position < end) {
            val count = minOf(WritePlans.COPY_CHUNK.toLong(), end - position).toInt()
            val chunk = source.read(position, count) ?: return null
            crc.update(chunk)
            position += count
        }
        return crc.value
    }
}

/** Picks a file's codec from its first bytes. The single entry point for everything outside `tags`. */
public object TagCodecs {
    // ID3 last: an ID3v2 tag in front of FLAC, Ogg or MP4 must reach the ID3 codec, which refuses it.
    private val ALL: List<TagCodec> = listOf(FlacTagCodec, OggTagCodec, Mp4TagCodec, Id3TagCodec)

    public fun forSource(source: RandomAccessSource): TagCodec? {
        if (source.length <= 0) return null
        val head = source.read(0, minOf(source.length, TagCodec.HEAD_BYTES.toLong()).toInt()) ?: return null
        return ALL.firstOrNull { it.recognizes(head) }
    }

    public fun read(source: RandomAccessSource): TagSnapshot? = forSource(source)?.read(source)

    /**
     * The ceiling [readCover] applies by default: the largest cover it hands out to a caller that
     * keeps the bytes. A bigger one is no cover anyone should hold in memory — yet it is still the
     * file's cover: [read] describes it whatever its size, and a caller that truly wants those bytes
     * asks [readCover] for a limit that fits them.
     */
    public const val MAX_COVER_BYTES: Int = 16 shl 20

    /**
     * The file's cover picture, its bytes named by what they probe as; null when the file has none,
     * is no container a codec recognises, or holds one over [maxBytes].
     *
     * [read] and this reader name the same picture — the first one a codec counts as a cover — so
     * [maxBytes] is the only difference between them. [read] hands out no bytes, only the type, size
     * and checksum of a cover of any size; this reader hands out the bytes themselves, which a caller
     * keeps (writes to a cache, hashes, decodes). A null past [maxBytes] therefore means "nothing to
     * hand out at this limit", never "the file has no cover": a caller that must know whether one
     * exists asks [read], whose [TagSnapshot.cover] answers it, and a caller that wants these bytes
     * passes a [maxBytes] that fits the picture the snapshot describes.
     */
    public fun readCover(source: RandomAccessSource, maxBytes: Int = MAX_COVER_BYTES): CoverPicture? {
        val stored = forSource(source)?.readCover(source) ?: return null
        if (stored.bytes.size > maxBytes) return null
        val probed = ImageProbe.probe(stored.bytes)?.mime ?: return stored
        return if (probed == stored.mime) stored else CoverPicture(stored.bytes, probed)
    }

    public fun plan(source: RandomAccessSource, edits: TagEdits): WritePlan =
        forSource(source)?.plan(source, edits) ?: WritePlan.Refused(TagRefusal.UNSUPPORTED_FORMAT)

    /**
     * [TagCodec.plan], where a codec that throws — a plan breaking its own invariants, an index
     * past an array — is a refusal, and so is a patch that would write to or cut off the audio.
     * A codec bug must cost the user an edit, never reach the writer.
     */
    public fun planSafely(codec: TagCodec, source: RandomAccessSource, edits: TagEdits): WritePlan = try {
        val plan = codec.plan(source, edits)
        if (plan is WritePlan.InPlacePatch && !sparesAudio(codec, source, plan)) {
            WritePlan.Refused(TagRefusal.PLAN_INCONSISTENT)
        } else {
            plan
        }
    } catch (_: Exception) {
        WritePlan.Refused(TagRefusal.PLAN_INCONSISTENT)
    }

    private fun sparesAudio(codec: TagCodec, source: RandomAccessSource, plan: WritePlan.InPlacePatch): Boolean {
        val audio = codec.audioRanges(source)?.filterNot { it.isEmpty() } ?: return false
        return audio.all { range ->
            range.last < plan.newLength &&
                plan.writes.none { it.offset <= range.last && it.offset + it.bytes.size > range.first }
        }
    }
}
