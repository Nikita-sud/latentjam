/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.smart.text.nameKey

/**
 * Which of [tracks] their own tags and names tell to be different parts of one work. The sound cannot: two parts of
 * an audiobook, read by one voice and cut to one length, are as near to each other as two encodes of one song, and
 * the duplicate finder took them for copies.
 *
 * Asked only about pairs the audio already matches, so nothing is worked out for a track that sounds like no other.
 */
internal class ReleaseParts(private val tracks: List<TrackDescriptor>) {
    private val byId by lazy { tracks.associateById() }
    private val albumKeys by lazy { LibraryCatalog.albumKeys(tracks) }
    private val byFolder by lazy { tracks.groupBy { folderOf(it) } }
    private val facts = HashMap<TrackId, Facts>()
    private val fileNames = HashMap<Folder, Set<String>>()
    private val numberedNames = HashMap<Folder, List<NumberedName>>()
    private val countedParts = HashMap<Folder, Set<Pair<String, List<String>>>>()
    private val byAlbumTitle by lazy { tracks.groupBy { LibraryCatalog.albumTitleKey(it) } }
    private val volumes = HashMap<String, Volume>()

    /**
     * True when [a] and [b] are different parts:
     * - their albums have one title and their disc and track numbers, both known, differ, and either they lie together
     *   as one release or neither title holds the other. A song that has another number on an edition kept elsewhere
     *   has its title there too, so it stays a copy;
     * - their albums have one title and their own titles differ only in a number ("Part 1", "Part 2"), wherever the
     *   files lie: a book kept as FLAC and as MP3 has every part twice, and part 1 of one is no copy of part 2 of
     *   the other;
     * - their albums are volumes of one series ([areInTwoVolumes]) and their titles are those of parts, not of songs;
     * - without numbers to go by, they lie in one folder and their file names differ only in a number that is not a
     *   copy mark ([NumberedName]), or in a "(1)" that counts parts there ([NumberedName.countsParts]).
     */
    fun areDifferent(a: TrackId, b: TrackId): Boolean {
        val left = factsOf(a) ?: return false
        val right = factsOf(b) ?: return false
        if (left.albumTitle != right.albumTitle) return areInTwoVolumes(left, right)
        val samePlace = left.samePlaceAs(right)
        if (left.albumTitle != null) {
            if (samePlace == false && (left.liesWith(right) || left.isTitledApartFrom(right))) return true
            if (differOnlyInPart(left, right, left.title, right.title)) return true
        }
        return samePlace != true && left.folder == right.folder &&
            (
                differOnlyInPart(left, right, left.file, right.file) && !differOnlyInBitrate(left, right) ||
                    differOnlyInCountedPart(left, right)
                )
    }

    /** Whether the file names, in one folder, differ only in the "(1)" at their end, and it counts parts there. */
    private fun differOnlyInCountedPart(left: Facts, right: Facts): Boolean {
        val leftName = left.file ?: return false
        val rightName = right.file ?: return false
        val leftCount = leftName.counted ?: return false
        val rightCount = rightName.counted ?: return false
        if (leftCount.trimStart('0') == rightCount.trimStart('0') || leftName.unmarked != rightName.unmarked) return false
        return leftName.unmarked in countedParts.getOrPut(left.folder) {
            numberedNamesIn(left.folder).groupBy({ it.unmarked }, { it.counted }).filterValues(NumberedName::countsParts).keys
        }
    }

    private fun numberedNamesIn(folder: Folder): List<NumberedName> = numberedNames.getOrPut(folder) {
        byFolder[folder].orEmpty().mapNotNull { track -> track.fileName?.let { NumberedName(stemOf(it)) } }
    }

