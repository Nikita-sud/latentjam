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
    val signsOnly = normalizedSearchText(query, and = "").isEmpty()
    val needle = if (signsOnly) plainSearchText(query) else normalizedSearchText(query)
    if (needle.isEmpty()) return emptyList()
    // How the "&" of a name may stand in this request: as "and", as the word of another language where the request
    // has it, or left out. Only an "&" is read so: the name "And One" is not the song "One".
    // And an "&" of the request, where the tag joins the names in some other way: "Calvin Harris, Dua Lipa". By whole
    // words alone: "R&B" without its sign is in "Your Body".
    val withoutSign = if (signsOnly || '&' !in query) null else normalizedSearchText(query, and = "")
    val spokenAnds = listOf("and", "") + needle.split(' ').filter(SpokenAnds::contains)
    return tracks
        .distinctBy { it.id }
        .mapIndexedNotNull { index, track ->
            val rank = when {
                signsOnly -> mediaSearchRank(track, needle, ::plainSearchText)
                track.namesWithAnd() -> spokenAnds.mapNotNull { and ->
                    mediaSearchRank(track, needle) { normalizedSearchText(it, and) }
                }.minOrNull()
                else -> mediaSearchRank(track, needle) { normalizedSearchText(it) }
            }
            (rank ?: withoutSign?.let { mediaSearchRankByWords(track, it) })?.let { RankedTrack(track, it, index) }
        }
        .sortedWith(compareBy<RankedTrack>({ it.rank }, { it.inputIndex }))
        .map(RankedTrack::track)
}

private fun TrackDescriptor.namesWithAnd(): Boolean =
    listOf(title, artist, album, genre).any { it != null && MediaSearchAnd.containsMatchIn(it.replace(MediaSearchJoiners, " ")) }

/** "And" as the languages the app speaks say it, in the form the fold gives, and the "n" of "Guns N' Roses". */
private val SpokenAnds = setOf("e", "y", "et", "und", "en", "i", "ve", "dan", "si", "og", "och", "ja", "a", "va", "n")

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
        // Before an album that is the same phrase: "Queen - Innuendo" is how some tag the album of "Innuendo".
        // By its own name, an edition apart: "AC/DC Live" is that album, not "Live Wire".
        songWithArtist(needle, normalize(withoutEdition(track.title)), artist, whole = true) -> 7
        album == needle -> 8
        album.startsWith(needle) -> 9
        needle in album -> 10
        genre == needle -> 11
        genre.startsWith(needle) -> 12
        needle in genre -> 13
        // "Love by The Beatles" is the album before it is "Love Me Do".
        artist.isNotEmpty() && album.isNotEmpty() &&
            namesWhole(needle, artist, album, normalize(withoutEdition(track.album))) -> 14
        // After every field that holds the whole phrase: "The Who" is that band, not "Who Do You Love" by The Doors.
        songWithArtist(needle, title, artist) -> 15
        // A request that names two things at once, "Abbey Road The Beatles" or "Heroes by David Bowie": no one
        // field holds the phrase, but every word of it is a word of the title, the artist or the album.
        spansFields(needle, title, artist, album) -> 16
        else -> null
    }
}

/** Whether [needle] is the album and its artist, with or without the edition its tag names. */
private fun namesWhole(needle: String, artist: String, vararg albums: String): Boolean = albums.any {
    it.isNotEmpty() && ("$artist $it" == needle || "$it $artist" == needle || "$it by $artist" == needle)
}

private fun withoutEdition(name: String?): String? = name?.split(MediaSearchEdition, limit = 2)?.first()

private val GuestWords = listOf("feat", "ft", "featuring")

private fun String.isWithGuest(name: String): Boolean = GuestWords.any { startsWith("$name $it ") }

/** The rank of a [track] whose fields have every word of [needle] between them, or null. */
private fun mediaSearchRankByWords(track: TrackDescriptor, needle: String): Int? {
    val title = normalizedSearchText(track.title)
    val artist = normalizedSearchText(track.artist)
    return when {
        songWithArtist(needle, title, artist) -> 15
        spansFields(needle, title, artist, normalizedSearchText(track.album)) -> 16
        else -> null
    }
}

/**
 * Whether [needle] is the beginning of [title] and words of [artist], in either order: a tag often says more than the
 * request ("Heroes - 2017 Remaster", "Michael Jackson feat. Vincent Price"), and without this every song of the album
 * "Heroes" answered "Heroes by David Bowie" alike. A request for the artist alone is none. With [whole] the song
 * has to be named in full, and the artist too, each up to a guest: "The" is a word of The Band and names nobody.
 */
private fun songWithArtist(needle: String, title: String, artist: String, whole: Boolean = false): Boolean {
    val words = needle.split(' ')
    if (words.size < 2 || title.isEmpty() || artist.isEmpty()) return false
    val artistWords = artist.split(' ').toHashSet()
    if (words.all(artistWords::contains)) return false
    fun begins(part: List<String>): Boolean {
        val said = part.joinToString(" ")
        return title == said || (if (whole) title.isWithGuest(said) else title.startsWith("$said "))
    }
    fun names(part: List<String>): Boolean {
        if (!whole) return part.all(artistWords::contains)
        val said = part.joinToString(" ")
        return artist == said || artist.isWithGuest(said)
    }
    return (1 until words.size).any { at ->
        val first = words.subList(0, at)
        val rest = words.subList(at, words.size)
        val named = if (rest.size > 1 && rest[0] == "by") rest.drop(1) else rest
        (names(named) && begins(first)) || (names(first) && begins(rest))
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
 * hyphen, a slash and an underscore part words first, as a voice says them: "anti hero", "ac dc". An "&", which the
 * fold would delete, is read as [and], and so are a "+" and an "n" that stand between two words: "Florence + The
 * Machine", "Guns N' Roses", "Salt-N-Pepa".
 */
private fun normalizedSearchText(value: String?, and: String = "and"): String = value
    ?.replace(MediaSearchJoiners, " ")
    ?.replace(MediaSearchAnd, " $and ")
    ?.let(SearchFold::fold)
    ?.split(MediaSearchWhitespace)
    ?.filter(String::isNotEmpty)
    ?.joinToString(" ")
    .orEmpty()

/** Lower-cased, with runs of whitespace as one space, and nothing else changed. */
private fun plainSearchText(value: String?): String = value
    ?.lowercase()
    ?.split(MediaSearchWhitespace)
    ?.filter(String::isNotEmpty)
    ?.joinToString(" ")
    .orEmpty()

/** Where the name of a song ends and its edition begins: "Heroes - 2017 Remaster", "Innuendo (Live)". */
private val MediaSearchEdition = Regex("(?<=\\S)\\s+(?=[-(\\[\u2013\u2014])")
private val MediaSearchAnd = Regex("&|(?<=\\s)(?:\\+|['\u2018\u2019]?[nN]['\u2018\u2019]?)(?=\\s)")
private val MediaSearchWhitespace = Regex("\\s+")
// With the typographic hyphens a tagger writes ("Wu\u2010Tang"), which the fold deletes like the ASCII one.
private val MediaSearchJoiners = Regex("[-/_\u2010\u2011]")
