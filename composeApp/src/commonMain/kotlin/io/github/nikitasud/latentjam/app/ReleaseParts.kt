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

    /**
     * True when [a] and [b] are different parts:
     * - their albums have one title and their disc and track numbers, both known, differ, and either they lie together
     *   as one release or neither title holds the other. A song that has another number on an edition kept elsewhere
     *   has its title there too, so it stays a copy;
     * - their albums have one title and their own titles differ only in a number ("Part 1", "Part 2"), wherever the
     *   files lie: a book kept as FLAC and as MP3 has every part twice, and part 1 of one is no copy of part 2 of
     *   the other;
     * - without numbers to go by, they lie in one folder and their file names differ only in a number that is not a
     *   copy mark ([NumberedName]).
     */
    fun areDifferent(a: TrackId, b: TrackId): Boolean {
        val left = factsOf(a) ?: return false
        val right = factsOf(b) ?: return false
        if (left.albumTitle != right.albumTitle) return false
        val samePlace = left.samePlaceAs(right)
        if (left.albumTitle != null) {
            if (samePlace == false && (left.liesWith(right) || left.isTitledApartFrom(right))) return true
            if (differOnlyInPart(left, right, left.title, right.title)) return true
        }
        return samePlace != true && left.folder == right.folder &&
            differOnlyInPart(left, right, left.file, right.file) && !differOnlyInBitrate(left, right)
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
        val neighbours = numberedNames.getOrPut(left.folder) {
            byFolder[left.folder].orEmpty().mapNotNull { track -> track.fileName?.let { NumberedName(stemOf(it)) } }
        }
        return neighbours.none { !it.endsInBitrate && it.differsOnlyInNumberFrom(leftName, exceptLast = false) }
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
        val title: NumberedName? = track.title?.let(::NumberedName)
        val file: NumberedName? = track.fileName?.let { NumberedName(stemOf(it)) }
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
internal class NumberedName(name: String) {
    private val text: String
    private val numbers: List<String>

    /** The name without the number it ends in, null when it ends in none: the original's, where the number marks a copy. */
    val withoutLastNumber: String?

    /** Whether the name ends in a number that is a usual bitrate, with no unit to say that it is one. */
    val endsInBitrate: Boolean

    init {
        val plain = withoutCopyMarks(name.trim().lowercase())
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

    private companion object {
        const val MAX_PART_DIGITS = 4

        /** Stands for a number in the text; no name holds it. */
        const val NUMBER = '\u0000'

        val COPY_MARK = Regex("(?:\\s*\\([0-9]+\\)|[\\s_-]+copy(?:[\\s_]*[0-9]+)?)\$")

        val RATE_UNITS = setOf("k", "kb", "kbps", "kbit", "kbits", "khz", "bit")

        val BITRATES = setOf("64", "96", "128", "160", "192", "224", "256", "320")

        const val MESSAGE_COUNT = "-wa"

        fun isDigit(c: Char): Boolean = c in '0'..'9'

        fun isRate(name: String, end: Int): Boolean =
            name.substring(end).trimStart(' ').takeWhile { it.isLetter() } in RATE_UNITS

        fun withoutCopyMarks(name: String): String {
            var plain = name
            while (true) {
                val shorter = plain.replace(COPY_MARK, "")
                if (shorter == plain) return plain
                plain = shorter
            }
        }
    }
}
