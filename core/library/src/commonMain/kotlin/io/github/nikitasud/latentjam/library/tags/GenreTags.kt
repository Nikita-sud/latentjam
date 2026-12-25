/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * Reads EVERY genre a file's own tags carry, across the containers the library actually holds.
 *
 * Android's media scanner keeps exactly one genre per track, so a FLAC tagged the correct way —
 * five separate `GENRE` Vorbis fields — reaches the app as just "Electronic". These parsers read
 * the file's own metadata instead: multiple Vorbis `GENRE` fields, ID3v2.4 NUL-separated `TCON`
 * values, ID3v2.3 `(nn)` numeric references, and the semicolon/slash-joined strings sloppy
 * taggers write. Everything funnels into one canonical joined form (see [SEPARATOR]) so a single
 * `genre` string can carry the full list through the rest of the app unchanged.
 */
public object GenreTags {

    /** Canonical list separator inside a joined genre string. */
    public const val SEPARATOR: String = "; "

    /** More values than this is tag spam, not curation; keep the informative head. */
    private const val MAX_GENRES = 8

    /** A single value longer than this is prose (or an essay-length tag), not a genre. */
    private const val MAX_GENRE_LENGTH = 64

    /** As many characters as a "(17)" reference is read for: any number an Int holds, and nothing longer. */
    private const val MAX_REFERENCE_DIGITS = 10

    /**
     * Splits a raw genre string into its individual genres: separators first, then ID3v1
     * numeric references — both the bare `(17)` form and v1 index strings — mapped to names.
     * Returns an empty list for blank/unknown-only input.
     */
    public fun split(raw: String?): List<String> {
        if (raw.isNullOrBlank()) return emptyList()
        // Expand ID3v2.3 "(17)(4)Custom" runs into ';'-separated names before the general
        // split. NEVER a space separator here — "Trip Hop" is one genre, not two.
        val expanded = buildString {
            var index = 0
            while (index < raw.length) {
                val char = raw[index]
                if (char == '(') {
                    // A reference is a number in brackets, so only digits (and a sign) are read on from here, and
                    // no further than a number is long. It used to be "everything up to the next ')'", looked for
                    // from every "(": a field of nothing but "(" was read once per bracket.
                    var close = index + 1
                    if (close < raw.length && (raw[close] == '+' || raw[close] == '-')) close++
                    while (close < raw.length && close - index <= MAX_REFERENCE_DIGITS && raw[close].isDigit()) close++
                    val number = if (close < raw.length && raw[close] == ')') raw.substring(index + 1, close).toIntOrNull() else null
                    if (number != null) {
                        append('\u0000')
                        append(ID3V1_GENRES.getOrNull(number) ?: "")
                        append('\u0000')
                        index = close + 1
                        continue
                    }
                }
                append(char)
                index++
            }
        }
        return expanded
            .split(';', '/', ',', '|', '\u0000')
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .map { value -> value.toIntOrNull()?.let { ID3V1_GENRES.getOrNull(it) } ?: value }
            .filter { it.isNotEmpty() && it.length <= MAX_GENRE_LENGTH && !it.isUnknown() }
            .distinctByLowercase()
            .take(MAX_GENRES)
    }

    /** The genre an ID3v1 [number] stands for, or null when the table has no such number. */
    internal fun ofNumber(number: Int): String? = ID3V1_GENRES.getOrNull(number)

    /** Joins split genres back into the canonical single-string form, or null when empty. */
    public fun canonical(genres: List<String>): String? =
        genres.takeIf { it.isNotEmpty() }?.joinToString(SEPARATOR)

    /**
     * All `GENRE` fields of a FLAC file's Vorbis comment block, in file order, already split
     * and deduplicated. Null when [source] is not a FLAC stream or carries no comment block.
     *
     * Walks the metadata blocks from the stream head: 4-byte magic, then per block a 1-byte
     * last/type header and a 24-bit big-endian length. The comment body is Vorbis binary:
     * little-endian u32 lengths framing UTF-8 `KEY=value` entries.
     */
    public fun flacGenres(source: ByteSource): List<String>? {
        val magic = source.read(4) ?: return null
        if (!magic.contentEquals(FLAC_MAGIC)) return null
        return flacCommentsAfterMagic(source)
            ?.filter { (key, _) -> key.equals("GENRE", ignoreCase = true) }
            ?.map { it.second }
            ?.finish()
    }

    /**
     * Container-sniffing entry point: reads the first bytes itself and dispatches to the FLAC
     * walk, the ID3 prefix parser, or the Ogg comment reader. This is the one function platform readers
     * call — they only adapt their stream to [ByteSource].
     */
    public fun embeddedGenres(source: ByteSource): List<String>? =
        embeddedComments(source)
            ?.filter { (key, _) -> key.equals("GENRE", ignoreCase = true) }
            ?.map { it.second }
            ?.finish()

