/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.history.FavoriteTimes
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.PrivateLineFiles
import io.github.nikitasud.latentjam.history.isImported
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.coroutines.cancellation.CancellationException
import kotlin.random.Random
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** What the settings page shows of the last pass. */
internal data class SyncStatus(
    val running: Boolean = false,
    /** The end of the last pass that went through; null before the first one. */
    val lastPassMs: Long? = null,
    val problem: SyncProblem? = null,
    val devices: List<SyncDevice> = emptyList(),
    /** Files that are damaged or not transferred whole; they are tried again. */
    val unreadable: Int = 0,
    /** Listens of other devices wait: this phone has too little memory, or its log is as long as sync makes one. */
    val listensWaiting: Boolean = false,
)

/** @property absent hearts and playlist rows of songs that are not on this device. */
internal data class SyncDevice(val name: String, val writtenAtMs: Long, val absent: Int)

/** The songs of [SongIndex.aside] and [SongIndex.seconds]. */
internal class OutOfSight(val aside: Set<String> = emptySet(), val seconds: Set<String> = emptySet())

/** What [FolderSync] asks the library. */
internal interface SyncLibrary {
    /** All songs that are on the device, shown or not; empty while there is no answer. */
    suspend fun songs(): List<TrackDescriptor>

    /** See [SongIndex]. */
    suspend fun outOfSight(): OutOfSight

    /** Those of [ids] whose files are certainly gone, as MusicLibrary.missingTrackIds. */
    suspend fun missing(ids: Set<String>): Set<String>

    /** The song a merge of duplicates put the copy [id] into, as a play of the copy here is written; [id] when none did. */
    fun mergedInto(id: String, shown: (String) -> Boolean): String = id
}

/**
 * Keeps the favourites, playlists and listening history of one listener's devices together through a folder that some
 * other program (Syncthing, a cable) carries between them. The app has no network access and needs none for this.
 *
 * Each device writes files of its own and reads the others', so the carrier never meets one file changed on two sides.
 * Every file is a whole state rather than a list of changes: passes may come in any order, late, twice or not at all.
 * Nothing exists in the folder alone, so a file cut short there costs nothing but another try.
 *
 * [lock] is held by whoever moves hearts, rows or listens from one song to another (a merge of duplicates, a restore,
 * replaced files) as well: half of such a move looks like songs the listener took out.
 */
