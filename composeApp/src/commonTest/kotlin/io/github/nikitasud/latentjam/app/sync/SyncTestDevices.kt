/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.FavoriteTimeStore
import io.github.nikitasud.latentjam.history.FavoriteTimes
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.PrivateLineFiles
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** The time of a test, shared by its devices; a device's own clock may be off by [TestDevice.clockOff]. */
internal class TestClock(var now: Long = 1_790_000_000_000L) {
    fun next(ms: Long = 1_000): Long {
        now += ms
        return now
    }
}

/** A folder in memory. What a carrier does is [carry]: copying the files their device wrote to the other folders. */
internal class TestFolder : SyncFolder {
    val files = LinkedHashMap<String, Pair<List<String>, Long>>()
    var writes = 0
    private var stamp = 0L

    /** Cuts the next written file after so many lines and fails, as a full disk or a death would. */
    var cutNextWriteAfter: Int? = null

    /** Files that are listed and cannot be opened. */
    val closed = HashSet<String>()

    override suspend fun files(): List<SyncFolderFile> =
        files.map { (name, file) -> SyncFolderFile(name, file.first.sumOf { it.length + 1L }, file.second) }

    override suspend fun read(name: String, line: (String) -> Boolean) {
        val file = files[name]?.takeIf { name !in closed } ?: throw SyncFolderException(SyncProblem.FAILED)
        for (text in file.first) if (!line(text)) return
    }

    override suspend fun write(name: String, lines: Sequence<String>) {
        writes++
        val cut = cutNextWriteAfter
        cutNextWriteAfter = null
        files[name] = (if (cut == null) lines.toList() else lines.take(cut).toList()) to ++stamp
        if (cut != null) throw SyncFolderException(SyncProblem.FAILED)
    }

    override suspend fun delete(name: String) {
        files.remove(name)
    }

    fun put(name: String, lines: List<String>) {
        files[name] = lines to ++stamp
    }
}

/** A phone with its own ids, files, stores and folder. */
internal class TestDevice(val name: String, private val clock: TestClock, private val seed: Int) {
    val songs = LinkedHashMap<String, TrackDescriptor>()
    val gone = HashSet<String>()
    val seconds = HashSet<String>()

    /** Songs that are not shown. */
    val aside = HashSet<String>()

    /** Hidden copies and the songs they were merged into. */
    val merged = HashMap<String, String>()
    val folder = TestFolder()
    val lock = Mutex()
    var clockOff = 0L
    var savesHistory = true
    var on = true
    private var nextId = seed * 1_000

    private val heartLines = ArrayList<String>()
    private val listLines = ArrayList<String>()
    private val listenLines = ArrayList<String>()
    private val timeLines = ArrayList<String>()
    val privateFiles = HashMap<String, List<String>>()

    /** Dies (throws) at the so-many-th write to a store or a private file from now on. */
    var dieAtWrite: Int? = null

    private fun writing() {
        val left = dieAtWrite ?: return
        if (left <= 0) {
            dieAtWrite = null
            throw DeviceDied()
        }
        dieAtWrite = left - 1
    }

    class DeviceDied : RuntimeException("the process ended")

    lateinit var favorites: DefaultFavorites
    lateinit var playlists: DefaultPlaylists
    lateinit var history: DefaultListeningHistory
    lateinit var times: FavoriteTimes
    lateinit var sync: FolderSync

    init {
        start()
    }

    /** A new process: only what was written is left. */
    fun start() {
        favorites = DefaultFavorites(object : FavoritesStore {
            override suspend fun read() = heartLines.toList()
            override suspend fun write(ids: List<String>) {
                writing()
                heartLines.clear()
                heartLines += ids
            }
        })
        playlists = DefaultPlaylists(object : PlaylistStore {
            override suspend fun read() = listLines.toList()
            override suspend fun write(lines: List<String>) {
                writing()
                listLines.clear()
                listLines += lines
            }
        })
        history = DefaultListeningHistory(object : HistoryStore {
            override suspend fun append(line: String) {
                listenLines += line
            }
            override suspend fun readAll() = listenLines.toList()
            override suspend fun replaceAll(lines: List<String>) {
                writing()
                val all = lines.toList()
                listenLines.clear()
                listenLines += all
            }
            override suspend fun clear() = listenLines.clear()
        })
        times = FavoriteTimes(object : FavoriteTimeStore {
            override suspend fun read() = timeLines.toList()
            override suspend fun write(lines: List<String>) {
                timeLines.clear()
                timeLines += lines
            }
        })
        var ids = privateFiles.size
        sync = FolderSync(
            files = object : PrivateLineFiles {
                override suspend fun read(name: String) = privateFiles[name].orEmpty()
                override suspend fun write(name: String, lines: List<String>) {
                    writing()
                    privateFiles[name] = lines
                }
            },
            folder = { folder.takeIf { on } },
            playlists = playlists,
            favorites = favorites,
            history = history,
            library = object : SyncLibrary {
                override suspend fun songs() = songs.values.toList()
                override suspend fun outOfSight() = OutOfSight(aside.toSet(), seconds.toSet())
                override suspend fun missing(ids: Set<String>) = ids.filterTo(HashSet()) { it in gone }
                override fun mergedInto(id: String, shown: (String) -> Boolean) = merged[id]?.takeIf(shown) ?: id
            },
            deviceName = name,
            lock = lock,
            favoriteTimes = times,
            savesHistory = { savesHistory },
            now = { clock.now + clockOff },
            newDeviceId = { (seed * 1_000_000L + (clock.now % 100_000) * 10 + ids++).toString(16).padStart(16, '0') },
        )
    }

