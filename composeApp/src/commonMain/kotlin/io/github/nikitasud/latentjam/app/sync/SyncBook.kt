/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

/** What this device wrote into the folder and read from it. Losing it costs time, never data. */
internal class SyncBook {
    /** The number of the last file written; a file of this device with a higher one was written by a copy of it. */
    var counter: Long = 0

    /** The number the own playlists file was last written with. */
    var stateCounter: Long = 0

    /** Content of each own file as last written, noted before the writing. */
    val written: HashMap<String, String> = HashMap()

    /**
     * The own files that were being written; one still named after a death or a failure may be cut short, and is written
     * once more however many others are written before it.
     */
    val writing: MutableSet<String> = LinkedHashSet()

    /** [monthMarks] of the months as last published. */
    val months: HashMap<String, Long> = HashMap()

    /** Other devices' files as last taken over. */
    val taken: HashMap<String, Taken> = HashMap()

    /** Listens begun before this moment were cleared here and are not taken from other devices again. */
    var clearedAtMs: Long = 0

    var historyPublishedAtMs: Long = 0

    /** A restore that replaces the stores has begun, and what it left out is not known to be its doing yet. */
    var replacing: Boolean = false

    /** Sync was switched on again, and the edits made while it was off are not in the state yet. */
    var resuming: Boolean = false

    /**
     * @property absent songs of the file that are not on this device: read again once [library] is another one.
     * @property writtenAtMs when its device wrote it.
     */
    data class Taken(
        val content: String,
        val size: Long,
        val modifiedMs: Long,
        val absent: Int,
        val library: Long,
        val deviceName: String,
        val writtenAtMs: Long,
    )

    fun lines(): List<String> = buildList {
        add(listOf("C", counter, clearedAtMs, historyPublishedAtMs, stateCounter).joinToString("\t"))
        writing.forEach { add("W\t$it") }
        if (replacing) add("R")
        if (resuming) add("O")
        written.forEach { (name, content) -> add("F\t$name\t$content") }
        months.forEach { (month, mark) -> add("M\t$month\t$mark") }
        taken.forEach { (name, it) ->
            val device = it.deviceName.map { char -> if (char < ' ') ' ' else char }.joinToString("")
            add(listOf("T", name, it.content, it.size, it.modifiedMs, it.absent, it.library, it.writtenAtMs, device).joinToString("\t"))
        }
    }

    companion object {
        /** A line that makes no sense is left out: what it noted is then done once more. */
        fun of(lines: List<String>): SyncBook = SyncBook().apply {
            for (line in lines) {
                val f = line.split('\t')
                when (f[0]) {
                    "C" -> if (f.size >= 5) {
                        counter = f[1].toLongOrNull() ?: 0
                        clearedAtMs = f[2].toLongOrNull() ?: 0
                        historyPublishedAtMs = f[3].toLongOrNull() ?: 0
                        stateCounter = f[4].toLongOrNull() ?: 0
                    }
                    "W" -> f.getOrNull(1)?.let(writing::add)
                    "R" -> replacing = true
                    "O" -> resuming = true
                    "F" -> if (f.size >= 3) written[f[1]] = f[2]
                    "M" -> if (f.size >= 3) f[2].toLongOrNull()?.let { months[f[1]] = it }
                    "T" -> if (f.size >= 9) {
                        taken[f[1]] = Taken(
                            content = f[2], size = f[3].toLongOrNull() ?: -1, modifiedMs = f[4].toLongOrNull() ?: -1,
                            absent = f[5].toIntOrNull() ?: 0, library = f[6].toLongOrNull() ?: 0,
                            writtenAtMs = f[7].toLongOrNull() ?: 0, deviceName = f[8],
                        )
                    }
                }
            }
        }
    }
}
