/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import kotlinx.coroutines.yield

/** A list read in slices. [steadyAt]: the revision its source kept from the first slice to the last, else null. */
internal class SlicedRead<R, V : Any>(val items: List<R>, val steadyAt: V?)

/**
 * Reads a source whose items can only be read on the caller's thread, [slice] of them at a time, and lets that thread
 * do its other work in between: read in one go, a large library held the main thread until its last song.
 *
 * The source may change in such a pause, so [revision] is compared before and after: a read it changed under is
 * started over with a new [query], up to [attempts] times. The last read is handed out all the same, with no
 * [SlicedRead.steadyAt], so a source that never rests still answers. [read] gives null for an item to leave out.
 */
internal suspend fun <T, R : Any, V : Any> readInSlices(
    revision: () -> V,
    query: () -> List<T>,
    slice: Int = 50,
    attempts: Int = 3,
    read: (T) -> R?,
): SlicedRead<R, V> {
    var attempt = 1
    while (true) {
        val before = revision()
        val source = query()
        val items = ArrayList<R>(source.size)
        var steady = true
        for ((index, item) in source.withIndex()) {
            if (index > 0 && index % slice == 0) {
                yield()
                steady = steady && revision() == before
                if (!steady && attempt < attempts) break
            }
            read(item)?.let(items::add)
        }
        steady = steady && revision() == before
        if (steady || attempt >= attempts) return SlicedRead(items, before.takeIf { steady })
        attempt++
    }
}
