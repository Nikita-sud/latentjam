/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * Writes the file in [source] to [sink] with [edits] applied, byte for byte what saving the edit into the file
 * itself would leave. The source is only read, so this is how a file that is not in its place yet (an import still
 * being staged) gets its tags on the way there.
 *
 * False, with nothing written, when no codec knows the container or its codec refuses the edit: the caller still has
 * the untouched source to copy. A source that turns out truncated while it is being read throws
 * [StreamRefusedException], after which whatever [sink] received is to be thrown away.
 */
public fun writeEditedCopy(source: RandomAccessSource, edits: TagEdits, sink: ByteSink): Boolean {
    val codec = TagCodecs.forSource(source) ?: return false
    return when (val plan = TagCodecs.planSafely(codec, source, edits)) {
        is WritePlan.Refused -> false
        WritePlan.NoChange -> {
            copyRange(source, 0, source.length, sink)
            true
        }
        is WritePlan.InPlacePatch -> streamPatched(source, plan, sink)
        is WritePlan.StreamingRewrite -> {
            WritePlans.stream(source, plan, sink)
            true
        }
    }
}

/**
 * The file [plan] would leave of [source], written front to back: its writes in file order, the source between
 * them, zeros where the file grows past what either holds (as a file extended in place reads). False, with nothing
 * written, when two writes overlap, which no codec plans and which has no single reading in a stream.
 */
internal fun streamPatched(source: RandomAccessSource, plan: WritePlan.InPlacePatch, sink: ByteSink): Boolean {
    val writes = plan.writes.filter { it.bytes.isNotEmpty() }.sortedBy { it.offset }
    for (index in 1 until writes.size) {
        if (writes[index].offset < writes[index - 1].offset + writes[index - 1].bytes.size) return false
    }
    var position = 0L
    for (write in writes) {
        fillTo(source, position, write.offset, sink)
        sink.write(write.bytes)
        position = write.offset + write.bytes.size
    }
    fillTo(source, position, plan.newLength, sink)
    return true
}

/** Bytes [from] until [until] of the patched file where no write lands: the source's, then zeros past its end. */
private fun fillTo(source: RandomAccessSource, from: Long, until: Long, sink: ByteSink) {
    val sourceEnd = minOf(until, source.length)
    if (sourceEnd > from) copyRange(source, from, sourceEnd - from, sink)
    var zeros = until - maxOf(from, sourceEnd)
    if (zeros <= 0) return
    val chunk = ByteArray(minOf(zeros, WritePlans.COPY_CHUNK.toLong()).toInt())
    while (zeros > 0) {
        val count = minOf(zeros, chunk.size.toLong()).toInt()
        sink.write(chunk, 0, count)
        zeros -= count
    }
}

private fun copyRange(source: RandomAccessSource, offset: Long, length: Long, sink: ByteSink) {
    var position = offset
    val end = offset + length
    while (position < end) {
        val count = minOf(WritePlans.COPY_CHUNK.toLong(), end - position).toInt()
        val chunk = source.read(position, count) ?: throw StreamRefusedException(TagRefusal.TRUNCATED)
        sink.write(chunk)
        position += count
    }
}
