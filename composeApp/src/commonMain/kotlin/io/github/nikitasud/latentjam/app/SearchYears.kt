/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor

/**
 * A year or decade written into a search, and what to look for within it.
 *
 * The text encoder places "80s" and "1985" only roughly (an exact year finds its tracks less
 * reliably than MiniLM did), while the tags know the year exactly. So search reads the time out
 * of the query and filters by the track's year: [subject] is the rest of the query, empty when the
 * query was only a time ("песни 80-х").
 */
internal data class SearchYears(val first: Int, val last: Int, val subject: String) {

    /** A track's year as the trusted text reads it: the original year first, then the edition's. */
    fun admits(track: TrackDescriptor): Boolean {
        val year = track.originalYear?.takeIf { it > 0 } ?: track.year?.takeIf { it > 0 } ?: return false
        return year in first..last
    }

    companion object {
        /**
         * The first year or decade in [query], or null when it names none. Recognized: `1985`,
         * `1985г`, `'85`, `80s`, `80's`, `1980s`, `80-х`, `80-е`, `80-ые`, `80er`, `80'ler`,
         * `80-talet`, `80年代`, `80년대`, and a decade after `años` / `anni` / `années` / `anos` /
         * `anii` / `jaren` / `lata` / `década` (`anni '80`). A bare `80` or `85` is not a time. The
         * decades `00s` to `20s` and the years `'00` to `'29` are this century's.
         */
        fun parse(query: String): SearchYears? {
            val tokens = query.replace(JOINED_PART, "$1 ").replace(JOINED_YEARS, " $0 ")
                .split(WHITESPACE).filter { it.isNotEmpty() }
            for (index in tokens.indices) {
                val token = tokens[index].lowercase().trimEnd('.', ',', '!', '?')
                val single = year(token)?.let { it to it } ?: decade(token)?.let { it to it + 9 }
                // "década de 1980", "década de los 80".
                val number = (index + 1 until tokens.size).firstOrNull { tokens[it].lowercase() !in DECADE_LINKS }
                val range = single ?: number?.let(tokens::get)
                    ?.takeIf { token in DECADE_WORDS }
                    ?.let { decadeNumber(it.lowercase().trimEnd('.', ',', '!', '?')) }
                    ?.let { it to it + 9 }
                if (range != null) {
                    val used = if (single != null || number == null) 1 else number - index + 1
                    val before = tokens.subList(0, index).withoutPartOfDecade(decade = range.first != range.second)
                    val after = tokens.subList(index + used, tokens.size)
                    val rest = before + after
                    // Keep the artist qualifier and the complete name, including words like "The".
                    val phrase = (before.withoutYearsPreposition() + after.dropWhile { it.bare() in AFTER_YEARS }).joinToString(" ")
                    if (QueryRecovery.hasExplicitArtistQualifier(phrase)) return SearchYears(range.first, range.second, phrase)
                    val subject = rest.filterNot { it.bare() in FILLER }
                        .joinToString(" ")
                    return SearchYears(range.first, range.second, subject)
                }
            }
            return null
        }

        private fun String.bare(): String = lowercase().trim('.', ',', '!', '?', '-')

        /**
         * Without the "early" of "rock from the early 90s", which the tags do not answer. Before a single year the word
         * counts only after a preposition: "from late 1985", but "Too Late 1985" and "До конца 2005".
         */
        private fun List<String>.withoutPartOfDecade(decade: Boolean): List<String> {
            // "principios de los años 80", "Anfang der 80er".
            val named = if (decade) dropLastWhile { it.bare() in PART_LINKS } else this
            val word = named.lastOrNull()?.bare() ?: return this
            val rest = named.dropLast(1)
            if (decade && word in PARTS_ELSEWHERE) return rest.dropLastWhile { it.bare() in PART_LINKS }
            val meant = word in PARTS_OF_YEARS && (decade || rest.withoutYearsPreposition().size < rest.size)
            return if (meant) rest else this
        }

        /**
         * Without the "from the" of "songs by Queen from the 80s". A "The" with no such word before it may be
         * the name's: "The The".
         */
        private fun List<String>.withoutYearsPreposition(): List<String> {
            val before = indexOfLast { it.bare() !in WITH_YEARS }
            return if (before >= 0 && this[before].bare() in BEFORE_YEARS) subList(0, before) else this
        }

        /** `1985`, `1985г`, `'85`. */
        private fun year(token: String): Int? {
            if (token.length == 3 && token[0] in APOSTROPHES && token[1].isDigit() && token[2].isDigit()) {
                val value = token.substring(1).toInt()
                return if (value <= 29) 2000 + value else 1900 + value
            }
            val digits = YEAR_SUFFIXES.firstOrNull { token.length == 4 + it.length && token.endsWith(it) }
                ?.let { token.dropLast(it.length) } ?: token
            if (digits.length != 4 || !digits.all(Char::isDigit)) return null
            return digits.toInt().takeIf { it in MIN_YEAR..MAX_YEAR }
        }

        /** `80s`, `1980s`, `80's`, `80-х`, `80er`, `80年代`... */
        private fun decade(token: String): Int? {
            val number = token.trimStart(*APOSTROPHES.toCharArray())
            val digits = number.takeWhile(Char::isDigit)
            if (digits.length != 2 && digits.length != 4) return null
            val suffix = number.substring(digits.length).trimStart(*SEPARATORS)
            if (suffix !in DECADE_SUFFIXES) return null
            return decadeNumber(digits)
        }

        /** `80`, `'80`, `1980`, `80s`: the decade a number after a decade word names. */
        private fun decadeNumber(token: String): Int? {
            val number = token.trimStart(*SEPARATORS)
            val digits = number.takeWhile(Char::isDigit)
            val rest = number.substring(digits.length).trimStart(*SEPARATORS)
            if (rest.isNotEmpty() && rest !in DECADE_SUFFIXES) return null
            val value = digits.toIntOrNull() ?: return null
            return when (digits.length) {
                2 -> if (value % 10 == 0) (if (value <= 20) 2000 + value else 1900 + value) else null
                4 -> value.takeIf { it % 10 == 0 && it in MIN_YEAR..MAX_YEAR }
                else -> null
            }
        }

        private const val MIN_YEAR = 1900
        private const val MAX_YEAR = 2099
        private val WHITESPACE = Regex("\\s+")
        private val APOSTROPHES = setOf('\'', '’', '`')
        private val SEPARATORS = charArrayOf('\'', '’', '`', '-', '‑')
        private val YEAR_SUFFIXES = listOf("г.", "г", "年", "년")
        private val DECADE_SUFFIXES = setOf(
            "s", "х", "x", "е", "e", "ые", "ых", "ті", "тих", "te", "tych", "an", "li", "lı", "lu", "lü", "er", "ern", "erne", "ler", "lar", "talet", "tallet",
            "年代", "년대",
        )
        private val DECADE_WORDS = setOf(
            "años", "anos", "anni", "années", "annees", "anii", "jaren", "lata", "lat", "década", "decada", "decade",
        )

        private val DECADE_LINKS = setOf("de", "los", "dos")
        private val BEFORE_YEARS = setOf("from", "of", "in", "из", "с", "в", "за", "з", "із", "у")
        private val PART_LINKS = setOf(
            "a", "à", "au", "en", "la", "las", "los", "de", "del", "des", "du", "der", "am", "im", "dos", "do", "no", "em",
            "degli", "op", "van", "na", "w", "z", "на", "з", "у", "в",
        )
        private val PARTS_ELSEWHERE = setOf(
            "наприкінці", "початку", "кінці", "середині",
            "początek", "początku", "połowa", "połowy", "połowie", "koniec", "końca", "końcu",
            "principio", "principios", "comienzos", "inicios", "mediados", "finales", "fines",
            "début", "debut", "milieu", "fin", "anfang", "mitte", "ende", "inizio", "metà", "fine",
            "início", "inicio", "meados", "final", "fim", "begin", "midden", "eind", "einde",
            "începutul", "mijlocul", "sfârșitul",
        )
        private val PARTS_OF_YEARS = setOf(
            "early", "mid", "late",
            "начало", "начала", "начале", "середина", "середины", "середине", "конец", "конца", "конце",
            "початок", "початку", "середини", "середині", "кінець", "кінця", "кінці",
        )

        /** "mid-80s". */
        private val JOINED_PART = Regex("\\b(early|mid|late)-(?=['’]?\\d)", RegexOption.IGNORE_CASE)

        /** Chinese, Japanese and Korean put no space around the years: "80年代音乐". */
        private val JOINED_YEARS = Regex("(\\d{4}|\\d{2})(年代|년대)|\\d{4}[年년]")
        private val WITH_YEARS = setOf("the", "year", "years", "год", "годы")
        private val AFTER_YEARS = setOf("year", "years", "era", "года", "год", "году", "годов", "годы", "годах", "г", "року", "років", "роки")

        /** Words that only say "music from then"; alone they leave nothing to search for. */
        private val FILLER = setOf(
            "music", "songs", "song", "hits", "hit", "tracks", "best", "top", "greatest", "the", "of", "from",
            "in", "year", "years", "era", "oldies", "music's",
            "музыка", "музыку", "песни", "песня", "хиты", "хит", "лучшие", "треки", "из", "с", "года", "год",
            "году", "годов", "годы", "годах", "в", "г",
            "музика", "пісні", "хіти", "років", "роки", "роках", "рік", "року", "році", "з", "із", "у",
            "musik", "lieder", "jahre", "jahren", "aus", "der", "die", "das", "den",
            "música", "musica", "canciones", "éxitos", "exitos", "de", "del", "los", "las", "la", "el",
            "músicas", "canções", "sucessos", "dos", "do", "da",
            "musique", "chansons", "tubes", "des", "les", "du",
            "canzoni", "successi", "degli", "dei",
            "muzică", "muzica", "piese", "cântece", "melodii", "hituri", "din", "anul",
            "muzyka", "piosenki", "przeboje", "hity", "lat",
            "müzik", "şarkılar", "şarkıları", "yıl", "yıllar",
            "muziek", "liedjes", "uit", "van",
            "lagu", "tahun",
            "的", "的歌", "的歌曲", "的音乐", "の曲", "の歌", "の音楽", "音乐", "歌曲", "音楽", "曲", "歌", "노래", "음악", "موسيقى", "أغاني", "संगीत", "गाने",
        )
    }
}
