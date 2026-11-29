/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.Genres
import io.github.nikitasud.latentjam.smart.HabitSlots
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlin.math.abs

/**
 * Metadata-derived multipliers applied on top of the learned scores.
 *
 * Everything here is a multiplier around 1.0, combined into the chain score in log space so a
 * neutral verdict is exactly zero. Same-album proximity is only softly diversified: one familiar
 * neighbour is useful context, while the chain's artist-spacing rule prevents an album dump.
 */
internal object MetadataRerank {

    const val SAME_GENRE_BONUS = 1.20f
    const val SAME_ARTIST_BONUS = 1.12f
    const val CROSS_GENRE_MALUS = 0.90f
    const val CROSS_LANGUAGE_PENALTY = 0.75f
    const val SAME_ALBUM_PENALTY = 0.15f
    const val ERA_DECADE_PENALTY = 0.04f
    /** Floor on the era multiplier so multi-century gaps (classical vs. modern, or bad tags) never go negative. */
    const val ERA_MULTIPLIER_FLOOR = 0.50f

    /**
     * A listener who explicitly starts from one track expects the beginning of the queue to sound
     * like that choice. The learned scorer and audio geometry remain primary; this is only a soft
     * penalty, and only when the retrieved pool contains enough independent evidence that the
     * seed's genre tag is credible. Once four seed-family tracks have been selected, the guard
     * releases and the walk may explore normally.
     *
     * 0.80 was selected on 1,519 real positive next-track examples: it increased same-family top-1
     * continuity by roughly four points, slightly improved full-history MRR, and changed cold-start
     * MRR by about -0.5%. With deliberately corrupted seed genres, the support gate activated on
     * only ~23% of examples and kept incremental MRR loss below 0.7%.
     */
    const val SEED_CROSS_GENRE_PENALTY = 0.80f
    const val SEED_GENRE_MIN_POOL_SUPPORT = 6
    const val SEED_GENRE_PREFIX_TARGET = 4

    private val GENERIC_ALBUMS = setOf(
        "music", "telegram", "download", "downloads", "unknown", "unknown album",
        "untitled", "no album", "misc", "other", "singles", "the best", "best of",
        "greatest hits", "anthology", "various artists",
    )
    private val GENERIC_ALBUM_PHRASES = listOf(
        "greatest hits", "best of ", "giga hits", "soundtrack hits", "top 500",
        "grandes voix", "plus grands tubes",
    )

    /** True when [album] is blank, a folder placeholder, or a generic hits bucket rather than a cohesive album. */
    fun isGenericAlbum(album: String?): Boolean {
        val norm = album.orEmpty().lowercase().replace(WHITESPACE, " ").trim()
        if (norm.length <= 2 || norm in GENERIC_ALBUMS) return true
        return GENERIC_ALBUM_PHRASES.any { it in norm }
    }

    /** True when two tracks by different artists belong to the same named compilation or soundtrack album. */
    fun sharesCompilationAlbum(a: TrackMeta, b: TrackMeta): Boolean =
        !a.sharesArtistWith(b) &&
            !isGenericAlbum(a.album) &&
            a.album.equals(b.album, ignoreCase = true)

    /**
     * Script-based language detection: Cyrillic → ru, CJK → ja, everything else → en.
     *
     * Deliberately NOT smarter. A diacritic-based Romanian rule was measured and rejected: it split
     * the library's 11 Romanian tracks across en/ro/ru and the resulting in-cluster cross-language
     * penalties hurt more than the mislabelling did. The semantic z-term is the right layer for
     * that distinction.
     */
    fun detectLanguage(title: String?, artist: String?): String {
        val text = (title.orEmpty()) + (artist.orEmpty())
        for (character in text) {
            val code = character.code
            if (code in 0x0400..0x04FF) return "ru"
            if (code in 0x3040..0x30FF || code in 0x4E00..0x9FFF) return "ja"
        }
        return "en"
    }

    /**
     * Coarse genre family, or null when the tag is missing or meaningless.
     *
     * The vocabulary itself lives in [Genres] because library clustering names its clusters with
     * the same families; two copies of that table would drift.
     */
    fun normalizeGenre(genre: String?): String? = Genres.normalize(genre)

    /**
     * Whether the track belongs to the dense cinematic/game/anime cluster. That cluster is a hub in
     * embedding space: it leaks into chains from sparse seeds unless damped.
     */
    fun isHubGenre(genre: String?): Boolean = Genres.isHub(genre)

