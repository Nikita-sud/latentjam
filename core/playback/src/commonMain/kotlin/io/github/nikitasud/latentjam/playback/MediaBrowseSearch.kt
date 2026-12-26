/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.text.SearchFold

/** Validates and slices Media3's zero-based browse pages without overflowing Int arithmetic. */
internal fun <T> browsePage(items: List<T>, page: Int, pageSize: Int): List<T>? {
    if (page < 0 || pageSize <= 0) return null
    val from = page.toLong() * pageSize.toLong()
    if (from >= items.size) return emptyList()
    val start = from.toInt()
    val end = (from + pageSize).coerceAtMost(items.size.toLong()).toInt()
    return items.subList(start, end)
}

/**
 * Deterministic voice-search ranking shared by search results and Play-from-search resolution.
 * A title request must not lose to an earlier library row whose genre merely contains the words.
 */
internal fun rankMediaSearch(
    tracks: List<TrackDescriptor>,
    query: String,
): List<TrackDescriptor> {
    // A request made only of signs ("!!!", "+", "?") folds to nothing: it is compared as written, lower-cased,
    // which is how it found the artist or the album of that name before the fold.
    val folded = normalizedSearchText(query)
    val normalize: (String?) -> String = if (folded.isEmpty()) ::plainSearchText else ::normalizedSearchText
    val needle = if (folded.isEmpty()) plainSearchText(query) else folded
    if (needle.isEmpty()) return emptyList()
    return tracks
        .distinctBy { it.id }
        .mapIndexedNotNull { index, track ->
            mediaSearchRank(track, needle, normalize)?.let { rank -> RankedTrack(track, rank, index) }
        }
        .sortedWith(compareBy<RankedTrack>({ it.rank }, { it.inputIndex }))
        .map(RankedTrack::track)
}

private data class RankedTrack(
    val track: TrackDescriptor,
    val rank: Int,
    val inputIndex: Int,
)

private fun mediaSearchRank(track: TrackDescriptor, needle: String, normalize: (String?) -> String): Int? {
    val title = normalize(track.title)
    val artist = normalize(track.artist)
    val album = normalize(track.album)
    val genre = normalize(track.genre)
    return when {
        title == needle -> 0
        artist.isNotEmpty() && title.isNotEmpty() &&
            ("$artist $title" == needle || "$title $artist" == needle || "$title by $artist" == needle) -> 1
        // Before a title that only begins with or holds the letters: "Queen" is not "Dancing Queen", nor "Yes" "Yesterday".
        artist == needle -> 2
        title.startsWith(needle) -> 3
        needle in title -> 4
        artist.startsWith(needle) -> 5
        needle in artist -> 6
        album == needle -> 7
        album.startsWith(needle) -> 8
        needle in album -> 9
        genre == needle -> 10
        genre.startsWith(needle) -> 11
        needle in genre -> 12
        // A request that names two things at once, "Abbey Road The Beatles" or "Heroes by David Bowie": no one
        // field holds the phrase, but every word of it is a word of the title, the artist or the album.
        spansFields(needle, title, artist, album) -> 13
        else -> null
    }
}

private fun spansFields(needle: String, vararg fields: String): Boolean {
    val words = needle.split(' ')
    if (words.size < 2) return false
    val known = fields.flatMapTo(HashSet()) { it.split(' ') }
    // "by" joins a song to its artist in a spoken request; it is no word to look for unless the fields have it.
    return words.all { it in known || it == "by" } && words.any { it in known && it != "by" }
}

/**
 * Text as the two sides of a search are compared: folded like the in-app search ([SearchFold]: no accents, Cyrillic
 * as Latin, no punctuation), so that a spoken or plainly typed "bjork" reaches Björk and "kino" reaches Кино. A
 * hyphen, a slash and an underscore part words first, as a voice says them: "anti hero", "ac dc".
 */
private fun normalizedSearchText(value: String?): String = value
    ?.replace(MediaSearchJoiners, " ")
    ?.let(SearchFold::fold)
    ?.split(MediaSearchWhitespace)
    ?.filter(String::isNotEmpty)
    // The fold deletes "&", and a voice says it: "Simon & Garfunkel" is asked for as "Simon and Garfunkel".
    ?.let { words -> words.filter { it != "and" }.ifEmpty { words } }
    ?.joinToString(" ")
    .orEmpty()

/** Lower-cased, with runs of whitespace as one space, and nothing else changed. */
private fun plainSearchText(value: String?): String = value
    ?.lowercase()
    ?.split(MediaSearchWhitespace)
    ?.filter(String::isNotEmpty)
    ?.joinToString(" ")
    .orEmpty()

private val MediaSearchWhitespace = Regex("\\s+")
// With the typographic hyphens a tagger writes ("Wu\u2010Tang"), which the fold deletes like the ASCII one.
private val MediaSearchJoiners = Regex("[-/_\u2010\u2011]")
