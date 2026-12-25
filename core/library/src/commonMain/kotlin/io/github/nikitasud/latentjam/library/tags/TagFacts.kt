/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * The tag facts the system scanner loses, read in ONE pass over a file's metadata.
 *
 * - [genres]: every genre the file carries (see [GenreTags] for the container rules and the cap
 *   every genre reader applies).
 * - [artists]: the credited individuals, from the Picard `ARTISTS` convention — Vorbis
 *   `ARTISTS` fields, an ID3 `TXXX:ARTISTS` frame, or a genuinely multi-valued `TPE1`. The
 *   DISPLAY credit ("Gorillaz feat. Bootie Brown") is a different field and stays untouched;
 *   a lone display string is never guessed apart, because "feat."-cutting a band name is how
 *   taggers ruin libraries.
 * - [originalYear]: the recording's first release year (`ORIGINALDATE`/`ORIGINALYEAR`,
 *   ID3 `TDOR`/`TORY`), as opposed to the edition year the scanner reports — a 2012 remaster
 *   of a 1987 song is a 1987 song to anything reasoning about eras.
 * - [albumArtist]: the album's artist verbatim (`ALBUMARTIST`, ID3 `TPE2`); null when absent.
 * - [year]: the file's own (edition) year — Vorbis `DATE`/`YEAR`, ID3 `TDRC`/`TYER`. The system
 *   scanner normally reports it, but Android 16's MediaStore leaves it empty for every MP3, FLAC
 *   and Opus file, so this is the fallback when it does.
 * - [album]: the album the file itself names (`ALBUM`, ID3 `TALB`). The scanner reports a folder's
 *   name for a file without one, so only the file can tell a real album from a folder.
 */
public data class EmbeddedTagFacts(
    public val genres: List<String> = emptyList(),
    public val artists: List<String> = emptyList(),
    public val originalYear: Int? = null,
    /** The `LANGUAGE`/`TLAN` value verbatim (`rus`, `eng`, `English`); null when absent. */
    public val language: String? = null,
    /** The album's artist verbatim (`ALBUMARTIST`, ID3 `TPE2`); null when absent. */
    public val albumArtist: String? = null,
    /** The file's own year (`DATE`/`YEAR`, ID3 `TDRC`/`TYER`); null when absent or unreadable. */
    public val year: Int? = null,
    /** The album the file names (`ALBUM`, ID3 `TALB`); null when it names none. */
    public val album: String? = null,
    /**
     * False when the tag was read only in part, so a null [album] may be one not reached: the file
     * must not be taken for one that names no album.
     */
    public val albumKnown: Boolean = true,
    /**
     * How long the file plays, from its own header; null when the reader has no path for it (today only MP4 has
     * one). The system scanner reports no length for a format it cannot decode (Apple Lossless on Android), so
     * this is the fallback where it reported none. Not a tag: it does not count for [isEmpty].
     */
    public val durationMs: Long? = null,
) {
    public val isEmpty: Boolean
        get() = genres.isEmpty() && artists.isEmpty() && originalYear == null && language == null &&
            albumArtist == null && year == null && album == null
}

public object TagFacts {

    /**
     * Bounds that reject placeholder garbage ("0000", "9999"), nothing more. Deliberately wide:
     * classical tagging routinely puts the COMPOSITION year in the original-date field (Bach,
     * 1707 — that is the intent, keep it), and an app should not carry its own Y2K — the upper
     * bound is far enough out that nobody alive maintains this line under deadline.
     */
    private val YEAR_RANGE = 1000..2999

    private const val MAX_ARTISTS = 10

    /** The names an album artist is written under, the one that counts first. */
    private val ALBUM_ARTIST_KEYS = listOf("ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST", "TPE2")

    /**
     * The same cap the genre readers apply (see [GenreTags]): more values than this in one file is
     * tag spam, not curation, and the list is carried into the library as one joined string.
     */
    private const val MAX_GENRES = 8

    /** A language field is a code or a name; anything longer is a comment that lost its way. */
    private const val MAX_LANGUAGE_CHARS = 32

    /**
     * Container-sniffing single-pass read: FLAC block walk, ID3 prefix, or Ogg comments — the same
     * dispatch as [GenreTags.embeddedGenres], returning every fact in one file open.
     */
    public fun embedded(source: GenreTags.ByteSource): EmbeddedTagFacts? {
        val comments = GenreTags.embeddedComments(source) ?: return null
        return fromComments(comments)
    }