    /**
     * Whether the file names, in one folder, differ only in the bitrate they end in ("Song 128", "Song 320"). A book
     * has a part 128 and a part 160 too, but then the folder holds parts whose numbers are no bitrates.
     */
    private fun differOnlyInBitrate(left: Facts, right: Facts): Boolean {
        val leftName = left.file ?: return false
        val rightName = right.file ?: return false
        if (!leftName.endsInBitrate || !rightName.endsInBitrate) return false
        if (leftName.differsOnlyInNumberFrom(rightName, exceptLast = true)) return false
        return numberedNamesIn(left.folder).none { !it.endsInBitrate && it.differsOnlyInNumberFrom(leftName, exceptLast = false) }
    }

    /**
     * Whether the album titles differ only in a number ("Book 1" and "Book 2") and the titles tell two parts: they
     * have nothing in common or differ in a number, or both only count or repeat what their volume is called
     * ([Volume.countsParts]). One song on two numbered compilations has its own title on both and stays a copy.
     */
    private fun areInTwoVolumes(left: Facts, right: Facts): Boolean {
        val leftVolume = volumeOf(left) ?: return false
        val rightVolume = volumeOf(right) ?: return false
        if (!leftVolume.name.differsOnlyInNumberFrom(rightVolume.name, exceptLast = false)) return false
        return left.isTitledApartFrom(right) || differOnlyInPart(left, right, left.title, right.title) ||
            (leftVolume.countsParts(left) && rightVolume.countsParts(right))
    }

    private fun volumeOf(facts: Facts): Volume? =
        facts.albumTitle?.let { title -> volumes.getOrPut(title) { Volume(title, byAlbumTitle[title].orEmpty()) } }

    /** One album title of a series, and what the titles of its [tracks] are like. */
    private class Volume(title: String, tracks: List<TrackDescriptor>) {
        val name = NumberedName(withNumeralsAsDigits(title), copyMarks = false)
        private val titles = tracks.mapNotNullTo(HashSet()) { nameKey(it.title) }
        private val places = tracks.mapNotNullTo(HashSet()) { track -> track.trackNumber?.let { (track.discNumber ?: 1) to it } }
        private val series = titles.map { NumberedName(it) }.groupBy { it.text }

        /**
         * Whether the title of [part], a track of this volume, names no song: it has the track's own number in it, or
         * others of the volume differ from it only in their number ("Chapter 3"), or the whole volume has one title,
         * for more than one track or taken from the name of the series.
         */
        fun countsParts(part: Facts): Boolean {
            val title = part.title ?: return false
            if (part.trackNumber != null && title.holds(part.trackNumber)) return true
            if (series[title.text].orEmpty().any { it.differsOnlyInNumberFrom(title, exceptLast = false) }) return true
            return titles.size == 1 && (places.size > 1 || name.withoutLastNumber in titles)
        }
    }

    private fun factsOf(id: TrackId): Facts? =
        facts[id] ?: byId[id]?.let { track -> Facts(track, albumKeys[id]).also { facts[id] = it } }

    private fun differOnlyInPart(left: Facts, right: Facts, leftName: NumberedName?, rightName: NumberedName?): Boolean {
        if (leftName == null || rightName == null || !leftName.differsOnlyInNumberFrom(rightName, exceptLast = false)) {
            return false
        }
        // "song 2" and "song 3" beside "song" are what a file manager calls its copies.
        val copies = isCopyOfNeighbour(left, leftName) || isCopyOfNeighbour(right, rightName)
        return !copies || leftName.differsOnlyInNumberFrom(rightName, exceptLast = true)
    }

    private fun isCopyOfNeighbour(facts: Facts, name: NumberedName): Boolean {
        val original = name.withoutLastNumber ?: return false
        return original in fileNames.getOrPut(facts.folder) {
            byFolder[facts.folder].orEmpty().mapNotNullTo(HashSet()) { track -> track.fileName?.let { stemOf(it).lowercase() } }
        }
    }

    private data class Folder(val volume: String, val path: String)

    private fun folderOf(track: TrackDescriptor) =
        Folder(track.storageVolume.orEmpty(), track.folderPath.orEmpty().trim('/'))

    private fun stemOf(fileName: String): String = fileName.substringBeforeLast('.')

