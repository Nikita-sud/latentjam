/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.setValue

/**
 * A cover picked for writing into tags (spec §3.4, §6.4). [Picked.reference] names a file in the
 * app's private `tag-covers` directory: saveable across rotation, read as bytes when the save starts.
 */
internal sealed interface TagCoverPick {
    data class Picked(val reference: String) : TagCoverPick
    data object Cancelled : TagCoverPick
    data object Failed : TagCoverPick
}

/**
 * The cover pick of an editor that can be cancelled without closing its sheet. The picker reports to the sheet, not to
 * the edit that asked: a photo that arrived after Cancel landed in the form the next edit starts from, ready to be
 * written over the file's own cover. A pick is therefore dropped with its edit ([editLeft]). [picking] stays up until
 * the picker reports, because it refuses a second pick while the first is at work.
 */
internal class EditCoverPick(dropped: Boolean = false) {
    /** From "Replace" until the picker reports back, whether the pick is still wanted or not. */
    var picking by mutableStateOf(false)
        private set

    /** The edit that asked was cancelled. Saved, as Android's picker outlives a recreated screen. */
    private var dropped by mutableStateOf(dropped)

    /** A save has to wait for the image: this edit asked for it. */
    val awaited: Boolean get() = picking && !dropped

    fun begin() {
        picking = true
        dropped = false
    }

    fun editLeft() {
        dropped = true
    }

    /** The picker reported: whether its edit still wants it. If not, a picked file is the caller's to delete. */
    fun reported(): Boolean {
        val wanted = !dropped
        picking = false
        dropped = false
        return wanted
    }

    companion object {
        val Saver: Saver<EditCoverPick, Boolean> = Saver(save = { it.dropped }, restore = { EditCoverPick(dropped = it) })
    }
}

internal const val TAG_COVER_MAX_EDGE = 1000
internal const val TAG_COVER_JPEG_QUALITY = 90
internal const val TAG_COVER_PNG_KEEP_BYTES = 500L * 1024
internal const val TAG_COVER_DIRECTORY = "tag-covers"

/** A picked cover nobody saved (the process died with the editor open) is pruned after this long. */
internal const val TAG_COVER_STALE_MS = 24L * 60 * 60 * 1000

/**
 * A PNG already within 1000×1000 and under 500 KB keeps its picture byte for byte, without the notes it carries
 * ([pngWithoutItsNotes]). Every other image is re-encoded as JPEG q90, which also drops its EXIF, including GPS.
 */
internal fun keepsPickedPng(width: Int, height: Int, byteSize: Long): Boolean =
    width in 1..TAG_COVER_MAX_EDGE && height in 1..TAG_COVER_MAX_EDGE && byteSize in 1 until TAG_COVER_PNG_KEEP_BYTES

/**
 * [bytes] is the picked file read up to [TAG_COVER_PNG_KEEP_BYTES]: it is kept only when it is exactly
 * the [statedSize] the provider promised and still a PNG [keepsPickedPng] accepts, so a provider that
 * under-reports its length can never get an over-limit file stored as it is.
 */
internal fun keepsPickedPngBytes(bytes: ByteArray, statedSize: Long): Boolean {
    if (bytes.size.toLong() != statedSize) return false
    val size = pngSize(bytes) ?: return false
    return keepsPickedPng(size.first, size.second, statedSize)
}

/** The chunks of a PNG that make its picture and its colours; every other one is a note about it. */
private val PNG_PICTURE_CHUNKS = setOf(
    "IHDR", "PLTE", "IDAT", "IEND", "tRNS", "gAMA", "cHRM", "sRGB", "iCCP", "sBIT", "bKGD", "pHYs", "cICP",
    "acTL", "fcTL", "fdAT",
)

/**
 * [png] without the chunks that are not its picture: text (tEXt, zTXt, iTXt: author, software, a description, XMP),
 * the time it was saved, and whatever else an editor left. A small PNG is kept
 * as it was picked, so that its pixels are not encoded twice, and it was kept whole: those notes then went into
 * every audio file the cover was saved to, and from there to whoever the track was shared with. The JPEG path loses
 * them by being encoded again. Null for bytes that cannot be walked chunk by chunk to their end, and for a PNG
 * with EXIF (the place, the camera, and the turn of the picture): such a file is not kept as it is, and takes the
 * other path.
 */
internal fun pngWithoutItsNotes(png: ByteArray): ByteArray? {
    if (pngSize(png) == null) return null
    var at = 8
    var picture = false
    var ended = false
    val kept = ArrayList<IntRange>()
    while (at < png.size) {
        if (ended || png.size - at < 12) return null
        val length = (0 until 4).fold(0L) { value, i -> (value shl 8) or (png[at + i].toLong() and 0xff) }
        val next = at + 12L + length
        if (next > png.size) return null
        val type = png.decodeToString(at + 4, at + 8)
        // EXIF holds camera metadata, GPS, and optional pixel rotation. When the chunk is a valid TIFF header whose
        // IFD0 has upright orientation (absent or 1), strip `eXIf` like any other note and keep the lossless PNG;
        // rotated or unparseable EXIF returns null so the bitmap path applies orientation first.
        if (type == "eXIf" && !exifChunkIsUpright(png, at + 8, (at + 8 + length.toInt()))) return null
        if (type in PNG_PICTURE_CHUNKS) kept += at until next.toInt()
        if (type == "IDAT") picture = true
        if (type == "IEND") ended = true
        at = next.toInt()
    }
    if (!ended || !picture) return null
    if (kept.sumOf { it.last - it.first + 1 } + 8 == png.size) return png
    val out = ByteArray(8 + kept.sumOf { it.last - it.first + 1 })
    png.copyInto(out, 0, 0, 8)
    var to = 8
    for (range in kept) {
        png.copyInto(out, to, range.first, range.last + 1)
        to += range.last - range.first + 1
    }
    return out
}