    /**
     * [embedded] over positional reads; an ID3 tag's pictures are never loaded. An MP4 file, which
     * the one-pass reader has no path for, answers only whether it names an album and which lists it
     * stores ([Mp4AlbumProbe]), and so does every other file that reader does not take ([albumAlone]).
     *
     * A file that was read always gets an answer, so it is read once per revision: one whose album
     * cannot be judged says so ([EmbeddedTagFacts.albumKnown] false). Only a [source] that fails
     * (it throws) gives none, and null is kept for callers that tell "could not read" by it.
     */
    public fun embedded(source: RandomAccessSource): EmbeddedTagFacts? {
        val comments = GenreTags.embeddedComments(source) ?: return Mp4AlbumProbe.read(source) ?: albumAlone(source)
        return fromComments(comments)
    }

    /**
     * What a file none of the facts readers takes says of its album, and nothing else.
     *
     * - An MP3 or ADTS stream with no ID3v2 tag in front, the commonest file with neither album nor
     *   cover: it names the album of its ID3v1 trailer, or none. MediaStore files such a song under
     *   its folder's name, and while this read as "could not read" nothing could tell (issue #39).
     * - An ID3v2.2 tag: its `TAL` frame ([Id3v22AlbumProbe]).
     * - Anything else (a tag the strict reader refuses, WAV, WMA): read, but it cannot be told.
     */
    private fun albumAlone(source: RandomAccessSource): EmbeddedTagFacts {
        Id3v22AlbumProbe.read(source)?.let { return it }
        val head = source.read(0, minOf(source.length, TagCodec.HEAD_BYTES.toLong()).toInt())
        if (head != null && !Id3Codec.looksLikeTag(head) && Id3Tags.canPrependTag(head)) {
            val snapshot = Id3TagCodec.read(source)
            if (snapshot.refusal == null) {
                return EmbeddedTagFacts(album = snapshot.album?.trim()?.takeIf { it.isNotEmpty() })
            }
        }
        return EmbeddedTagFacts(albumKnown = false)
    }

    /** Facts from decoded `KEY=value`-style entries (Vorbis comments or mapped ID3 frames). */
    internal fun fromComments(comments: List<Pair<String, String>>): EmbeddedTagFacts {
        val genres = ArrayList<String>()
        val artistsPlural = ArrayList<String>()
        val artistFields = ArrayList<String>()
        var originalYear: Int? = null
        var language: String? = null
        var albumArtist: String? = null
        var albumArtistRank = Int.MAX_VALUE
        var year: Int? = null
        var album: String? = null
        var complete = true
        for ((rawKey, value) in comments) {
            when (rawKey.uppercase()) {
                "GENRE" -> genres.add(value)
                "ARTISTS" -> artistsPlural.addAll(splitArtists(value))
                "ARTIST" -> artistFields.add(value.trim())
                "ORIGINALYEAR", "ORIGINALDATE", "TDOR", "TORY" ->
                    if (originalYear == null) originalYear = parseYear(value)
                "DATE", "YEAR", "TDRC", "TYER" ->
                    if (year == null) year = parseYear(value)
                in ALBUM_ARTIST_KEYS -> {
                    // By the name of the field, as the tag editor reads it, not by which of them the file has first.
                    val rank = ALBUM_ARTIST_KEYS.indexOf(rawKey.uppercase())
                    val name = value.trim()
                    if (rank < albumArtistRank && name.isNotEmpty()) {
                        albumArtist = name
                        albumArtistRank = rank
                    }
                }
                GenreTags.INCOMPLETE -> complete = false
                "ALBUM", "TALB" ->
                    if (album == null) album = value.trim().takeIf { it.isNotEmpty() }
                "LANGUAGE", "TLAN" ->
                    if (language == null) language = value.trim().takeIf { it.isNotEmpty() && it.length <= MAX_LANGUAGE_CHARS }
            }
        }
        // Multiple ARTIST fields are a legitimate multi-credit; a single one is the display
        // string and carries no split information.
        val artists = when {
            artistsPlural.isNotEmpty() -> artistsPlural
            artistFields.size > 1 -> artistFields
            else -> emptyList()
        }
        return EmbeddedTagFacts(
            genres = genres.flatMap { GenreTags.split(it) }.distinctBy { it.lowercase() }.take(MAX_GENRES),
            artists = artists
                .map { it.trim() }
                .filter { it.isNotEmpty() }
                .distinctBy { it.lowercase() }
                .take(MAX_ARTISTS),
            originalYear = originalYear,
            language = language,
            albumArtist = albumArtist,
            year = year,
            album = album,
            albumKnown = complete || album != null,
        )
    }

    /**
     * `TXXX:ARTISTS` values arrive NUL- or semicolon-joined; both are list separators. A space
     * never is — "Bootie Brown" is one person.
     */
    internal fun splitArtists(value: String): List<String> =
        value.split('\u0000', ';')
            .map { it.trim() }
            .filter { it.isNotEmpty() }

    internal fun parseYear(value: String): Int? {
        val digits = value.trim().take(4)
        val year = digits.toIntOrNull() ?: return null
        return year.takeIf { it in YEAR_RANGE }
    }
}