    /** Brings a song's file onto this device; its id here is a new one. */
    fun add(title: String, durationMs: Long = 200_000, artist: String? = "Artist", album: String? = "Album"): String {
        val id = "$name-${nextId++}"
        songs[id] = TrackDescriptor(id = TrackId(id), title = title, artist = artist, album = album, durationMs = durationMs)
        return id
    }

    fun removeFile(id: String) {
        songs.remove(id)
        gone += id
    }

    fun id(title: String): String = songs.values.first { it.title == title }.id.value

    fun titleOf(id: String): String = songs[id]?.title ?: "($id)"

    suspend fun heart(title: String) {
        favorites.toggle(TrackId(id(title)))
        sync.noteEdits()
    }

    suspend fun listen(title: String, atMs: Long = clock.now): ListenEvent {
        val event = ListenEvent(TrackId(id(title)), atMs, 150_000, 200_000, completed = false, skipped = false, listenedMs = 149_000)
        history.record(event)
        return event
    }

    suspend fun list(name: String): Playlist = playlists.all().first { it.name == name }

    suspend fun newList(name: String, vararg titles: String): Playlist =
        Playlist("$name-of-${this.name}-${nextId++}", name, titles.map(::id), createdAtMs = clock.now).also { made ->
            // Not create(): two devices of one test would give two lists of one millisecond one id.
            playlists.update { listOf(made) + it }
            sync.noteEdits()
        }

    suspend fun addTo(list: String, vararg titles: String) {
        playlists.addTracks(list(list).id, titles.map { TrackId(id(it)) })
        sync.noteEdits()
    }

    suspend fun removeFrom(list: String, title: String) {
        playlists.removeTrack(list(list).id, TrackId(id(title)))
        sync.noteEdits()
    }

    suspend fun reorder(list: String, vararg titles: String) {
        val now = list(list)
        check(playlists.replaceTracksIfUnchanged(now.id, now.trackIds.map(::TrackId), titles.map { TrackId(id(it)) }))
        sync.noteEdits()
    }

    suspend fun delete(list: String) {
        playlists.delete(list(list).id)
        sync.noteEdits()
    }

    suspend fun merge(from: String, to: String) = lock.withLock {
        val hearts = favorites.all()
        favorites.replace(hearts.map { if (it.value == from) TrackId(to) else it }.distinct())
        playlists.update { lists ->
            lists.map { list ->
                fun rows(ids: List<String>): List<String> {
                    var seen = false
                    return ids.map { if (it == from) to else it }.filter { if (it != to) true else !seen.also { seen = true } }
                }
                list.copy(trackIds = rows(list.trackIds), addedTrackIds = rows(list.addedTrackIds))
            }
        }
        songs.remove(from)
        gone += from
        sync.renamedLocked(listOf(TrackId(from) to TrackId(to)))
    }

    suspend fun hearts(): List<String> = favorites.all().filter { it.value in songs }.map { titleOf(it.value) }

    suspend fun lists(): Map<String, List<String>> =
        playlists.all().associate { list -> list.name to list.trackIds.filter { it in songs }.map(::titleOf) }

    suspend fun listens(): List<Pair<String, Long>> =
        history.allEvents().filter { it.trackId.value in songs }.map { titleOf(it.trackId.value) to it.startedAtMs }
}

/** Every device's own files reach every other folder. */
internal fun carry(vararg devices: TestDevice) {
    for (from in devices) for (to in devices) if (from !== to) copyOwn(from, to)
}

internal fun copyOwn(from: TestDevice, to: TestDevice) {
    val own = ownFiles(from)
    for (name in own) {
        val lines = from.folder.files.getValue(name).first
        if (to.folder.files[name]?.first != lines) to.folder.put(name, lines)
    }
    // What a device took away, the carrier takes away too.
    val prefix = own.firstOrNull { it.endsWith(".ljsync") }?.removeSuffix(".ljsync") ?: return
    to.folder.files.keys.filter { it.startsWith(prefix) && it !in own }.forEach { to.folder.files.remove(it) }
}

private fun ownFiles(device: TestDevice): List<String> = device.folder.files.filterValues { (lines, _) ->
    lines.firstOrNull()?.split('\t')?.getOrNull(4) == device.name
}.keys.toList()

/** Passes and deliveries until nobody has anything new to write; fails if that never comes. */
internal suspend fun settle(vararg devices: TestDevice) {
    repeat(12) {
        val before = devices.sumOf { it.folder.writes }
        for (device in devices) device.sync.pass()
        carry(*devices)
        if (it > 0 && devices.sumOf { device -> device.folder.writes } == before) return
    }
    error("the devices keep answering each other")
}