    private val BRACKETED = Regex("\\s*[\\(\\[][^()\\[\\]]*[\\)\\]]\\s*")
    private val WHITESPACE = Regex("\\s+")

    // reference.strip_brackets (the version-key fix, "versionKey": "v2"), with Python's Unicode \s and \b spelled out.
    private const val PY_SPACE = "[\\t\\n\\u000b\\f\\r\\u001c-\\u001f \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000]"
    private const val PY_NOT_WORD_BEFORE = "(?<![\\p{L}\\p{N}_])"
    private const val PY_NOT_WORD_AFTER = "(?![\\p{L}\\p{N}_])"
    private val BRACKET_GROUP = Regex("$PY_SPACE*[\\(\\[]([^()\\[\\]]*)[\\)\\]]$PY_SPACE*")

    /** A bracket naming a part / volume / chapter / act / movement number or a distinct piece keeps its words ("song (pt. 2)"). */
    private val KEEP_BRACKET = Regex(
        "$PY_NOT_WORD_BEFORE(?:pt\\.?|part|vol\\.?|volume|chapter|chap\\.?|act|movement|mvt\\.?)$PY_SPACE*(?:[0-9]+|[ivxlc]+)$PY_NOT_WORD_AFTER|" +
            "$PY_NOT_WORD_BEFORE(?:intro|interlude|outro|reprise|prelude|overture|skit)$PY_NOT_WORD_AFTER",
    )

    /**
     * A trailing " - qualifier" naming a version of the song ("- Radio Edit", "- Remastered 2011",
     * "- Dirty South Remix", "- From 'Grease'"). A qualifier without a version word, such as a
     * movement's name, is part of the title and stays.
     */
    private val VERSION_SUFFIX = Regex(
        "\\s+[-\u2013\u2014]\\s+[^-\u2013\u2014]*\\b(remix|mix|edit|version|remaster|remastered|live|acoustic|radio|" +
            "single|recording|demo|mono|stereo|extended|instrumental|rework|vip|dub|bootleg|mashup|unplugged|" +
            "session|bonus|deluxe|anniversary|explicit|clean|feat|ft|vs|from)\\b[^-\u2013\u2014]*$",
    )

    /**
     * Title with bracketed qualifiers and trailing version qualifiers stripped, for duplicate detection
     * across releases and versions of one song.
     */
    fun normalizeTitle(title: String?, keepParts: Boolean = false): String {
        val lower = title.orEmpty().lowercase()
        val unbracketed = if (keepParts) lower.replace(BRACKET_GROUP) { if (KEEP_BRACKET.containsMatchIn(it.groupValues[1])) " ${it.groupValues[1]} " else " " }
            else lower.replace(BRACKETED, " ")
        var normalized = unbracketed.replace(WHITESPACE, " ").trim()
        while (true) {
            val stripped = normalized.replace(VERSION_SUFFIX, "").trim()
            if (stripped == normalized || stripped.isEmpty()) return normalized
            normalized = stripped
        }
    }

    /** Canonical artist key shared by pairwise scoring, queue spacing, and per-artist caps. */
    fun normalizeArtist(artist: String?): String =
        artist.orEmpty().lowercase()
            .replace(WHITESPACE, " ")
            .trim()

    /**
     * Pairwise multiplier between the chain's current anchor and a candidate. Base 1.0; the caller
     * clamps and takes the logarithm.
     */
    fun adjustMultiplier(anchor: TrackMeta, candidate: TrackMeta): Float {
        var multiplier = 1.0f
        if (!anchor.album.isNullOrEmpty() && anchor.album == candidate.album && anchor.sharesArtistWith(candidate)) {
            multiplier -= SAME_ALBUM_PENALTY
        }
        if (anchor.sharesArtistWith(candidate)) {
            // Only one such neighbour can appear before artist spacing activates, so this modest
            // confidence signal improves the first hop without turning SMART into "play artist".
            multiplier *= SAME_ARTIST_BONUS
        }
        val anchorGenres = anchor.genreFamilies
        val candidateGenres = candidate.genreFamilies
        if (anchorGenres.isNotEmpty() && candidateGenres.isNotEmpty()) {
            // Soft, by how much the two family sets overlap: the full bonus for identical or nested
            // sets ("Rock" after "Trip Hop; Rock"), the malus for disjoint ones, in between otherwise.
            multiplier *= CROSS_GENRE_MALUS +
                (SAME_GENRE_BONUS - CROSS_GENRE_MALUS) * GenreSets.overlap(anchorGenres, candidateGenres)
        }
        if (!anchor.sharesLanguageWith(candidate)) multiplier *= CROSS_LANGUAGE_PENALTY
        val anchorYear = anchor.eraYear
        val candidateYear = candidate.eraYear
        if (anchorYear != null && candidateYear != null) {
            multiplier *= (1f - ERA_DECADE_PENALTY * abs(anchorYear - candidateYear) / 10f).coerceAtLeast(ERA_MULTIPLIER_FLOOR)
        }
        return multiplier
    }