    /**
     * Every embedded tag fact as uniform `(KEY, value)` entries — Vorbis comments verbatim,
     * ID3 frames mapped onto the same vocabulary (`TCON`→GENRE, `TPE1` values→ARTIST each,
     * `TXXX` by its description, `TDOR`/`TORY`→TDOR, `TDRC`/`TYER`→TDRC, `TLAN`→LANGUAGE,
     * `TPE2`→ALBUMARTIST). One file open serves every consumer.
     */
    public fun embeddedComments(source: ByteSource): List<Pair<String, String>>? {
        val magic = source.read(4) ?: return null
        return when {
            magic.contentEquals(FLAC_MAGIC) -> flacCommentsAfterMagic(source)
            magic.contentEquals(OGG_MAGIC) -> oggComments(source)
            magic.size == 4 && magic[0] == 'I'.code.toByte() &&
                magic[1] == 'D'.code.toByte() && magic[2] == '3'.code.toByte() -> {
                val headerRest = source.read(Id3Tags.HEADER_SIZE - 4) ?: return null
                val header = magic + headerRest
                val tagLength = Id3Tags.tagLength(header) ?: return null
                if (tagLength <= header.size || tagLength > MAX_ID3_PREFIX) return null
                val body = source.read(tagLength - header.size) ?: return null
                val comments = id3Comments(header + body) ?: return null
                // As the positional reader: an ID3 tag in front of FLAC or Ogg leaves its stream's
                // own comments unread.
                val after = source.readUpTo(4)
                val wrapped = after.contentEquals(FLAC_MAGIC) || after.contentEquals(OGG_MAGIC)
                if (wrapped) comments + (INCOMPLETE to "") else comments
            }
            else -> null
        }
    }

    /**
     * [embeddedComments] over a file that allows positional reads: identical entries, but an ID3
     * tag is read frame by frame and only its text frames are loaded (see [Id3FactsPrefix]), so a
     * song's cover art is never pulled into memory to learn its genres.
     */
    public fun embeddedComments(source: RandomAccessSource): List<Pair<String, String>>? {
        val magic = source.read(0, 3) ?: return null
        if (Id3Codec.looksLikeTag(magic)) {
            val comments = Id3FactsPrefix.read(source, MAX_ID3_PREFIX)?.let(::id3Comments) ?: return null
            // An ID3 tag in front of FLAC or Ogg: the stream's own comments are what the system
            // scanner reads there, and they are not read here.
            val tagLength = source.read(0, Id3Tags.HEADER_SIZE)?.let(Id3Tags::tagLength)
            val after = tagLength?.let { source.read(it.toLong(), 4) }
            val wrapped = after != null && (after.contentEquals(FLAC_MAGIC) || after.contentEquals(OGG_MAGIC))
            return if (wrapped) comments + (INCOMPLETE to "") else comments
        }
        return embeddedComments(SequentialSource(source))
    }

    /** Reads a [RandomAccessSource] front to back, as the stream readers expect. */
    private class SequentialSource(private val source: RandomAccessSource) : ByteSource {
        private var position = 0L

        override fun read(count: Int): ByteArray? =
            source.read(position, count)?.also { position += count }

        override fun readUpTo(count: Int): ByteArray {
            val available = (source.length - position).coerceIn(0L, count.toLong()).toInt()
            return (source.read(position, available) ?: ByteArray(0)).also { position += it.size }
        }

        override fun skip(count: Long): Boolean {
            if (count < 0 || position + count > source.length) return false
            position += count
            return true
        }
    }

    private fun id3Comments(prefix: ByteArray): List<Pair<String, String>>? {
        val info = Id3Tags.read(prefix) ?: return null
        val comments = ArrayList<Pair<String, String>>()
        info.genre?.let { comments.add("GENRE" to it) }
        info.album?.let { comments.add("TALB" to it) }
        Id3Tags.artistValues(prefix).forEach { comments.add("ARTIST" to it) }
        Id3Tags.originalYearText(prefix)?.let { comments.add("TDOR" to it) }
        info.year?.let { comments.add("TDRC" to it) }
        Id3Tags.textValues(prefix, "TLAN").forEach { comments.add("LANGUAGE" to it) }
        Id3Tags.textValues(prefix, "TPE2").forEach { comments.add("ALBUMARTIST" to it) }
        for ((description, value) in Id3Tags.userTexts(prefix)) {
            comments.add(description.uppercase() to value)
        }
        return comments
    }

