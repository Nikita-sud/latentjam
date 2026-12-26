/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.File
import java.io.OutputStream
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger

/**
 * List-sized covers kept on disk as small pictures, so a cover is extracted from its audio file once
 * and every later launch reads a few kilobytes instead of parsing tags and decoding the full
 * embedded picture again. Tracks with no cover leave an empty marker, so scrolling past them does
 * not retry the provider, the embedded picture and the album fallback every time.
 *
 * Keys are the cover URI itself. Track cover URIs carry their album's revision (`?v=…`), so a tag
 * edit, a new embedded picture or an external change gives the cover a new key and the old file
 * simply ages out. Only square, centre-cropped requests up to [MAX_CACHED_PX] are kept: list rows,
 * grid cards, the mini player. The large player cover is still decoded fresh at full size.
 */
internal class CoverThumbCache(context: Context) {
    private val directory = File(context.cacheDir, DIRECTORY).apply { mkdirs() }
    private val writes = AtomicInteger()

    /** The bucket a request of [size] px is stored at, or null when it is not cached. */
    fun bucketFor(width: Int, height: Int, crop: Boolean): Int? {
        if (!crop || width != height) return null
        return BUCKETS.firstOrNull { it >= width }
    }

    sealed interface Lookup {
        data class Hit(val bitmap: Bitmap) : Lookup
        data object Missing : Lookup
        data object Unknown : Lookup
    }

    /** A stored cover decoded straight to [target] px, the "no cover" marker, or nothing yet. */
    fun read(uri: String, bucket: Int, target: Int): Lookup {
        val file = fileFor(uri, bucket)
        if (!file.exists()) return if (markerIsFresh(uri)) Lookup.Missing else Lookup.Unknown
        val stored = BitmapFactory.decodeFile(file.path)
        if (stored == null) {
            file.delete()
            return Lookup.Unknown
        }
        touch(file)
        // A small source picture is stored at its own size, never enlarged to the bucket.
        return Lookup.Hit(stored.scaledDownTo(target))
    }

    /** Stores [bitmap], decoded at [bucket] px or smaller. */
    fun write(uri: String, bucket: Int, bitmap: Bitmap) {
        // JPEG has no transparency: what was see-through at the first showing came back black. The name says .jpg
        // either way; what a file holds is read from its first bytes.
        @Suppress("DEPRECATION") // The lossy form of WebP under the name Android 7 to 10 know.
        val format = if (bitmap.hasAlpha()) Bitmap.CompressFormat.WEBP else Bitmap.CompressFormat.JPEG
        val stored = writeCoverThumb(fileFor(uri, bucket)) { bitmap.compress(format, QUALITY, it) }
        if (stored) markerFor(uri).delete()
        afterWrite()
    }

    fun markMissing(uri: String) {
        runCatching {
            val marker = markerFor(uri)
            // A fresh time on every miss: the day of grace counts from the latest failure.
            if (!marker.createNewFile()) marker.setLastModified(System.currentTimeMillis())
        }
        afterWrite()
    }

    private fun Bitmap.scaledDownTo(target: Int): Bitmap {
        val (toWidth, toHeight) = coverThumbSize(width, height, target) ?: return this
        val scaled = Bitmap.createScaledBitmap(this, toWidth, toHeight, true)
        if (scaled !== this) recycle()
        return scaled
    }

    /** [bitmap] with its short side at no more than [target] px, for the memory cache. */
    fun fit(bitmap: Bitmap, target: Int): Bitmap = bitmap.scaledDownTo(target)

    private fun fileFor(uri: String, bucket: Int) = File(directory, "${digest(uri)}-$bucket.jpg")

    private fun markerFor(uri: String) = File(directory, "${digest(uri)}$MARKER_SUFFIX")

    /**
     * "No cover" is remembered for a day only. A read can fail for reasons that pass with the URI
     * unchanged — an SD card unmounted, a provider thumbnail not generated yet, a folder.jpg added
     * without retagging — and a permanent marker would hide that cover for good.
     */
    private fun markerIsFresh(uri: String): Boolean {
        val marker = markerFor(uri)
        if (!marker.exists()) return false
        if (System.currentTimeMillis() - marker.lastModified() <= MISSING_TTL_MS) return true
        marker.delete()
        return false
    }

    /** Least-recently-used order without a write per scroll: refresh a file's time once a day. */
    private fun touch(file: File) {
        val now = System.currentTimeMillis()
        if (now - file.lastModified() > TOUCH_INTERVAL_MS) file.setLastModified(now)
    }