    private inner class Facts(private val track: TrackDescriptor, private val album: String?) {
        val folder: Folder = folderOf(track)
        val albumTitle: String? = LibraryCatalog.albumTitleKey(track)
        val title: NumberedName? = track.title?.let { NumberedName(it) }
        val file: NumberedName? = track.fileName?.let { NumberedName(stemOf(it)) }
        val trackNumber: Int? = track.trackNumber
        private val titleKey: String? = nameKey(track.title)
        private val folderName: NumberedName = NumberedName(folder.path.substringAfterLast('/'))

        /** Whether both have one track number on one disc; null when a number is not known. An unknown disc may be any. */
        fun samePlaceAs(other: Facts): Boolean? {
            val number = track.trackNumber ?: return null
            val otherNumber = other.track.trackNumber ?: return null
            return number == otherNumber && !statesAnotherDiscThan(other)
        }

        private fun statesAnotherDiscThan(other: Facts): Boolean {
            val disc = track.discNumber ?: return false
            val otherDisc = other.track.discNumber ?: return false
            return disc != otherDisc
        }

        /** Whether the two are one release for the Albums tab and are kept as one: in one folder, or in two of its disc folders. */
        fun liesWith(other: Facts): Boolean {
            if (album != other.album) return false
            if (folder == other.folder) return true
            return folder.volume == other.folder.volume &&
                folder.path.substringBeforeLast('/', "") == other.folder.path.substringBeforeLast('/', "") &&
                (statesAnotherDiscThan(other) || folderName.differsOnlyInNumberFrom(other.folderName, exceptLast = false))
        }

        /** Whether both titles are known and neither holds the other, as "Song (Remastered)" holds "Song". */
        fun isTitledApartFrom(other: Facts): Boolean {
            val mine = titleKey ?: return false
            val theirs = other.titleKey ?: return false
            return theirs !in mine && mine !in theirs
        }
    }
}

/**
 * A name as its text and the numbers in it, to tell "Part 001" from "Part 002". Marks of a copy at its end are left
 * out first: "song (1)", "song copy" and "song - Copy (2)" are all "song". A number that is no part's stays text:
 * one of more than [MAX_PART_DIGITS] digits (a date, an id), a bitrate ("320 kbps") and the count of the day's messages
 * in a file WhatsApp saved ("AUD-20240101-WA0007").
 */
internal class NumberedName(name: String, copyMarks: Boolean) {
    /** For the names of files and tracks; in an album's title "(1)" is a number like any other. */
    constructor(name: String) : this(name, copyMarks = true)

    /** The name with every number in it replaced by one and the same character. */
    val text: String
    private val numbers: List<String>

    /** The name without the number it ends in, null when it ends in none: the original's, where the number marks a copy. */
    val withoutLastNumber: String?

    /** Whether the name ends in a number that is a usual bitrate, with no unit to say that it is one. */
    val endsInBitrate: Boolean

    /**
     * The number of the "(1)" left out, as it is written: of a copy, or of a part ([countsParts]). Null for that of a
     * "copy (2)" and for one too long for a part.
     */
    val counted: String?

    /** The name without its marks of a copy. */
    val unmarked: Pair<String, List<String>> get() = text to numbers

    init {
        val spelled = name.trim().lowercase()
        val (plain, count) = if (copyMarks) withoutCopyMarks(spelled) else spelled to null
        counted = count?.takeIf { it.length <= MAX_PART_DIGITS }
        val words = StringBuilder(plain.length)
        val found = ArrayList<String>()
        var at = 0
        while (at < plain.length) {
            if (!isDigit(plain[at])) {
                words.append(plain[at++])
                continue
            }
            var end = at
            while (end < plain.length && isDigit(plain[end])) end++
            val number = plain.substring(at, end).trimStart('0')
            if (number.length > MAX_PART_DIGITS || isRate(plain, end) || words.endsWith(MESSAGE_COUNT)) {
                words.append(number)
            } else {
                words.append(NUMBER)
                found += number
            }
            at = end
        }
        text = words.toString()
        numbers = found
        withoutLastNumber = if (text.endsWith(NUMBER)) {
            plain.dropLastWhile { isDigit(it) }.trimEnd { !it.isLetterOrDigit() }.takeIf { it.isNotEmpty() }
        } else {
            null
        }
        endsInBitrate = numbers.lastOrNull() in BITRATES && text.substringAfterLast(NUMBER).none { it.isLetterOrDigit() }
    }