    internal fun flacCommentsAfterMagic(source: ByteSource): List<Pair<String, String>>? {
        // The rules of the tag codec's own walk (FlacTagCodec): a stream opens with its one 34-byte
        // STREAMINFO, type 127 is invalid, and a chain has an end. Without them a file whose chain
        // runs into zeros reads as empty STREAMINFO blocks, four bytes at a time, to its last byte.
        repeat(FLAC_MAX_BLOCKS) { index ->
            val header = source.read(4) ?: return null
            val last = header[0].toInt() and 0x80 != 0
            val type = header[0].toInt() and 0x7F
            val length = ((header[1].toInt() and 0xFF) shl 16) or
                ((header[2].toInt() and 0xFF) shl 8) or
                (header[3].toInt() and 0xFF)
            if (type == FLAC_INVALID || (index == 0) != (type == FLAC_STREAMINFO) ||
                (index == 0 && length != FLAC_STREAMINFO_LENGTH)
            ) {
                return null
            }
            if (type == FLAC_VORBIS_COMMENT) {
                if (length > MAX_COMMENT_BLOCK) return null
                val body = source.read(length) ?: return null
                return vorbisComments(body, 0)
            }
            if (last) return null
            if (!source.skip(length.toLong())) return null
        }
        return null
    }

    /** Every genre of an Ogg (Vorbis or Opus) file, or of as much of one as [prefix] holds. */
    public fun oggGenres(prefix: ByteArray): List<String>? {
        val source = SequentialSource(ByteArraySource(prefix))
        if (source.read(OGG_MAGIC.size)?.contentEquals(OGG_MAGIC) != true) return null
        return oggComments(source)
            ?.filter { (key, _) -> key.equals("GENRE", ignoreCase = true) }
            ?.map { it.second }
            ?.finish()
    }

    /** The comments of an Ogg file, pictures and oversized entries passed over; [source] stands after its first "OggS". */
    private fun oggComments(source: ByteSource): List<Pair<String, String>>? =
        OggCommentReader.read(source, MAX_OGG_ENTRY, MAX_OGG_ENTRIES)

    /** Genres from an ID3v2 tag prefix, split from the flattened `TCON` text. */
    public fun id3Genres(prefix: ByteArray): List<String>? {
        val genre = Id3Tags.read(prefix)?.genre ?: return null
        return split(genre).takeIf { it.isNotEmpty() }
    }

    /** Streaming byte access, so a FLAC walk can skip megabyte cover-art blocks unread. */
    public interface ByteSource {
        /** Exactly [count] bytes, or null at a short read. */
        public fun read(count: Int): ByteArray?

        /** Up to [count] bytes — shorter (possibly empty) at end of stream, never null. */
        public fun readUpTo(count: Int): ByteArray

        /** Advances past [count] bytes; false when the stream ends first. */
        public fun skip(count: Long): Boolean
    }

    /**
     * The entry that marks a comment list cut short (a block past the prefix read, a damaged entry):
     * the facts it holds are real, but an absent field may only be unread. Its key cannot occur in a
     * real tag.
     */
    internal const val INCOMPLETE = "\u0000INCOMPLETE"

    private fun ArrayList<Pair<String, String>>.incomplete(): List<Pair<String, String>> =
        apply { add(INCOMPLETE to "") }

    private fun vorbisComments(body: ByteArray, start: Int): List<Pair<String, String>>? {
        var offset = start
        val vendorLength = body.readLeU32(offset) ?: return null
        offset += 4 + vendorLength
        val count = body.readLeU32(offset) ?: return null
        offset += 4
        if (count > MAX_COMMENT_COUNT) return null
        val entries = ArrayList<Pair<String, String>>()
        repeat(count) {
            val length = body.readLeU32(offset) ?: return entries.incomplete()
            offset += 4
            if (length > MAX_COMMENT_BLOCK || offset + length > body.size) return entries.incomplete()
            val entry = body.decodeToString(offset, offset + length)
            offset += length
            val equals = entry.indexOf('=')
            if (equals > 0) {
                entries.add(entry.substring(0, equals) to entry.substring(equals + 1))
            }
        }
        return entries
    }

    private fun List<String>.finish(): List<String>? =
        flatMap { split(it) }.distinctByLowercase().take(MAX_GENRES).takeIf { it.isNotEmpty() }

    private fun ByteArray.readLeU32(offset: Int): Int? {
        if (offset < 0 || offset + 4 > size) return null
        val value = (this[offset].toInt() and 0xFF) or
            ((this[offset + 1].toInt() and 0xFF) shl 8) or
            ((this[offset + 2].toInt() and 0xFF) shl 16) or
            ((this[offset + 3].toInt() and 0xFF) shl 24)
        return value.takeIf { it in 0..MAX_SANE_U32 }
    }

    private fun String.isUnknown(): Boolean =
        equals("<unknown>", ignoreCase = true) ||
            equals("unknown", ignoreCase = true) ||
            equals("undefined", ignoreCase = true) ||
            equals("genre", ignoreCase = true)

    private fun List<String>.distinctByLowercase(): List<String> {
        val seen = HashSet<String>()
        return filter { seen.add(it.lowercase()) }
    }