    private fun afterWrite() {
        if (writes.incrementAndGet() % PRUNE_EVERY != 0) return
        pruneCoverThumbs(directory, System.currentTimeMillis(), MAX_BYTES, MISSING_TTL_MS)
    }

    private fun digest(uri: String): String =
        MessageDigest.getInstance("SHA-1").digest(uri.toByteArray()).joinToString("") {
            (it.toInt() and 0xff).toString(16).padStart(2, '0')
        }

    companion object {
        /** A new name whenever the picture chosen for an unchanged song can differ from the stored one. */
        private const val DIRECTORY = "cover_thumbs_2"
        private const val OLD_DIRECTORY = "cover_thumbs"
        private val BUCKETS = listOf(128, 256, 512)
        const val MAX_CACHED_PX = 512
        private const val QUALITY = 90
        private const val MAX_BYTES = 64L * 1024 * 1024
        private const val PRUNE_EVERY = 64
        private const val TOUCH_INTERVAL_MS = 24L * 60 * 60 * 1000
        private const val MISSING_TTL_MS = 24L * 60 * 60 * 1000

        @Volatile private var instance: CoverThumbCache? = null

        fun get(context: Context): CoverThumbCache =
            instance ?: synchronized(this) {
                instance ?: CoverThumbCache(context.applicationContext).also {
                    instance = it
                    File(context.cacheDir, OLD_DIRECTORY).deleteRecursively()
                }
            }
    }
}

private const val MARKER_SUFFIX = ".none"
private const val PARTIAL_SUFFIX = ".part"

/** Far longer than a thumbnail takes to write: an older partial file is of a process that ended meanwhile. */
private const val STALE_PARTIAL_MS = 60L * 60 * 1000

/**
 * The size a cover of [width] by [height] is scaled down to for a square of [target] px cut from its middle: its
 * short side becomes [target], so nothing of the square is enlarged again. Null when it is small enough as it is.
 */
internal fun coverThumbSize(width: Int, height: Int, target: Int): Pair<Int, Int>? {
    val short = minOf(width, height)
    if (short <= target || target <= 0) return null
    return (width.toLong() * target / short).toInt() to (height.toLong() * target / short).toInt()
}

/**
 * Stores what [write] produces as [file]; false when it could not. Written beside it and renamed into place, so a
 * crash mid-write leaves no half file to serve, and under a name of its own: a list row and the mini player may store
 * one cover at the same time, and through a shared name one put the other's half-written picture into place.
 */
internal fun writeCoverThumb(file: File, write: (OutputStream) -> Boolean): Boolean {
    val partial = File(file.parentFile, "${file.name}.${UUID.randomUUID()}$PARTIAL_SUFFIX")
    val written = runCatching { partial.outputStream().use(write) }.getOrDefault(false)
    if (written && partial.renameTo(file)) return true
    partial.delete()
    return false
}

/**
 * Tidies the cover cache in [directory]: first every "no cover" marker older than [markerTtlMs] and every
 * file a writer left unfinished, then, while what is
 * left weighs more than [maxBytes], the files unused longest until it is back at four fifths of that.
 *
 * A marker is only ever read under the locator it was made for, and a locator that changed (a new revision) is never
 * asked again. Markers are empty files, so the size bound never reached them either: each one stayed for good.
 */
internal fun pruneCoverThumbs(directory: File, now: Long, maxBytes: Long, markerTtlMs: Long) {
    pruneCoverThumbs(directory.listFiles()?.filter { it.isFile } ?: return, now, maxBytes, markerTtlMs)
}

/**
 * The same over [files]. Each file's time and size are read once, before anything is ordered: other threads touch,
 * write and prune these files meanwhile, and a time read anew at every comparison is an order that changes under
 * the sort, which then throws or picks the wrong files.
 */
internal fun pruneCoverThumbs(files: List<File>, now: Long, maxBytes: Long, markerTtlMs: Long) {
    class Seen(val file: File, val modified: Long, val bytes: Long)
    val kept = files.mapNotNull { file ->
        val modified = file.lastModified()
        val expired = when {
            file.name.endsWith(MARKER_SUFFIX) -> now - modified > markerTtlMs
            file.name.endsWith(PARTIAL_SUFFIX) -> now - modified > STALE_PARTIAL_MS
            else -> false
        }
        if (expired && file.delete()) null
        else Seen(file, modified, file.length())
    }
    var total = kept.sumOf { it.bytes }
    if (total <= maxBytes) return
    for (seen in kept.sortedBy { it.modified }) {
        if (total <= maxBytes * 8 / 10) break
        total -= seen.bytes
        seen.file.delete()
    }
}
