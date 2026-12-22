/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.ForYouImpression
import io.github.nikitasud.latentjam.history.ForYouImpressionStore
import io.github.nikitasud.latentjam.history.ForYouImpressions
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.localTimePoint
import io.github.nikitasud.latentjam.history.recentListens
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource
import java.io.File
import java.util.TimeZone
import kotlinx.coroutines.runBlocking
import kotlin.test.Test

/**
 * The phone's For You pages over the stand libraries, for desktop/crates/lj-foryou/tests/kotlin_crosscheck.rs.
 * Kept outside the Gradle source sets: run.sh beside it copies it into an unpacked tag and runs it there.
 */
class ForYouGoldenExport {
    private val day = 24L * 60 * 60 * 1000
    private val hour = 60L * 60 * 1000

    @Test
    fun exportsForYouPages() {
        val out = System.getenv("LJ_FORYOU_GOLDEN_OUT")?.let(::File) ?: return
        val root = File(System.getenv("LJ_PHONE_STAND") ?: return)
        val saved = TimeZone.getDefault()
        TimeZone.setDefault(TimeZone.getTimeZone("Europe/Berlin"))
        try {
            out.mkdirs()
            runBlocking {
                for (name in listOf("L03_hiphop-beats", "L05_folk-songwriter", "L08_eclectic", "L10_jazz-oldtime")) {
                    export(File(root, "inputs/$name"), name, out, phase = false)
                    export(File(root, "inputs/$name"), name, out, phase = true)
                }
            }
        } finally {
            TimeZone.setDefault(saved)
        }
    }

    private val settings = java.lang.reflect.Proxy.newProxyInstance(
        AppSettings::class.java.classLoader, arrayOf(AppSettings::class.java),
    ) { _, method, _ ->
        when (method.name) {
            "readTrackGenresPayload" -> null
            "readTrackGenreLines" -> null
            "getAlbumFolders" -> kotlinx.coroutines.flow.MutableStateFlow(emptySet<String>())
            else -> error("unexpected settings call ${method.name}")
        }
    } as AppSettings

    private fun track(line: String): TrackDescriptor {
        val f = line.split('\t').map { it.ifEmpty { null } }
        return TrackDescriptor(
            id = TrackId(f[0]!!), title = f[1], artist = f[2], album = f[3], albumArtist = f[4], genre = f[5],
            durationMs = f[6]?.toLongOrNull(), year = f[7]?.toIntOrNull(), sizeBytes = f[8]?.toLongOrNull(),
            folderPath = f[9], fileName = f[10], storageVolume = f[11], sourceRevision = f.getOrNull(12),
            audioUri = "content://media/external/audio/media/${f[0]}",
        )
    }

    private fun esc(s: String?): String = s?.replace("\\", "\\\\")?.replace("\n", "\\n")?.replace("\t", "\\t") ?: "-"