    private val FLAC_MAGIC = byteArrayOf(0x66, 0x4C, 0x61, 0x43) // "fLaC"
    private const val FLAC_VORBIS_COMMENT = 4
    private const val FLAC_STREAMINFO = 0
    private const val FLAC_INVALID = 127
    private const val FLAC_STREAMINFO_LENGTH = 34

    /** Metadata blocks walked before a chain is taken for damaged; the tag codec's own bound. */
    private const val FLAC_MAX_BLOCKS = 10_000
    private val OGG_MAGIC = byteArrayOf(0x4F, 0x67, 0x67, 0x53) // "OggS"
    private const val MAX_COMMENT_BLOCK = 1 shl 20

    /** No fact is longer; what is (lyrics, a picture under another name) is passed over unread. */
    private const val MAX_OGG_ENTRY = 64 * 1024

    /** What one Ogg file's entries may take in memory together. */
    private const val MAX_OGG_ENTRIES = 256 * 1024
    private const val MAX_ID3_PREFIX = 8 * 1024 * 1024
    private const val MAX_COMMENT_COUNT = 512
    private const val MAX_SANE_U32 = Int.MAX_VALUE - 8

    /** The ID3v1 genre table (0–79) plus the Winamp extensions (80–191), the later ones as Media3's Id3Util has them. */
    private val ID3V1_GENRES = listOf(
        "Blues", "Classic Rock", "Country", "Dance", "Disco", "Funk", "Grunge", "Hip-Hop",
        "Jazz", "Metal", "New Age", "Oldies", "Other", "Pop", "R&B", "Rap",
        "Reggae", "Rock", "Techno", "Industrial", "Alternative", "Ska", "Death Metal", "Pranks",
        "Soundtrack", "Euro-Techno", "Ambient", "Trip-Hop", "Vocal", "Jazz+Funk", "Fusion",
        "Trance", "Classical", "Instrumental", "Acid", "House", "Game", "Sound Clip", "Gospel",
        "Noise", "Alternative Rock", "Bass", "Soul", "Punk", "Space", "Meditative",
        "Instrumental Pop", "Instrumental Rock", "Ethnic", "Gothic", "Darkwave",
        "Techno-Industrial", "Electronic", "Pop-Folk", "Eurodance", "Dream", "Southern Rock",
        "Comedy", "Cult", "Gangsta", "Top 40", "Christian Rap", "Pop/Funk", "Jungle",
        "Native American", "Cabaret", "New Wave", "Psychedelic", "Rave", "Showtunes", "Trailer",
        "Lo-Fi", "Tribal", "Acid Punk", "Acid Jazz", "Polka", "Retro", "Musical",
        "Rock & Roll", "Hard Rock", "Folk", "Folk-Rock", "National Folk", "Swing", "Fast Fusion",
        "Bebop", "Latin", "Revival", "Celtic", "Bluegrass", "Avantgarde", "Gothic Rock",
        "Progressive Rock", "Psychedelic Rock", "Symphonic Rock", "Slow Rock", "Big Band",
        "Chorus", "Easy Listening", "Acoustic", "Humour", "Speech", "Chanson", "Opera",
        "Chamber Music", "Sonata", "Symphony", "Booty Bass", "Primus", "Porn Groove", "Satire",
        "Slow Jam", "Club", "Tango", "Samba", "Folklore", "Ballad", "Power Ballad",
        "Rhythmic Soul", "Freestyle", "Duet", "Punk Rock", "Drum Solo", "A cappella",
        "Euro-House", "Dance Hall",
        "Goa", "Drum & Bass", "Club-House", "Hardcore", "Terror", "Indie", "BritPop", "Afro-Punk",
        "Polsk Punk", "Beat", "Christian Gangsta Rap", "Heavy Metal", "Black Metal", "Crossover",
        "Contemporary Christian", "Christian Rock", "Merengue", "Salsa", "Thrash Metal", "Anime",
        "Jpop", "Synthpop", "Abstract", "Art Rock", "Baroque", "Bhangra", "Big beat", "Breakbeat",
        "Chillout", "Downtempo", "Dub", "EBM", "Eclectic", "Electro", "Electroclash", "Emo",
        "Experimental", "Garage", "Global", "IDM", "Illbient", "Industro-Goth", "Jam Band",
        "Krautrock", "Leftfield", "Lounge", "Math Rock", "New Romantic", "Nu-Breakz", "Post-Punk",
        "Post-Rock", "Psytrance", "Shoegaze", "Space Rock", "Trop Rock", "World Music",
        "Neoclassical", "Audiobook", "Audio theatre", "Neue Deutsche Welle", "Podcast",
        "Indie-Rock", "G-Funk", "Dubstep", "Garage Rock", "Psybient",
    )
}
