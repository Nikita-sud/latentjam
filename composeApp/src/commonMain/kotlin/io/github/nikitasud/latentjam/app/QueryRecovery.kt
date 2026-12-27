/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor

/**
 * One pass over an already indexed library when the literal search has no strong matches.
 * A command or a different keyboard layout must name a complete field. A typo must identify
 * a single spelling across *both* titles and artists. Never change what the listener typed.
 */
internal class QueryRecovery private constructor(
    private val reading: String?,
    private val field: Int?,
    private val typo: String?,
    private val latin: Boolean = false,
) {
    private val exact = reading?.let(::normalizeSearchText)?.takeIf { it.isNotBlank() }
    private val titles = mutableListOf<TrackDescriptor>()
    private val matches = mutableListOf<TrackDescriptor>()
    private var best = Int.MAX_VALUE
    private var spelling: String? = null
    private var tied = false

    fun consider(track: TrackDescriptor, fields: List<String?>, spaced: List<String?>) {
        if (exact != null) {
            for (i in fields.indices) {
                if (field != null && i != field) continue
                if (fields[i] != exact && spaced[i] != exact) continue
                val value = when (i) {
                    0 -> track.title
                    ARTIST -> track.artist
                    GENRE -> track.genre
                    else -> track.album
                }
                // A verbatim tag ("Hip Hop") wins over an equivalent reading ("Hip-Hop").
                offer(track, if (reading.equals(value, ignoreCase = true)) -1 else 0, title = i == 0)
            }
        }
        if (typo != null && best > 0) {
            considerName(typo, track.title, track, title = true)
            considerName(typo, track.artist, track, title = false)
        }
    }

    private fun considerName(input: String, name: String?, track: TrackDescriptor, title: Boolean) {
        if (name == null || name.length !in 4..40 || kotlin.math.abs(input.length - name.length) > 1) return
        val distance = typingDistance(input, name, latin) ?: return
        offer(track, distance, title, name)
    }

    private fun offer(track: TrackDescriptor, rank: Int, title: Boolean, name: String? = null) {
        if (rank > best) return
        if (rank < best) {
            titles.clear()
            matches.clear()
            best = rank
            spelling = name
            tied = false
        } else if (name != null && !name.equals(spelling, ignoreCase = true)) {
            tied = true
        }
        // A discography must not exhaust the cap before a title with that spelling.
        if (titles.lastOrNull()?.id == track.id || matches.lastOrNull()?.id == track.id) return
        val bucket = if (title) titles else matches
        if (bucket.size < limit) bucket.add(track)
    }

    private val limit: Int get() = if (best > 0) 3 else SEARCH_RESULT_LIMIT

    fun results(): List<TrackDescriptor> = when {
        tied -> emptyList()
        titles.isEmpty() -> matches
        matches.isEmpty() -> titles
        else -> (titles + matches).take(limit)
    }

    companion object {
        private const val ARTIST = 1
        private const val GENRE = 3
        private val artistPrefixes = listOf(
            "song by ", "songs by ", "track by ", "tracks by ", "music by ",
            "песня от ", "песни от ", "трек от ", "треки от ", "музыка от ", "песни ", "треки ",
        )
        private val playPrefixes = listOf("play some ", "play ", "включи ", "поставь ")
        private const val LATIN = "`qwertyuiop[]asdfghjkl;'zxcvbnm,."
        private const val CYRILLIC = "ёйцукенгшщзхъфывапролджэячсмитьбю"

        fun hasExplicitArtistQualifier(query: String): Boolean {
            val input = query.lowercase()
            return artistPrefixes.any { (it.endsWith(" by ") || it.endsWith(" от ")) && input.startsWith(it) }
        }

        fun parse(query: String): QueryRecovery? {
            if (query.length !in 4..120) return null
            val input = query.lowercase()
            val artist = artistPrefixes.firstOrNull { input.startsWith(it) }
            val prefix = artist ?: playPrefixes.firstOrNull { input.startsWith(it) }
            if (prefix != null) {
                val subject = input.removePrefix(prefix).trim()
                val scope = when {
                    artist != null -> ARTIST
                    prefix.startsWith("play ") && subject.endsWith(" music") -> GENRE
                    else -> null
                }
                val name = if (scope == GENRE) subject.removeSuffix(" music").trimEnd() else subject
                if (name.isBlank()) return null
                return QueryRecovery(name, field = scope, typo = null)
            }

            // Stay in the original alphabet for edits. One missed Cyrillic key can turn into
            // several Latin letters after SearchFold. Leave other scripts and mixed input alone.
            var latin = false
            var cyrillic = false
            var letters = 0
            for (ch in input) {
                when (ch) {
                    in 'a'..'z' -> latin = true
                    in 'а'..'я', 'ё' -> cyrillic = true
                    in '0'..'9', in " -`[];',.()&!+_/:?" -> continue
                    else -> return null
                }
                letters++
            }
            if (latin == cyrillic || letters < 3) return null
            val from = if (latin) LATIN else CYRILLIC
            val to = if (latin) CYRILLIC else LATIN
            val switched = buildString(input.length) {
                for (ch in input) {
                    val key = from.indexOf(ch)
                    append(if (key < 0) ch else to[key])
                }
            }
            val layout = switched.takeIf { it.count(Char::isLetter) >= 3 }
            val typo = input.takeIf { letters >= 4 && it.length <= 40 }
            if (layout == null && typo == null) return null
            return QueryRecovery(layout, field = null, typo = typo, latin = latin)
        }
    }
}