internal class FolderSync(
    /** Two files of the app: the device's own state, and what it wrote and read. Neither is ever shared. */
    private val files: PrivateLineFiles,
    private val folder: () -> SyncFolder?,
    private val playlists: Playlists,
    private val favorites: Favorites,
    private val history: ListeningHistory,
    private val library: SyncLibrary,
    private val deviceName: String,
    val lock: Mutex = Mutex(),
    private val favoriteTimes: FavoriteTimes? = null,
    private val savesHistory: () -> Boolean = { true },
    private val hasRoomForHistory: (listens: Int) -> Boolean = { true },
    private val now: () -> Long,
    private val newDeviceId: () -> String = ::randomDeviceId,
    /** Hearts are about to change by other devices' decisions, so that they are not logged as the listener's acts here. */
    private val onHearts: suspend (Set<TrackId>) -> Unit = {},
    private val onListens: suspend () -> Unit = {},
) {
    private val mutableStatus = MutableStateFlow(SyncStatus())
    val status: StateFlow<SyncStatus> = mutableStatus.asStateFlow()

    private var state: SyncState? = null
    private var book: SyncBook = SyncBook()

    /**
     * The edits made while sync was off, which are as old as the last look at the stores, for they may be older than
     * others', are in the state now, though perhaps not in its file yet. See [SyncBook.resuming].
     */
    private var resumed = false

    /** The state was just read from its file, and what it says of its last writing may not be so. */
    private var justLoaded = false

    /** What a replacing restore changed is in the state, though perhaps not in its file yet. */
    private var replacementNoted = false

    /** The stores were compared since the process began. */
    private var compared = false

    /** Files that could not be opened; they are tried after the others. */
    private val silentFiles = HashSet<String>()

    /** Songs without a description that the library was asked about already. */
    private val nameless = HashSet<String>()
    private var savedHash = ""
    private var savedAtMs = 0L

    /** Sync was switched on (again), perhaps in another folder, where an older history of this device may lie. */
    suspend fun started(): Unit = lock.withLock {
        guarded {
            loaded()
            book.resuming = true
            book.months.clear()
            book.written.keys.removeAll { SyncNames.deviceAndMonth(it) != null }
            saveBook()
        }
    }

    /** Notes the listener's edits with their time. Quick, needs no folder; for after every change. */
    suspend fun noteEdits(): Unit = lock.withLock {
        guarded {
            val state = loaded()
            // The first look has to know the folder, or what was removed on other devices would count as new here.
            if (folder() == null || state.first) return@guarded
            val view = view()
            describeNew(state, view)
            takeEdits(state, view)
            save(state)
        }
    }

    /**
     * The songs in [pairs] have gone over to their second: merged copies, or files with a new number. The stores have
     * changed already, and [lock] is held by the caller.
     */
    suspend fun renamedLocked(pairs: List<Pair<TrackId, TrackId>>): Unit = guarded {
        val state = loaded()
        if (state.first) return@guarded
        rename(state, pairs.map { (from, to) -> from.value to to.value })
        save(state)
    }

    /**
     * A restore is about to replace the stores, with [lock] held by the caller. Written down before it begins: should the
     * process end on the way, what is missing afterwards would count as taken out by the listener, on every device. So
     * this fails, and the restore with it, where it cannot be written.
     */
    suspend fun replacingLocked() {
        if (loaded().first) return
        // While sync is off nobody noted what the listener took out; after the restore it could not be told any more.
        // What was added meanwhile is not noted: nobody else knows of it, and the restore leaves it out.
        if (folder() == null) guarded {
            val state = loaded()
            val view = view()
            describeNew(state, view)
            book.resuming = true
            takeEdits(state, view.withoutAdditionsTo(state.before ?: state.storeView()))
            save(state)
        }
        loaded()
        book.replacing = true
        try {
            saveBook()
        } catch (problem: Throwable) {
            state = null
            throw problem
        }
    }

    /**
     * The stores were replaced by a restore: what the backup did not have was not taken out by the listener. With
     * [lock] held by the caller, after the restore.
     */
    suspend fun replacedLocked(): Unit = guarded {
        val state = loaded()
        if (state.first) return@guarded
        val view = view()
        describeNew(state, view)
        book.replacing = true
        takeEdits(state, view)
        save(state)
    }

    /**
     * Clears the history by [clear] so that it stays cleared here: what was heard before this moment is not taken from
     * the other devices' files again. They keep theirs. This device's files follow with the next [publish] or [pass].
     */
    suspend fun clearingHistory(clear: suspend () -> Unit): Unit = lock.withLock {
        guarded {
            // Not where sync was never on: who clears a phone and then joins it to a tablet wants the tablet's history.
            if (loaded().first) return@guarded
            book.clearedAtMs = now()
            saveBook()
        }
        clear()
    }

    /** Writes what changed here into the folder. Nothing is taken over, so no list changes under the listener's hand. */
    suspend fun publish(withHistory: Boolean): Unit = lock.withLock {
        val folder = folder() ?: return@withLock
        reported {
            val state = loaded()
            if (state.first) return@reported
            val view = view()
            describeNew(state, view)
            takeEdits(state, view)
            save(state)
            val present = folder.files()
            if (!publishState(state, folder, present)) throw SyncFolderException(SyncProblem.FAILED)
            if (withHistory) publishHistory(state, folder, present)
            // The folder is of use again; what else a pass found stays said.
            if (mutableStatus.value.problem in FOLDER_PROBLEMS) mutableStatus.value = mutableStatus.value.copy(problem = null)
        }
    }

    /** A whole pass: takes over what the other devices know and writes what this one does. */
    suspend fun pass(): Unit = lock.withLock {
        val folder = folder() ?: return@withLock
        reported {
            val state = loaded()
            val songs = library.songs()
            if (songs.isEmpty()) throw SyncFolderException(SyncProblem.NO_LIBRARY)
            val here = songs.associateBy { it.id.value }
            val outOfSight = library.outOfSight()
            val index = SongIndex(here.values.asSequence().map { it.id.value to songFacts(it) }, outOfSight.aside, outOfSight.seconds)
            val present = folder.files()
            // With the names: a tag put right here may be what another device's song was waiting for.
            val libraryMark = songs.fold(songs.size + outOfSight.aside.hashCode() * 7_919L) { sum, song ->
                val names = (song.title.hashCode() * 31 + song.artist.hashCode()) * 31 + song.album.hashCode()
                sum + ((song.id.value.hashCode() * 31L xor (song.durationMs ?: 0)) * 1_000_003L xor names.toLong())
            }
            val found = readStates(state, folder, present, libraryMark)
            val moved = takeOver(state, here, index, found)
            // Before the listens, which may be many: hearts and playlists reach the others whatever becomes of those.
            // A folder that can be read and not written still has their listens.
            var notWritten: SyncFolderException? = null
            val published = try {
                publishState(state, folder, present)
            } catch (problem: SyncFolderException) {
                notWritten = problem
                false
            }
            var heard = Listens(waiting = false, unreadable = 0)
            var changed = false
            try {
                if (moved.isNotEmpty()) {
                    changed = true
                    history.moveAll(moved)
                }
                if (savesHistory()) heard = takeListens(state, here, index, folder, present, libraryMark) { changed = true }
            } finally {
                // Also after a failure: some of them are in the log.
                if (changed) withContext(NonCancellable) { onListens() }
            }
            if (changed) {
                // Songs that came to be known by these listens alone are named in the files too.
                describe(state, view(), here)
                save(state)
            }
            notWritten?.let { throw it }
            if (published) publishHistory(state, folder, present)
            mutableStatus.value = mutableStatus.value.copy(
                lastPassMs = now(), unreadable = found.unreadable + heard.unreadable + if (published) 0 else 1, listensWaiting = heard.waiting,
                devices = devices(present), problem = if (found.later) SyncProblem.LATER_VERSION else null,
            )
        }
    }

    /**
     * Ends sync here by [forget], with this device's own files taken out of the folder first if [removeFiles]. False,
     * and sync goes on, when they could not be: without the folder the app could never take them out. What this device
     * knows stays with it.
     */
    suspend fun leave(removeFiles: Boolean, forget: suspend () -> Unit): Boolean = lock.withLock {
        if (removeFiles) {
            var removed = false
            reported {
                val state = loaded()
                val folder = folder() ?: return@reported
                folder.deleteAll { isOwn(state, it) }
                // What was written last stays known: should a carrier bring the file back, it is not a cloned phone's.
                book.months.clear()
                saveBook()
                removed = true
            }
            if (!removed) return@withLock false
        }
        forget()
        mutableStatus.value = SyncStatus()
        true
    }

    // ---- The device's own knowledge

    private suspend fun loaded(): SyncState = state ?: run {
        book = SyncBook.of(files.read(BOOK))
        justLoaded = true
        replacementNoted = false
        resumed = false
        savedHash = ""
        nameless.clear()
        val lines = files.read(STATE)
        val read = SyncState(newDeviceId())
        val whole = lines.isNotEmpty() && try {
            val reader = SyncFormat.Reader(SyncFormat.keptReader(read))
            lines.forEach(reader::accept)
            reader.end()
            // The first 1.0.0 test builds called an absent song "?..." without the slash.
            read.rename(read.songs.keys.filter(OLD_ABSENT::matches).map { it to "/$it" })
            true
        } catch (_: SyncFormatException) {
            false
        }
        (if (whole) read else SyncState(newDeviceId()).also { book = SyncBook().apply { clearedAtMs = book.clearedAtMs } }).also { state = it }
    }

    private suspend fun save(state: SyncState) {
        saveIfNew(state)
        if (replacementNoted) {
            // The other devices' listens are perhaps not in the log any more: their files are read again.
            book.taken.keys.removeAll { SyncNames.deviceAndMonth(it) != null }
            book.replacing = false
            saveBook()
            replacementNoted = false
        }
        if (resumed) {
            book.resuming = false
            saveBook()
            resumed = false
        }
        // Not before: a comparison that was not kept is made once more, by the same rules.
        if (!justLoaded) compared = true
    }

    private suspend fun saveIfNew(state: SyncState) {
        val content = SyncFormat.kept(state).toList()
        // Its first line has the time of the last look, which alone is not worth a rewrite of megabytes every time.
        val hash = SyncFormat.contentHash(content.asSequence().drop(1)) + state.deviceId + state.first
        if (hash == savedHash && now() - savedAtMs in 0 until RESAVE_MS) return
        val header = SyncHeader(SyncFileKind.STATE, state.deviceId, "", 0, now(), "")
        files.write(STATE, SyncFormat.file(header, content.asSequence()).toList())
        savedHash = hash
        savedAtMs = now()
    }

    private suspend fun saveBook() = files.write(BOOK, book.lines())

    /**
     * Runs [work]; after a failure what is in memory may be half of a change, so it is read from the files again. The
     * listener's own action, in which this runs, does not fail with it.
     */
    private suspend fun guarded(work: suspend () -> Unit) {
        try {
            // Called from a page's scope too, and the state of a large library takes a moment to read and write.
            withContext(Dispatchers.Default) { work() }
        } catch (cancelled: CancellationException) {
            state = null
            throw cancelled
        } catch (problem: Throwable) {
            state = null
            println("Sync: not done: $problem")
        }
    }

    private suspend fun reported(work: suspend () -> Unit) {
        mutableStatus.value = mutableStatus.value.copy(running = true)
        try {
            work()
        } catch (cancelled: CancellationException) {
            state = null
            throw cancelled
        } catch (problem: SyncFolderException) {
            state = null
            mutableStatus.value = mutableStatus.value.copy(problem = problem.problem)
        } catch (problem: Throwable) {
            // Out of memory too: nothing was half done that the files do not know of.
            state = null
            println("Sync: a pass failed: $problem")
            mutableStatus.value = mutableStatus.value.copy(problem = SyncProblem.FAILED)
        } finally {
            mutableStatus.value = mutableStatus.value.copy(running = false)
        }
    }

    private suspend fun view(): StoreView = StoreView(favorites.all().map { it.value }, playlists.all())

    private suspend fun takeEdits(state: SyncState, view: StoreView) {
        val resuming = book.resuming && !resumed
        val at = when {
            resuming && !state.first -> state.comparedAtMs + 1
            // When something was hearted or put into a playlist is kept only while the history is. The order is enough.
            !savesHistory() -> state.clock + 1
            else -> now()
        }
        val known = if (playlists.holdsUnreadPlaylists()) StoreView(view.hearts, (state.before ?: state.storeView()).playlists) else view
        val from = state.clock
        val wasFirst = state.first
        state.takeEdits(
            known, at, countRemovals = !book.replacing, emptyIsLoss = !compared, certain = !justLoaded, missing = library::missing,
            heartTimes = if (state.first && savesHistory()) favoriteTimes?.all().orEmpty().mapKeys { it.key.value } else emptyMap(),
        )
        // What that takes away is in the stores until the next pass, and is no new decision of the listener's till then.
        // While sync was off, a copy may have been put out of sight only after the removal: then nothing is taken from it.
        if (!wasFirst && !resuming && state.removedSince(from) && state.settleAside(library.outOfSight().aside, after = from)) {
            state.before = state.before ?: known
        }
        resumed = book.resuming
        justLoaded = false
        replacementNoted = book.replacing
    }

    private fun rename(state: SyncState, pairs: List<Pair<String, String>>) {
        state.rename(pairs)
        // Where a song ends up after all the pairs, one after the other.
        val last = HashMap<String, String>()
        for ((from, to) in pairs.asReversed()) last[from] = last[to] ?: to
        state.before = state.before?.let { before ->
            fun renamed(ids: List<String>) = ids.map { last[it] ?: it }
            StoreView(renamed(before.hearts).distinct(), before.playlists.map { it.copy(trackIds = renamed(it.trackIds)) })
        }
    }

    // ---- Taking over

    private class Found(val states: List<Pair<SyncState, (absent: Int) -> Unit>>, val unreadable: Int, val later: Boolean)

    private suspend fun readStates(state: SyncState, folder: SyncFolder, present: List<SyncFolderFile>, libraryMark: Long): Found {
        val states = ArrayList<Pair<SyncState, (Int) -> Unit>>()
        var unreadable = 0
        var silent = 0
        var later = false
        for (file in present.sortedBy { it.name in silentFiles }) {
            val device = SyncNames.deviceOfState(file.name) ?: continue
            if (device == state.deviceId) continue
            if (states.size >= MAX_DEVICES || silent >= MAX_SILENT) break
            try {
                val known = book.taken[file.name]
                val header = headerOf(folder, file.name)
                val same = known?.content == header.content && (known.absent == 0 || known.library == libraryMark)
                if (same && !state.first) continue
                val other = SyncState(device)
                val whole = readFile(folder, file, SyncFormat.stateReader(other))
                if (whole.kind != SyncFileKind.STATE || whole.deviceId != device) throw SyncFormatException("another device's file")
                silentFiles -= file.name
                states += other to { absent: Int ->
                    book.taken[file.name] = SyncBook.Taken(
                        whole.content, file.size, file.modifiedMs, absent, libraryMark, whole.deviceName, whole.writtenAtMs,
                    )
                }
            } catch (_: SyncLaterFormatException) {
                later = true
            } catch (_: SyncFormatException) {
                unreadable++
            } catch (problem: SyncFolderException) {
                // Replaced by its carrier just now, or not brought to this phone yet. The other files are none the worse.
                if (problem.problem != SyncProblem.FAILED) throw problem
                silentFiles += file.name
                unreadable++
                silent++
            }
        }
        return Found(states, unreadable, later)
    }

    /**
     * Merges [found] into [state] and the result into the stores. Returns the songs that went over to another id: files
     * that were deleted and have come back under a new one.
     */
    private suspend fun takeOver(
        state: SyncState,
        here: Map<String, TrackDescriptor>,
        index: SongIndex,
        found: Found,
    ): Map<String, String> {
        val moved = HashMap<String, String>()
        // While the store holds playlists this version cannot read, it takes none and is asked about none: what is
        // merged meanwhile must not look taken out of it when they can be read again.
        val unread = if (playlists.holdsUnreadPlaylists()) (state.before ?: state.storeView()).playlists else null
        repeat(MAX_TRIES) {
            val view = view()
            val wasFirst = state.first
            if (!wasFirst) takeEdits(state, view)
            describe(state, view, here)
            moved += returned(state, here, index)
            val matcher = matcherOf(state, here, index)
            val absent = found.states.map { (other, _) -> state.takeOver(other, matcher) }
            if (wasFirst) takeEdits(state, view)

            val hearts = state.heartsFor(view.hearts, moved.keys)
            val lists = if (playlists.holdsUnreadPlaylists()) view.playlists else state.playlistsFor(view.playlists)
            val same = hearts == view.hearts && lists == view.playlists
            if (!same) {
                state.before = if (unread == null) view else StoreView(view.hearts, unread)
                // With the names of the songs just taken over: should this end here and their files go, nothing else has them.
                describe(state, view, here)
                save(state)
                currentCoroutineContext().ensureActive()
                val written = withContext(NonCancellable) {
                    if (!writeHearts(state, view.hearts, hearts)) return@withContext false
                    // What is written is no edit of the listener's, should the playlists have changed meanwhile.
                    state.before = StoreView(hearts, state.before?.playlists.orEmpty())
                    lists == view.playlists || playlists.replaceIfUnchanged(view.playlists, lists)
                }
                // Something was edited meanwhile: the edit is taken in and everything put together again.
                if (!written) return@repeat
            }
            state.before = unread?.let { StoreView(hearts, it) }
            state.retired.clear()
            describe(state, view(), here)
            save(state)
            found.states.forEachIndexed { index, (_, done) -> done(absent[index]) }
            saveBook()
            return moved
        }
        throw SyncFolderException(SyncProblem.FAILED)
    }

    private suspend fun writeHearts(state: SyncState, old: List<String>, new: List<String>): Boolean {
        if (old == new) return true
        val was = old.toHashSet()
        val stays = new.toHashSet()
        onHearts((new.filter { it !in was } + old.filter { it !in stays }).mapTo(HashSet(), ::TrackId))
        // Their real times, before the favourites' observer dates them to this moment.
        // One that only says what came after what is no time: it stays unknown.
        if (savesHistory()) favoriteTimes?.put(
            new.filter { it !in was && state.hearts.getValue(it).stamp >= EARLIEST_TIME }
                .associate { TrackId(it) to minOf(state.hearts.getValue(it).stamp, now()) },
        )
        return favorites.replaceIfUnchanged(old.map(::TrackId), new.map(::TrackId))
    }

    /** Names the songs that came to have a heart, a row or a listen since the last pass, or nobody would know which they are. */
    private suspend fun describeNew(state: SyncState, view: StoreView) {
        val unknown = HashSet<String>()
        fun see(id: String) {
            if (id !in state.songs && id !in nameless) unknown += id
        }
        view.hearts.forEach(::see)
        view.playlists.forEach { it.trackIds.forEach(::see) }
        history.stats().keys.forEach { see(it.value) }
        if (unknown.isEmpty()) return
        val songs = library.songs().ifEmpty { return }
        for (song in songs) if (unknown.remove(song.id.value)) state.songs[song.id.value] = songFacts(song)
        nameless += unknown
    }

    private fun matcherOf(state: SyncState, here: Map<String, TrackDescriptor>, index: SongIndex) =
        SongMatcher(index, SongIndex(state.songs.asSequence().filter { it.key !in here }.map { it.key to it.value }))

    /** Keeps the names of all songs that have a heart, a row or a listen: they are named by these once their file is gone. */
    private suspend fun describe(state: SyncState, view: StoreView, here: Map<String, TrackDescriptor>) {
        val used = HashSet(state.hearts.keys)
        state.lists.values.forEach { list -> list.rows.keys.forEach { used += it.song } }
        used += view.hearts
        view.playlists.forEach { used += it.trackIds }
        history.stats().keys.forEach { used += it.value }
        for (id in used) here[id]?.let { state.songs[id] = songFacts(it) }
        state.songs.keys.retainAll(used)
    }

    /** Songs whose file went away and is back under another id, and those that were never here before. Hearts and rows go over. */
    private suspend fun returned(state: SyncState, here: Map<String, TrackDescriptor>, index: SongIndex): Map<String, String> {
        val away = state.songs.filterKeys { it !in here }
        if (away.isEmpty()) return emptyMap()
        val gone = library.missing(away.keys.filterNotTo(HashSet(), ::isAbsentId))
        val matcher = SongMatcher(index)
        val result = HashMap<String, String>()
        val pairs = ArrayList<Pair<String, String>>()
        for ((id, facts) in away) {
            if (!isAbsentId(id) && id !in gone) continue
            // Nothing moves onto a song the listener put out of sight.
            val back = matcher.matches(facts).firstOrNull(matcher::isShown) ?: continue
            pairs += id to back
            if (!isAbsentId(id)) result[id] = back
        }
        state.rename(pairs)
        return result
    }

    // ---- Listens

    private class Listens(val waiting: Boolean, val unreadable: Int)

    private suspend fun takeListens(
        state: SyncState,
        here: Map<String, TrackDescriptor>,
        index: SongIndex,
        folder: SyncFolder,
        present: List<SyncFolderFile>,
        libraryMark: Long,
        onAdded: () -> Unit,
    ): Listens {
        // A clock that was ahead when the history was cleared would keep the other devices' listens out until it is past.
        // Not where the other devices' files say that it is this moment that is wrong, or what was cleared would return.
        val newest = book.taken.values.maxOfOrNull { it.writtenAtMs }
        if (newest != null && now() in newest..<book.clearedAtMs) book.clearedAtMs = now()
        val changed = present.filter { file ->
            val (device, _) = SyncNames.deviceAndMonth(file.name) ?: return@filter false
            val known = book.taken[file.name]
            device != state.deviceId && (known == null || known.size != file.size || known.modifiedMs != file.modifiedMs ||
                (known.absent > 0 && known.library != libraryMark))
        }.sortedWith(compareBy<SyncFolderFile> { it.name in silentFiles }.thenByDescending { SyncNames.deviceAndMonth(it.name)!!.second })
        if (changed.isEmpty()) return Listens(waiting = false, unreadable = 0)

        val existing = history.allEvents()
        val factsOf: (String) -> SongFacts? = { id -> state.songs[id] ?: here[id]?.let(::songFacts) }
        val keys = LongArray(existing.size) { listenKey(existing[it], factsOf(existing[it].trackId.value)) }.apply { sort() }
        var room = MAX_LISTENS - existing.size
        val matcher = matcherOf(state, here, index)
        val latest = now() + CLOCK_SLACK_MS
        val new = HashSet<Long>()
        val twins = ListenTwins(existing, factsOf) { here[it.value]?.durationMs }
        val isShown = { id: String -> id in here && matcher.isShown(id) }
        val kept = HashMap<TrackId, TrackId>()

        // A play of a copy that was merged and hidden here counts for the song that was kept, as one on this device does.
        fun keptFor(track: TrackId): TrackId = if (isShown(track.value)) track else kept.getOrPut(track) {
            library.mergedInto(track.value, isShown).takeIf(here::containsKey)?.let(::TrackId) ?: track
        }
        val arriving = ArrayList<ListenEvent>()
        val done = ArrayList<() -> Unit>()
        var added = 0
        var waiting = false
        var unreadable = 0
        var silent = 0

        suspend fun flush() {
            val dropped = twins.takeDropped()
            if (arriving.isNotEmpty() || dropped.isNotEmpty()) {
                val batch = arriving.toList()
                onAdded()
                history.merge(batch, Int.MAX_VALUE) { log, more ->
                    withListens(log, more).let { all -> if (dropped.isEmpty()) all else all.filterNot(dropped::contains) }
                }
                added += batch.size
                arriving.clear()
            }
            done.forEach { it() }
            done.clear()
            saveBook()
        }

        for (file in changed) {
            currentCoroutineContext().ensureActive()
            if (silent >= MAX_SILENT) break
            if (!hasRoomForHistory(existing.size + added + arriving.size)) {
                waiting = true
                break
            }
            try {
                val songs = HashMap<String, Pair<SongFacts, TrackId?>>()
                val month = ArrayList<Pair<Long, ListenEvent>>()
                val shared = HashSet<Long>()
                var absent = 0
                var early = false
                val header = readFile(folder, file) { f ->
                    when (f[0]) {
                        "S" -> SyncFormat.facts(f).let { songs[f[1]] = it to (matcher.matches(it).firstOrNull() ?: matcher.away(it).firstOrNull { id -> !isAbsentId(id) })?.let(::TrackId) }
                        "L" -> {
                            val listen = SyncFormat.listen(f)
                            val (facts, track) = songs[listen.trackId.value] ?: throw SyncFormatException("a listen of an unknown song")
                            val key = listenKey(listen, facts)
                            if (key in new || keys.binarySearch(key) >= 0) {
                                shared += key
                            } else if (listen.startedAtMs >= book.clearedAtMs) {
                                if (listen.startedAtMs > latest) {
                                    early = true
                                } else if (track == null) {
                                    absent++
                                } else {
                                    // An imported listen is known by its song's name, and would come once more under another's.
                                    month += key to listen.copy(trackId = if (listen.isImported) track else keptFor(track))
                                }
                            }
                        }
                    }
                }
                if (month.size > room) {
                    waiting = true
                    continue
                }
                silentFiles -= file.name
                val alone = twins.among(month.filter { new.add(it.first) }.map { it.second }, shared)
                arriving += alone
                room -= alone.size
                done += {
                    book.taken[file.name] = SyncBook.Taken(
                        // A listen from the future (a clock that is wrong) waits until its time: the file is read at every pass.
                        header.content, if (early) -1 else file.size, file.modifiedMs, absent, libraryMark, header.deviceName, header.writtenAtMs,
                    )
                }
                if (arriving.size >= BATCH) flush()
            } catch (_: SyncLaterFormatException) {
                unreadable++
            } catch (_: SyncFormatException) {
                unreadable++
            } catch (problem: SyncFolderException) {
                if (problem.problem != SyncProblem.FAILED) throw problem
                silentFiles += file.name
                unreadable++
                silent++
            }
        }
        flush()
        return Listens(waiting, unreadable)
    }

    private fun LongArray.binarySearch(key: Long): Int {
        var low = 0
        var high = size - 1
        while (low <= high) {
            val middle = (low + high) ushr 1
            val value = this[middle]
            if (value < key) low = middle + 1 else if (value > key) high = middle - 1 else return middle
        }
        return -1
    }

    // ---- Writing the own files

    private fun isOwn(state: SyncState, name: String): Boolean =
        name == SyncNames.state(state.deviceId) || SyncNames.deviceAndMonth(name)?.first == state.deviceId

    /** False when the own file is there and cannot be opened: whether it is this installation's own, nobody can say then. */
    private suspend fun publishState(state: SyncState, folder: SyncFolder, present: List<SyncFolderFile>): Boolean {
        val own = SyncNames.state(state.deviceId)
        if (present.any { it.name == own }) {
            val there = try {
                headerOf(folder, own)
            } catch (_: SyncFormatException) {
                null
            } catch (_: SyncLaterFormatException) {
                null
            } catch (problem: SyncFolderException) {
                if (problem.problem != SyncProblem.FAILED) throw problem
                return false
            }
            // Written by a copy of this installation (a cloned phone): from here on this is a device of its own.
            if (there != null && (there.counter > book.stateCounter || (there.counter == book.stateCounter && there.content != book.written[own]))) {
                state.deviceId = newDeviceId()
                save(state)
                book.written.clear()
                book.writing.clear()
                book.months.clear()
                saveBook()
                write(folder, SyncNames.state(state.deviceId), SyncFileKind.STATE, state) { SyncFormat.published(state) }
                return true
            }
            write(folder, own, SyncFileKind.STATE, state, anew = there?.content != book.written[own]) { SyncFormat.published(state) }
            return true
        }
        write(folder, own, SyncFileKind.STATE, state, anew = true) { SyncFormat.published(state) }
        return true
    }

    private suspend fun publishHistory(state: SyncState, folder: SyncFolder, present: List<SyncFolderFile>) {
        val names = present.mapTo(HashSet()) { it.name }
        val events = if (savesHistory()) history.allEvents() else emptyList()
        val factsOf: (String) -> SongFacts? = { state.songs[it] }
        val marks = monthMarks(events, factsOf)
        val changed = marks.filter { (month, mark) ->
            val name = SyncNames.history(state.deviceId, month)
            book.months[month] != mark || name !in names || name in book.writing
        }.keys
        if (changed.isNotEmpty()) {
            val byMonth = events.groupBy { syncMonth(it.startedAtMs) }
            for (month in changed.sorted()) {
                currentCoroutineContext().ensureActive()
                val name = SyncNames.history(state.deviceId, month)
                if (name !in names) book.written.remove(name)
                write(folder, name, SyncFileKind.HISTORY, state) { monthLines(byMonth.getValue(month), factsOf) }
                book.months[month] = marks.getValue(month)
            }
        }
        // With the history cleared, or no longer saved, its files go as well.
        for (name in names) {
            val (device, month) = SyncNames.deviceAndMonth(name) ?: continue
            if (device != state.deviceId || month in marks) continue
            folder.delete(name)
            book.months.remove(month)
            book.written.remove(name)
            book.writing -= name
        }
        book.historyPublishedAtMs = now()
        saveBook()
    }

    /** Writes [name] unless the folder has this very content; [anew] says that it has not. What is being written is noted first; see [SyncBook]. */
    private suspend fun write(
        folder: SyncFolder,
        name: String,
        kind: SyncFileKind,
        state: SyncState,
        anew: Boolean = false,
        content: () -> Sequence<String>,
    ) {
        val hash = SyncFormat.contentHash(content())
        if (!anew && book.written[name] == hash && name !in book.writing) return
        book.counter++
        book.written[name] = hash
        book.writing += name
        if (kind == SyncFileKind.STATE) book.stateCounter = book.counter
        saveBook()
        val header = SyncHeader(kind, state.deviceId, deviceName, book.counter, now(), hash)
        folder.write(name, SyncFormat.file(header, content()))
        book.writing -= name
        saveBook()
    }

    // ---- Reading

    private suspend fun headerOf(folder: SyncFolder, name: String): SyncHeader {
        var first: String? = null
        folder.read(name) { line ->
            first = line
            false
        }
        return SyncFormat.header(first ?: throw SyncFormatException("an empty file"))
    }

    private suspend fun readFile(folder: SyncFolder, file: SyncFolderFile, content: (List<String>) -> Unit): SyncHeader {
        if (file.size > MAX_FILE_BYTES) throw SyncFormatException("too large")
        val reader = SyncFormat.Reader(content)
        folder.read(file.name) { line ->
            reader.accept(line)
            true
        }
        return reader.end()
    }

    private fun devices(present: List<SyncFolderFile>): List<SyncDevice> = present.mapNotNull { file ->
        if (SyncNames.deviceOfState(file.name) == null) return@mapNotNull null
        book.taken[file.name]?.let { SyncDevice(it.deviceName, it.writtenAtMs, it.absent) }
    }.sortedByDescending { it.writtenAtMs }

    companion object {
        const val STATE: String = "sync_state.txt"
        const val BOOK: String = "sync_book.txt"
        private val OLD_ABSENT = Regex("\\?[0-9a-f]{16}")
        private const val MAX_TRIES = 5
        private const val MAX_DEVICES = 32
        private const val MAX_FILE_BYTES = 256L * 1024 * 1024

        /** Where the ListenBrainz import stops too: a backup takes a million, and listening goes on after this. */
        const val MAX_LISTENS: Int = 500_000
        private const val BATCH = 20_000
        private const val CLOCK_SLACK_MS = 5 * 60_000L

        /** So many files that cannot be opened end the reading: each may have taken the folder's app its whole patience. */
        private const val MAX_SILENT = 3
        private const val RESAVE_MS = 10 * 60_000L

        /** 2000-01-01. */
        private const val EARLIEST_TIME = 946_684_800_000L
        private val FOLDER_PROBLEMS = setOf(SyncProblem.NO_ACCESS, SyncProblem.FOLDER_MISSING, SyncProblem.FAILED)
    }
}

internal fun randomDeviceId(): String = Random.nextLong().toULong().toString(16).padStart(16, '0')

/** Gives the listens of every key of [moves] to its value, in one rewrite of the log. */
private suspend fun ListeningHistory.moveAll(moves: Map<String, String>) {
    merge(emptyList(), Int.MAX_VALUE) { log, _ ->
        if (log.none { it.trackId.value in moves }) log else log.map { listen ->
            moves[listen.trackId.value]?.let { listen.copy(trackId = TrackId(it)) } ?: listen
        }
    }
}