/**
 * True when the PNG `eXIf` chunk payload at `[start, end)` is a well-formed TIFF header + IFD0 whose Orientation tag
 * (`0x0112`) is either absent or `1` (upright). Any rotated/mirrored orientation (`2..8`) or malformed TIFF structure
 * returns `false` so the caller falls back to full image decoding with EXIF orientation applied.
 */
private fun exifChunkIsUpright(bytes: ByteArray, start: Int, end: Int): Boolean {
    if (start < 0 || end > bytes.size || end - start < 8) return false
    val hasExifPrefix = end - start >= 14 &&
        bytes[start] == 'E'.code.toByte() &&
        bytes[start + 1] == 'x'.code.toByte() &&
        bytes[start + 2] == 'i'.code.toByte() &&
        bytes[start + 3] == 'f'.code.toByte() &&
        bytes[start + 4] == 0.toByte() &&
        bytes[start + 5] == 0.toByte()
    val tiff = if (hasExifPrefix) start + 6 else start
    if (end - tiff < 8) return false
    val littleEndian = when {
        bytes[tiff] == 'I'.code.toByte() && bytes[tiff + 1] == 'I'.code.toByte() &&
            bytes[tiff + 2] == 0x2A.toByte() && bytes[tiff + 3] == 0x00.toByte() -> true
        bytes[tiff] == 'M'.code.toByte() && bytes[tiff + 1] == 'M'.code.toByte() &&
            bytes[tiff + 2] == 0x00.toByte() && bytes[tiff + 3] == 0x2A.toByte() -> false
        else -> return false
    }
    fun u16(pos: Int): Int {
        val b0 = bytes[pos].toInt() and 0xFF
        val b1 = bytes[pos + 1].toInt() and 0xFF
        return if (littleEndian) b0 or (b1 shl 8) else (b0 shl 8) or b1
    }
    fun u32(pos: Int): Long {
        val b0 = bytes[pos].toLong() and 0xFF
        val b1 = bytes[pos + 1].toLong() and 0xFF
        val b2 = bytes[pos + 2].toLong() and 0xFF
        val b3 = bytes[pos + 3].toLong() and 0xFF
        return if (littleEndian) {
            b0 or (b1 shl 8) or (b2 shl 16) or (b3 shl 24)
        } else {
            (b0 shl 24) or (b1 shl 16) or (b2 shl 8) or b3
        }
    }
    val ifdOffset = u32(tiff + 4)
    if (ifdOffset < 8L || ifdOffset > (end - tiff - 2).toLong()) return false
    val ifdPos = tiff + ifdOffset.toInt()
    val entryCount = u16(ifdPos)
    if (ifdPos.toLong() + 2L + entryCount.toLong() * 12L + 4L > end.toLong()) return false
    for (i in 0 until entryCount) {
        val entry = ifdPos + 2 + i * 12
        val tag = u16(entry)
        if (tag == 0x0112) {
            val fieldType = u16(entry + 2)
            val count = u32(entry + 4)
            val orientation = when {
                fieldType == 3 && count == 1L -> u16(entry + 8).toLong()
                fieldType == 4 && count == 1L -> u32(entry + 8)
                else -> return false
            }
            if (orientation != 1L) return false
        }
    }
    return true
}

private val TAG_COVER_REFERENCE = Regex("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\\.(jpg|png)")

internal fun isTagCoverReference(reference: String?): Boolean = reference != null && TAG_COVER_REFERENCE.matches(reference)

internal fun tagCoverMime(reference: String): String = if (reference.endsWith(".png")) "image/png" else "image/jpeg"

/** What a platform's system picker reports; each picker maps it to its own result type. */
internal sealed interface CoverPickOutcome {
    data class Picked(val reference: String) : CoverPickOutcome
    data object Cancelled : CoverPickOutcome
    data object Failed : CoverPickOutcome
}

/** Opens the system photo picker on explicit invocation; results arrive on the UI thread. */
@Composable
internal expect fun rememberTagCoverPicker(onResult: (TagCoverPick) -> Unit): () -> Unit

/** The picked cover's bytes, or null when the reference is not one or its file is gone. */
internal expect suspend fun readTagCover(reference: String): ByteArray?

internal expect suspend fun deleteTagCover(reference: String)

/** A URI the image loader can show the picked cover from. */
internal expect fun tagCoverUri(reference: String): String?