/** Restricted Damerau edits on whole names. Linear time, no distance matrix per track. */
private fun typingDistance(input: String, name: String, latin: Boolean): Int? {
    val size = minOf(input.length, name.length)
    var first = 0
    while (first < size && input[first] == name[first].lowercaseChar()) first++
    if (first == size) return null // A prefix is intentional.
    if (name.length != input.length) {
        if (size < 5) return null
        val extraInName = name.length > input.length
        val extra = if (extraInName) name[first].lowercaseChar() else input[first]
        if (!onKeyboard(extra, latin)) return null
        val a = if (extraInName) first else first + 1
        val b = if (extraInName) first + 1 else first
        return if (input.regionMatches(a, name, b, size - first, ignoreCase = true)) 1 else null
    }
    val a = input[first]
    val b = name[first].lowercaseChar()
    if (!onKeyboard(a, latin) || !onKeyboard(b, latin)) return null
    var second = first + 1
    while (second < size && input[second] == name[second].lowercaseChar()) second++
    if (second == size) return if (size >= 5) 1 else null
    val c = input[second]
    val d = name[second].lowercaseChar()
    val swap = second == first + 1 && a == d && b == c
    if (!swap && !(size >= 7 && adjacentKeys(a, b) && adjacentKeys(c, d))) return null
    if (!input.regionMatches(second + 1, name, second + 1, size - second - 1, ignoreCase = true)) return null
    return if (swap) 1 else 2
}

private fun onKeyboard(ch: Char, latin: Boolean): Boolean =
    if (latin) ch in 'a'..'z' else ch in 'а'..'я' || ch == 'ё'

private val englishRows = listOf("qwertyuiop", "asdfghjkl", "zxcvbnm")
private val russianRows = listOf("йцукенгшщзх", "фывапролджэ", "ячсмитьбю")

/** Centred rows, with horizontal positions in half-keys. */
private fun adjacentKeys(a: Char, b: Char): Boolean {
    val rows = if (a in 'a'..'z') englishRows else russianRows
    val y = rows.indexOfFirst { a in it }
    val otherY = rows.indexOfFirst { b in it }
    if (y < 0 || otherY < 0 || kotlin.math.abs(y - otherY) > 1) return false
    val x = 2 * rows[y].indexOf(a) - rows[y].length
    val otherX = 2 * rows[otherY].indexOf(b) - rows[otherY].length
    return kotlin.math.abs(x - otherX) <= 2
}