    private suspend fun export(dir: File, name: String, out: File, phase: Boolean) {
        val raw = GenreEnrichment(settings) { null }.apply(
            File(dir, "library.tsv").readLines().filter(String::isNotEmpty).map(::track),
        )
        val history = DefaultListeningHistory(object : HistoryStore {
            val lines = File(dir, "full/listening_history.log").readLines().filter(String::isNotEmpty)
            override suspend fun append(line: String) = Unit
            override suspend fun readAll(): List<String> = lines
            override suspend fun clear() = Unit
        })
        val clock0 = history.recentEvents(1).first().startedAtMs + 60_000L
        // Synthetic add dates, the same rule on both sides.
        val library = raw.mapIndexed { i, t ->
            t.copy(addedAtMs = clock0 - ((i * 37L) % 120) * day - (i % 24) * hour)
        }
        if (phase) {
            // A phase and an unfinished long recording: the most-tracked artist's first track
            // fourteen times in the last week, then one track left at five of twenty minutes.
            val counts = LinkedHashMap<String, Int>()
            for (t in library) t.artist?.let { counts[it] = (counts[it] ?: 0) + 1 }
            val top = counts.entries.maxBy { it.value }.key
            val binged = library.first { it.artist == top }
            for (n in 1..14) {
                history.record(ListenEvent(
                    trackId = binged.id, startedAtMs = clock0 - 60_000L - (15 - n) * 11 * hour,
                    playedMs = 180_000, trackDurationMs = 180_000, completed = true, skipped = false,
                ))
            }
            val left = library[library.size / 2]
            history.record(ListenEvent(
                trackId = left.id, startedAtMs = clock0 - 30 * 60_000L,
                playedMs = 300_000, trackDurationMs = 1_200_000, completed = false, skipped = false,
            ))
        }
        val playlistLines = File(dir, "full/playlists.txt").readLines()
        val playlists = DefaultPlaylists(object : PlaylistStore {
            override suspend fun read(): List<String> = playlistLines
            override suspend fun write(lines: List<String>) = Unit
        }).all()
        // Regions by genre (first-seen order), four members or more; every fifth generic, every
        // fifth (offset) artist-named, so all three naming paths run.
        val byGenre = LinkedHashMap<String, MutableList<TrackDescriptor>>()
        for (t in library) {
            val g = t.genre?.takeIf { it.isNotBlank() } ?: continue
            byGenre.getOrPut(g) { mutableListOf() }.add(t)
        }
        val worlds = byGenre.entries.filter { it.value.size >= 4 }.mapIndexed { i, (g, members) ->
            val source = when (i % 5) {
                3 -> LibraryWorldNameSource.GENERIC
                4 -> LibraryWorldNameSource.ARTIST
                else -> LibraryWorldNameSource.GENRE
            }
            LibraryWorld(name = g, tracks = members, nameSource = source)
        }
        val dump = StringBuilder()
        for (t in library) {
            dump.append("track\t${esc(t.id.value)}\t${esc(t.title)}\t${esc(t.artist)}\t${esc(t.album)}\t${esc(t.albumArtist)}\t${esc(t.rankingAlbum)}\t${t.addedAtMs}\n")
        }
        for (w in worlds) dump.append("world\t${esc(w.name)}\t${w.nameSource.name}\t${w.tracks.joinToString(",") { it.id.value }}\n")
        dump.append("clock0\t$clock0\n")
        val stats = history.stats()
        val recent = history.recentListens(RECENT_EVENTS_FOR_YOU)
        val first = history.firstListenAtMs()
        val impressions = ForYouImpressions(object : ForYouImpressionStore {
            var stored: List<String> = emptyList()
            override suspend fun read(): List<String> = stored
            override suspend fun write(lines: List<String>) { stored = lines }
        })
        // The journal keeps its own lines in memory after the first load; the store is not re-read.
        for (d in 0 until if (phase) 7 else 14) {
            val now = clock0 + d * day + ((d * 7L) % 24) * hour
            val today = localTimePoint(now).epochDay
            val cooled = impressions.lastShownDays(beforeEpochDay = today)
                .filterValues { it >= today - ForYouRhythm.FRESH_COOLDOWN_DAYS }
                .keys
                .filterTo(HashSet()) { (stats[it]?.plays ?: 0) == 0 }
            val shown = ForYouShownHistory.from(impressions.shownDaysBySection(beforeEpochDay = today), stats, today)
            val page = ForYouBuilder.build(
                library = library,
                stats = stats,
                recentEvents = recent,
                nowMs = now,
                playlists = playlists,
                worlds = worlds,
                cooledDiscoveries = cooled,
                revisitShownDays = shown.revisit,
                daypartShownDays = shown.daypart,
                retiredDiscoveries = shown.retired,
                logStartMs = first,
            )
            dump.append("page\t$d\t$now\t$today\t${localTimePoint(now).hourOfDay}\n")
            page.hero?.let { h ->
                val k = when (val k = h.kicker) {
                    ForYouKicker.Resume -> "Resume"
                    ForYouKicker.NeverPlayed -> "NeverPlayed"
                    is ForYouKicker.PlayedTimes -> "PlayedTimes(${k.plays})"
                }
                dump.append("hero\t${esc(h.track.id.value)}\t$k\t${h.resumeAtMs}\n")
            }
            val record = mutableListOf<ForYouImpression>()
            page.hero?.let { record += ForYouImpression(it.track.id, "hero", today) }
            for (s in page.sections) {
                dump.append("section\t${s.kind.name}\t${s.daypart?.name ?: "-"}\t${esc(s.subject)}\n")
                val section = when (s.kind) {
                    ForYouSectionKind.DAYPART -> "daypart"
                    ForYouSectionKind.NEVER_PLAYED -> "never-played"
                    ForYouSectionKind.CONTINUE -> "continue"
                    ForYouSectionKind.WORTH_REVISITING -> "worth-revisiting"
                    ForYouSectionKind.ON_A_ROLL -> "on-a-roll"
                    ForYouSectionKind.WORLDS -> "worlds"
                }
                for (c in s.cards) {
                    val caption = when (val cap = c.caption) {
                        null -> "-"
                        is ForYouCaption.PlayedBefore -> "PlayedBefore(${cap.plays})"
                        is ForYouCaption.TrackCount -> "TrackCount(${cap.tracks})"
                        is ForYouCaption.LeftTurnFrom -> "LeftTurnFrom(${esc(cap.title)})"
                    }
                    val col = c.collection?.let { col ->
                        "${esc(col.title)}|${esc(col.key)}|${esc(col.playlistId)}|${col.tracks.joinToString(",") { it.id.value }}"
                    } ?: "-"
                    dump.append("card\t${esc(c.track.id.value)}\t$caption\t$col\t${c.resumeAtMs}\n")
                    record += ForYouImpression(TrackId(c.impressionKey), section, today)
                }
            }
            impressions.record(record)
        }
        File(out, if (phase) "$name-phase.txt" else "$name.txt").writeText(dump.toString(), Charsets.UTF_8)
        println("for you export: $name ${library.size} tracks, ${worlds.size} worlds")
    }
}