    /** Number of retrieved candidates that corroborate any of the seed's genre families. */
    fun seedGenreSupport(seedGenres: Set<String>, candidates: Iterable<TrackMeta>): Int {
        if (seedGenres.isEmpty()) return 0
        return candidates.count { candidate ->
            candidate.genreFamilies.any { it in seedGenres }
        }
    }

    /**
     * Seed-intent multiplier for one candidate. Missing tags stay neutral; titles are never read.
     */
    fun seedIntentMultiplier(
        seedGenres: Set<String>,
        poolSupport: Int,
        seedFamilyPicks: Int,
        candidate: TrackMeta,
    ): Float {
        if (seedGenres.isEmpty() || poolSupport < SEED_GENRE_MIN_POOL_SUPPORT) return 1f
        if (seedFamilyPicks >= SEED_GENRE_PREFIX_TARGET) return 1f
        val candidateGenres = candidate.genreFamilies
        if (candidateGenres.isEmpty()) return 1f
        return if (candidateGenres.any { it in seedGenres }) 1f else SEED_CROSS_GENRE_PENALTY
    }
}

/** The metadata the chain reasons about, resolved once per track. */
internal data class TrackMeta(
    val title: String?,
    val artist: String?,
    val album: String?,
    val genre: String?,
    val year: Int?,
    /** For duration-sanity damping only; null (every legacy caller) is neutral. */
    val durationMs: Long? = null,
    /**
     * The first credited individual from the file's tags, when read. Null (every fixture and
     * every unread file) keeps [artistKey] on the display string — the recorded parity replays
     * are unchanged by construction.
     */
    val primaryArtist: String? = null,
    /** First-release year; the era term prefers it so a remaster keeps its real decade. */
    val originalYear: Int? = null,
    /**
     * The credit's artists as resolved against the artist list (ArtistSets: "Queen feat. David Bowie" is Queen and
     * Bowie), primary first, as stable keys; empty for a placeholder or empty credit. Null (every caller without the
     * artist list) keeps the one display-string key, so the recorded parity replays are unchanged.
     */
    val artistSet: List<String>? = null,
    /**
     * The credited artists' sung languages as the artist pack knows them (the engine reads them for the credit's main
     * artists, a feat. guest left out). Null or empty: the script language of the title and credit stands in.
     */
    val artistLanguages: Set<String>? = null,
    /**
     * A credit with no artist (empty or a placeholder) still needs an identity for the title repeat test: its album's
     * most credited artist when the album has credited rows, else the album artist, album or file name. Never an artist
     * for the cap, runs or spacing.
     */
    val dedupKey: Pair<String, String>? = null,
) {
    val language: String = MetadataRerank.detectLanguage(title, artist)

    /** The languages this track compares by: the pack's sung ones ("instrumental" left out), else its script language. */
    val languages: Set<String> = sharedLanguages(artistLanguages, language)

    /**
     * A shared language counts: a Russian and English duo meets either side. The pack's languages ("uk", "ro") and the
     * script guess ("en", "ru", "ja") are different vocabularies, so when either side has no sung pack language the two
     * compare by script, as before 0.9.4 (rule K of smart-research lang/PLAN_LANG).
     */
    fun sharesLanguageWith(other: TrackMeta): Boolean =
        if (explicitlyInstrumental || other.explicitlyInstrumental) true
        else if (!sung || !other.sung) language == other.language
        else languages.any { it in other.languages }

    /** Whether [languages] are the pack's sung languages rather than the script guess. */
    private val sung: Boolean get() = artistLanguages?.any { it != INSTRUMENTAL } == true

    /** Explicit instrumental tracks have no sung lyrics and must not pay script-mismatch penalties. */
    private val explicitlyInstrumental: Boolean get() = !sung && artistLanguages?.contains(INSTRUMENTAL) == true
    val normalizedTitle: String = MetadataRerank.normalizeTitle(title)
    val isHub: Boolean = MetadataRerank.isHubGenre(genre)
    /** Immutable metadata is normalized once instead of reparsed for every candidate at every hop. */
    val genreFamilies: Set<String> = sharedFamilies(genre)

    /**
     * The coarse naming families ([Genres.nameFamilies]) the personal cluster guard was tuned on (PLAN_PERSONAL v6,
     * before genres became sets); the guard keeps them so its thresholds keep their meaning.
     */
    val guardFamilies: Set<String> = sharedNameFamilies(genre)


    /**
     * Artist under the chain's spacing and cap rules. An empty key supplies no artist identity
     * and must not group unrelated untagged tracks under one artist.
     */
    val artistKey: String = if (artistSet != null) artistSet.firstOrNull().orEmpty() else MetadataRerank.normalizeArtist(primaryArtist ?: artist)

    /** Every artist the cap, the run, the spacing and same-artist count this track under; empty = no identity. */
    val artists: List<String> = artistSet ?: if (artistKey.isEmpty()) emptyList() else listOf(artistKey)

    fun hasArtist(key: String): Boolean = key.isNotEmpty() && key in artists

    fun sharesArtistWith(other: TrackMeta): Boolean = artists.any { it in other.artists }

    /** A shared title alone cannot identify a repeat across different or unknown artists. */
    val titleArtistKey: Pair<String, String>? =
        if (normalizedTitle.isNotEmpty() && artistKey.isNotEmpty()) artistKey to normalizedTitle else dedupKey

    /** What era this track belongs to: the recording's year, not the edition's. */
    val eraYear: Int? get() = originalYear ?: year

    private companion object {
        /** The pack's language for instrumental artists: no sung language to compare. */
        const val INSTRUMENTAL = "instrumental"

        /**
         * One genre-family set per distinct genre tag, shared by every track that has it: a pure function of one
         * string, and a snapshot of 50,000 songs held a set per song. Copy-on-write and bounded (genre tags are few);
         * a race only computes a set twice.
         */
        @kotlin.concurrent.Volatile private var families: Map<String?, Set<String>> = emptyMap()
        private const val SHARED_LIMIT = 512

        fun sharedFamilies(genre: String?): Set<String> {
            families[genre]?.let { return it }
            val value = Genres.families(genre)
            val current = families
            if (current.size < SHARED_LIMIT) families = HashMap(current).apply { put(genre, value) }
            return value
        }

        /** As [sharedFamilies], for [guardFamilies]. */
        @kotlin.concurrent.Volatile private var nameFamilies: Map<String?, Set<String>> = emptyMap()

        fun sharedNameFamilies(genre: String?): Set<String> {
            nameFamilies[genre]?.let { return it }
            val value = Genres.nameFamilies(genre)
            val current = nameFamilies
            if (current.size < SHARED_LIMIT) nameFamilies = HashMap(current).apply { put(genre, value) }
            return value
        }

        /** One [languages] set per distinct combination (they are few), shared like [sharedFamilies]. */
        @kotlin.concurrent.Volatile private var languageSets: Map<String, Set<String>> = emptyMap()

        fun sharedLanguages(artistLanguages: Set<String>?, script: String): Set<String> {
            val sung = artistLanguages?.filter { it != INSTRUMENTAL }?.sorted().orEmpty()
            val key = if (sung.isEmpty()) "#$script" else sung.joinToString("|")
            languageSets[key]?.let { return it }
            val value: Set<String> = if (sung.isEmpty()) setOf(script) else sung.toSet()
            val current = languageSets
            if (current.size < SHARED_LIMIT) languageSets = HashMap(current).apply { put(key, value) }
            return value
        }
    }
}

/** Normalized song-version key combining artist key and core title without version qualifiers. */
public fun songVersionKey(
    track: TrackDescriptor,
    artistKey: String = HabitSlots.artistKey(track),
    v2: Boolean = false,
): String {
    val title = MetadataRerank.normalizeTitle(track.title, keepParts = v2)
    return if (title.isEmpty() || artistKey.isEmpty()) "id:${track.id.value}" else "$artistKey|$title"
}
