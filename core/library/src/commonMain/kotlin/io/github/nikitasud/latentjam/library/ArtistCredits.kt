/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

/**
 * The artists a display credit names when the tags carry no `ARTISTS` list: "Gorillaz, Elton John",
 * "Dr. Dre feat. Snoop Dogg & Nate Dogg", "Кипелов и Маврин".
 *
 * Separators — commas, `feat.`/`ft.`/`featuring`, `vs.`, `x`, `&`, `and`, `и`, `+`, `/`, `with` —
 * also occur inside real names ("Earth, Wind & Fire", "Король и Шут"). An artist list decides:
 * neighbouring pieces stay one name whenever the text they span together is an artist it knows,
 * the longest such span first. An unknown "X & the Y" or "X and His Orchestra" is a leader with
 * a backing band and stays whole too. Separators inside brackets belong to a note, never split.
 *
 * Measured on two real libraries before shipping: every band spelled with a separator stayed
 * whole, and 115 of 122 changed credits were collaborations split right (the rest were notes and
 * placeholders). An act the list does not know and whose name has a separator does get split.
 */
public object ArtistCredits {

    /**
     * The artists a track is credited to, as the library groups it: the tags' `ARTISTS` list
     * ([artists]) when it was read, else the display credit [artist] split by [split] where
     * [isKnownArtist] can confirm the names, and only at semicolons, the list separator by
     * convention, when there is no artist list. Empty when the track names no artist.
     */
    public fun of(artists: List<String>, artist: String?, isKnownArtist: ((String) -> Boolean)?): List<String> {
        if (artists.isNotEmpty()) return artists
        if (artist == null) return emptyList()
        if (isKnownArtist != null) return split(artist, isKnownArtist)
        return artist.split(';')
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .takeIf { it.size > 1 }
            ?: listOf(artist)
    }

    /**
     * [isKnownArtist] is only asked about text that spans a separator, so a single word's hits on
     * other names' tokens never count. Returns [credit] unchanged when it names one artist.
     */
    public fun split(credit: String, isKnownArtist: (String) -> Boolean): List<String> {
        val pieces = ArrayList<IntRange>()
        val weak = ArrayList<Boolean>() // per boundary: was the separator after piece i weak
        var start = 0
        val matches = SEPARATOR.findAll(credit).toList()
        for ((position, match) in matches.withIndex()) {
            if (depthAt(credit, match.range.first) != 0) continue
            // A separator WORD with another separator right behind it may be the last word of a name: the "X" of
            // "Lil Nas X & Jack Harlow", the "Feat" of "Little Feat & Bonnie Raitt". Taken for a separator it cut
            // the name short, and the "&" after it was left at the head of the next one. Or the one behind it is
            // the first word of the next name, the "X" of "Eminem feat. X Ambassadors": of the two, the one that
            // reads more like a word of a name is that word, and the other separates.
            val next = matches.getOrNull(position + 1)
            if (next != null && next.range.first == match.range.last + 1 && nameWord(match.value) > nameWord(next.value)) continue
            if (match.range.first <= start || credit.substring(start, match.range.first).isBlank()) continue
            pieces += start until match.range.first
            weak += match.groups[WEAK_GROUP] != null
            start = match.range.last + 1
            // The word separators leave the space behind them for the next separator to be seen by.
            while (start < credit.length && credit[start].isWhitespace()) start++
        }
        if (credit.substring(start).isNotBlank()) {
            pieces += start until credit.length
        } else if (weak.isNotEmpty()) {
            weak.removeAt(weak.lastIndex) // a trailing separator joins nothing
        }
        if (pieces.size < 2) return listOf(credit)

        // Longest known span first: "Grover Washington, Jr." rejoins before "Bill Withers" splits off.
        val names = ArrayList<IntRange>()
        var index = 0
        while (index < pieces.size) {
            var end = index
            for (candidate in pieces.lastIndex downTo index + 1) {
                if (knows(credit.substring(pieces[index].first, pieces[candidate].last + 1), isKnownArtist)) {
                    end = candidate
                    break
                }
            }
            val range = pieces[index].first..pieces[end].last
            val joinedByWeak = index > 0 && weak[index - 1]
            if (names.isNotEmpty() && joinedByWeak && isBackingBand(credit.substring(range))) {
                names[names.lastIndex] = names.last().first..range.last
            } else {
                names += range
            }
            index = end + 1
        }
        val result = names.map { credit.substring(it).trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase() }
        return if (result.size < 2) listOf(credit) else result
    }

    private fun knows(text: String, isKnownArtist: (String) -> Boolean): Boolean =
        isKnownArtist(text) ||
            (AMPERSAND.containsMatchIn(text) && isKnownArtist(text.replace(AMPERSAND, " and "))) ||
            (AND.containsMatchIn(text) && isKnownArtist(text.replace(AND, " & ")))

    /** "the Suicidal Vampires", "His Orchestra", "Co": the band behind a named leader. */
    private fun isBackingBand(text: String): Boolean {
        val words = text.trim().split(WHITESPACE)
        val first = words.first().lowercase().trimEnd('.')
        return (words.size > 1 && first in ARTICLES) || first in GROUP_WORDS
    }

    private fun depthAt(text: String, index: Int): Int {
        var depth = 0
        for (i in 0 until index) {
            when (text[i]) {
                '(', '[', '{' -> depth++
                ')', ']', '}' -> if (depth > 0) depth--
            }
        }
        return depth
    }

    /**
     * How much a separator reads like a word of a name, for two that stand in a row (see [split]): a capital "X"
     * most of all (Lil Nas X, X Ambassadors, X Japan), then "x", "and" and "и", which names are full of, and a
     * capitalised "Feat" with no full stop (Little Feat). A symbol is below all of these, and "feat.", "ft.",
     * "featuring", "vs." and "with" are never taken for one. On a tie the first of the two separates, as it did
     * when the one behind it was not looked at.
     */
    private fun nameWord(separator: String): Int {
        val word = separator.trim()
        return when {
            word == "X" -> 4
            word.lowercase() in NAME_WORDS -> 3
            word == "Feat" || word == "FEAT" -> 2
            word.none { it.isLetter() } -> 1
            else -> 0
        }
    }

    private val NAME_WORDS = setOf("x", "×", "and", "и")

    private const val WEAK_GROUP = 3

    /**
     * The word and symbol separators need a space on both sides but take only the one before: the one behind
     * stays, so that a separator following directly is still found (see [split]).
     */
    private val SEPARATOR = Regex(
        "(\\s*[,;]\\s*)" +
            "|(\\s+(?:feat\\.?|ft\\.?|featuring|vs\\.?|versus|x|×)(?=\\s))" +
            "|(\\s+(?:&|and|и|\\+|/|with)(?=\\s))",
        RegexOption.IGNORE_CASE,
    )
    private val AMPERSAND = Regex("\\s+&\\s+")
    private val AND = Regex("\\s+and\\s+", RegexOption.IGNORE_CASE)
    private val WHITESPACE = Regex("\\s+")
    private val ARTICLES = setOf("the", "his", "her", "their", "los", "las", "les", "la", "le", "die", "der", "das", "el", "il", "i", "su")
    private val GROUP_WORDS = setOf(
        "co", "company", "friends", "orchestra", "band", "sons", "brothers", "sisters", "family", "crew", "gang",
        "ensemble", "choir", "trio", "quartet", "quintet", "players", "singers", "boys", "girls", "orkestra", "orquesta",
        "его", "её", "ее", "компания", "оркестр", "друзья", "ко",
    )
}
