/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.app.albumIsFolderName
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.text.UnicodeForm
import io.github.nikitasud.latentjam.smart.text.normalizeUnicode
import kotlin.math.abs

/** What names a song on every device: ids are a phone's own numbers or paths. */
internal data class SongFacts(
    val title: String?,
    val artist: String?,
    val album: String?,
    val durationMs: Long?,
) {
    val named: Boolean get() = songName(title) != null

    /** One text for one song, for an order that all devices share. */
    val sortText: String
        get() = listOf(songName(title), songName(artist), songName(album), durationMs?.toString()).joinToString("\u0001") { it.orEmpty() }
}

/**
 * [SongFacts] of a library track. Android files a song without an album under its folder's name; another phone keeps
 * it in another folder, so that name says nothing there and is left out.
 */
internal fun songFacts(track: TrackDescriptor): SongFacts = SongFacts(
    title = track.title?.take(LONGEST_NAME),
    artist = track.artist?.take(LONGEST_NAME),
    album = track.album?.takeUnless { albumIsFolderName(it, track.folderPath, track.storageVolume) }?.take(LONGEST_NAME),
    durationMs = track.durationMs,
)

/** A tag can hold a whole text; a line of the file must not. */
private const val LONGEST_NAME = 2_000

private val SPACES = Regex("\\s+")

/** [text] as names are compared: case, spacing and the way accents are written do not count. */
internal fun songName(text: String?): String? = text
    ?.trim()
    ?.lowercase()
    ?.replace(SPACES, " ")
    ?.let { normalizeUnicode(it, UnicodeForm.NFC) }
    ?.takeIf(String::isNotEmpty)

/**
 * Songs by their title, as [SongMatcher] looks for them. [aside] are those that are on the device and not shown: hidden,
 * or of a folder that is switched off. [seconds] are shown only where a list names them, another copy being in the library.
 */
internal class SongIndex(
    songs: Sequence<Pair<String, SongFacts>>,
    val aside: Set<String> = emptySet(),
    val seconds: Set<String> = emptySet(),
) {
    class Known(val id: String, val artist: String?, val album: String?, val durationMs: Long?)

    private val byTitle = HashMap<String, MutableList<Known>>()

    init {
        for ((id, facts) in songs) add(id, facts)
    }

    fun add(id: String, facts: SongFacts) {
        byTitle.getOrPut(songName(facts.title) ?: return) { ArrayList(1) } +=
            Known(id, songName(facts.artist), songName(facts.album), facts.durationMs)
    }

    fun titled(name: String): List<Known> = byTitle[name].orEmpty()
}

/**
 * Which songs of this device another device's description can mean. [away] are songs this device knows and does not
 * have: those whose files left it while a heart, a row or a listen of them stayed, and those it only heard of
 * ([absentId]).
 */
internal class SongMatcher(private val here: SongIndex, private val away: SongIndex = SongIndex(emptySequence())) {
    private val found = HashMap<SongFacts, List<String>>()

    /**
     * The songs [facts] fits, best first: the same album before none, then the nearest length, then the smallest id.
     * Title and artist must agree. An album missing on either side may be any; two different albums are two songs. A
     * title without an artist ("Track 01") says little, so its length must be the same to the millisecond. A song that
     * is not shown is meant only where none that is shown fits.
     */
    fun matches(facts: SongFacts): List<String> = found.getOrPut(facts) {
        val all = every(facts)
        all.filterNot(here.aside::contains).ifEmpty { all }
    }

    /** All the songs [facts] fits, also those that are not shown. */
    fun every(facts: SongFacts): List<String> = among(here.titled(songName(facts.title) ?: return emptyList()), facts)

    fun isShown(id: String): Boolean = id !in here.aside

    /** [matches] among the songs that are not here. */
    fun away(facts: SongFacts): List<String> = among(away.titled(songName(facts.title) ?: return emptyList()), facts)

    fun addAway(id: String, facts: SongFacts) = away.add(id, facts)

    private fun among(songs: List<SongIndex.Known>, facts: SongFacts): List<String> {
        if (songs.isEmpty()) return emptyList()
        val artist = songName(facts.artist)
        val album = songName(facts.album)
        val alike = songs.filter { it.artist == artist && (it.album == album || it.album == null || album == null) }
        fun apart(known: SongIndex.Known): Long? {
            val length = facts.durationMs ?: return null
            return known.durationMs?.let { abs(it - length) }
        }
        return alike
            .filter { known ->
                when (val apart = apart(known)) {
                    null -> alike.size == 1 && artist != null
                    else -> apart <= if (artist == null) 0L else NEAR_MS
                }
            }
            .sortedWith(compareBy<SongIndex.Known> { it.album != album }.thenBy { it.id in here.seconds }.thenBy { apart(it) ?: 0L }.thenBy { it.id })
            .map { it.id }
    }

    private companion object {
        /** The backup's tolerance: decoders and tag readers disagree about a file's length by less. */
        const val NEAR_MS = 2_000L
    }
}

/** No id of a song that is here begins so: those are numbers, or paths inside the app's folder, and "?.mp3" is a file name. */
private const val ABSENT = "/?"

/**
 * What a song is called in this device's state while it is not on this device. What was decided about it is kept under
 * this name: the listener who deletes a playlist here means also its songs that are only on the tablet, and a song that
 * comes later finds its heart and its rows.
 */
internal fun absentId(facts: SongFacts): String = ABSENT + SyncFormat.contentHash(sequenceOf(facts.sortText))

internal fun isAbsentId(id: String): Boolean = id.startsWith(ABSENT)
