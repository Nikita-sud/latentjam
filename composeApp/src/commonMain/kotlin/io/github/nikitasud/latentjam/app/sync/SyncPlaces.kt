/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

/**
 * Places of playlist rows as strings between any two of which another fits, so a row that is moved or added changes
 * its own place and no other row's: two devices that edit one playlist apart keep both edits. Places sort as text.
 *
 * A place is digits of [DIGITS] and never ends in the lowest one, or nothing would fit between "a" and "a0". A new one
 * ends in letters of its device's id: two devices that add at one spot get two places. Those made for the end of a
 * list count upwards ([STEP] apart) and stay short however long the list grows. A leading [JOINED] marks the rows of a
 * playlist that was joined to another of its name; no counted place starts with it, so they follow that one's rows.
 */
internal object SyncPlaces {
    private const val DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz"
    private const val JOINED = 'z'
    private const val COUNTED = 6
    private const val STEP = 1000L
    private const val MAX_CHARS = 200

    /** A list whose places grew longer than this (rows dragged to one spot again and again) is laid out anew. */
    const val CROWDED_CHARS: Int = 100

    fun isPlace(text: String): Boolean = text.length in 1..MAX_CHARS && text.last() != '0' && text.all { it in DIGITS }

    /** The place of a joined playlist's row that stood at [place]. */
    fun joined(place: String): String = if (place.length < MAX_CHARS) JOINED + place else place

    /** What a device's new places end in: never the lowest digit. */
    fun ending(deviceId: String): String = deviceId.filter { it in DIGITS }.takeLast(2) + "i"

    /** [count] rising places after [after] (null: the start) and before [before] (null: the end). */
    fun between(after: String?, before: String?, count: Int, ending: String): List<String> {
        if (count <= 0) return emptyList()
        if (before == null) counted(after, count, ending)?.let { return it }
        val places = arrayOfNulls<String>(count)
        fun fill(from: Int, until: Int, low: String, high: String?) {
            if (from >= until) return
            val middle = (from + until) ushr 1
            val place = halfway(low, high) + ending
            places[middle] = place
            fill(from, middle, low, place)
            fill(middle + 1, until, place, high)
        }
        fill(0, count, after.orEmpty(), before)
        return places.map { it!! }
    }

    private fun counted(after: String?, count: Int, ending: String): List<String>? {
        val prefix = after.orEmpty().takeWhile { it == JOINED }
        val rest = after.orEmpty().drop(prefix.length)
        if (rest.isNotEmpty() && rest.length < COUNTED) return null
        val start = if (rest.isEmpty()) 0L else rest.take(COUNTED).toLong(DIGITS.length)
        val last = start + STEP * count
        val text = last.toString(DIGITS.length)
        if (text.length > COUNTED || (text.length == COUNTED && text[0] == JOINED)) return null
        return List(count) { prefix + (start + STEP * (it + 1)).toString(DIGITS.length).padStart(COUNTED, '0') + ending }
    }

    /** Text that sorts after [low] and before [high], and still does with anything appended. Needs [low] < [high]. */
    private fun halfway(low: String, high: String?): String = buildString {
        var bound = high
        var at = 0
        while (true) {
            val from = if (at < low.length) DIGITS.indexOf(low[at]) else 0
            val until = bound?.let { if (at < it.length) DIGITS.indexOf(it[at]) else 0 } ?: DIGITS.length
            val middle = (from + until) / 2
            if (middle > from) {
                append(DIGITS[middle])
                return@buildString
            }
            append(DIGITS[from])
            // Once a digit is lower than the bound's, whatever follows stays below it.
            if (from < until) bound = null
            at++
        }
    }
}

/** Indexes of a longest strictly rising run of [values]: the rows a drag left where they were. A null is in none. */
internal fun longestRising(values: List<String?>): Set<Int> {
    val tails = ArrayList<Int>()
    val previous = IntArray(values.size) { -1 }
    values.forEachIndexed { index, value ->
        if (value == null) return@forEachIndexed
        var low = 0
        var high = tails.size
        while (low < high) {
            val middle = (low + high) ushr 1
            if (values[tails[middle]]!! < value) low = middle + 1 else high = middle
        }
        if (low > 0) previous[index] = tails[low - 1]
        if (low == tails.size) tails += index else tails[low] = index
    }
    val kept = HashSet<Int>()
    var at = tails.lastOrNull() ?: -1
    while (at >= 0) {
        kept += at
        at = previous[at]
    }
    return kept
}