    /** Whether the two are one text with other numbers in it; [exceptLast] leaves the last number of both out. */
    fun differsOnlyInNumberFrom(other: NumberedName, exceptLast: Boolean): Boolean {
        if (text != other.text) return false
        val leftOut = if (exceptLast) 1 else 0
        return numbers.dropLast(leftOut) != other.numbers.dropLast(leftOut)
    }

    /** Whether [number] is one of the numbers in the name. */
    fun holds(number: Int): Boolean = number.toString() in numbers

    companion object {
        private const val MAX_PART_DIGITS = 4

        /**
         * So many files that differ only in their "(1)", with no original beside them, are parts: Windows names files
         * so when it renames several at once. Two are as likely copies of one that has gone.
         */
        private const val MIN_COUNTED_PARTS = 3

        /**
         * Whether [counts], the "(1)" of all files of one name in a folder (null: a file without), count the parts of
         * one work. No copy is called "(01)". Without such a one it takes [MIN_COUNTED_PARTS], not all of them
         * bitrates, and no original.
         */
        fun countsParts(counts: List<String?>): Boolean {
            val numbers = counts.filterNotNullTo(HashSet())
            return numbers.any { it.startsWith('0') } ||
                (null !in counts && numbers.size >= MIN_COUNTED_PARTS && numbers.any { it !in BITRATES })
        }

        /** Stands for a number in the text; no name holds it. */
        private const val NUMBER = '\u0000'

        private val COPY_MARK = Regex("(?:\\s*\\(([0-9]+)\\)|[\\s_-]+copy(?:[\\s_]*[0-9]+)?)\$")

        private val RATE_UNITS = setOf("k", "kb", "kbps", "kbit", "kbits", "khz", "bit")

        private val BITRATES = setOf("64", "96", "128", "160", "192", "224", "256", "320")

        private const val MESSAGE_COUNT = "-wa"

        private fun isDigit(c: Char): Boolean = c in '0'..'9'

        private fun isRate(name: String, end: Int): Boolean =
            name.substring(end).trimStart(' ').takeWhile { it.isLetter() } in RATE_UNITS

        /**
         * [name] without the marks at its end, and the number of the "(1)" nearest to what is left: "Book (3) (1)" and
         * "Book (3) - Copy" are copies of "Book (3)", so theirs is 3.
         */
        private fun withoutCopyMarks(name: String): Pair<String, String?> {
            var plain = name
            var count: String? = null
            while (true) {
                val mark = COPY_MARK.find(plain) ?: return plain to count
                plain = plain.substring(0, mark.range.first)
                count = mark.groups[1]?.value
            }
        }
    }
}

/**
 * [title] in small letters with the words that number a volume in digits: "Book One" and "Book II" as "book 1" and
 * "book 2". Taking an ordinary word for a number ("I") costs nothing by itself, as the titles decide.
 */
private fun withNumeralsAsDigits(title: String): String {
    val words = title.lowercase()
    val out = StringBuilder(words.length)
    var at = 0
    while (at < words.length) {
        var end = at
        while (end < words.length && words[end].isLetter()) end++
        if (end == at) {
            out.append(words[at++])
            continue
        }
        val word = words.substring(at, end)
        out.append(NUMERALS[word] ?: word)
        at = end
    }
    return out.toString()
}

private val NUMERALS: Map<String, String> = listOf(
    listOf("one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"),
    listOf("first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"),
    listOf("i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv", "xv"),
).flatMap { words -> words.mapIndexed { index, word -> word to (index + 1).toString() } }.toMap()
