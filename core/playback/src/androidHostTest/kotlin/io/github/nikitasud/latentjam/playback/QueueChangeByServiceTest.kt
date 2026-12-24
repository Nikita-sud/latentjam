/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull

/** Rows changed in place while the app's view of the queue is behind the service's, or shows a masked guess. */
internal class QueueChangeByServiceTest {

    /**
     * The app's MediaController and the service's player behind it, by Media3 1.10.1's rules: a command shows in the
     * controller's own copy at once, runs in the service later and in order, and its row numbers are not corrected.
     */
    private class Session(vararg ids: String, private val current: Int = 0, private val repeatOne: Boolean = false) {
        val queue = ids.map { item(it, "old") }.toMutableList()
        private val commands = ArrayDeque<() -> Unit>()

        private val shownRows = queue.toMutableList()
        private var shownIndex = current

        /** The id of the row the controller shows as playing, each time its copy changes. */
        val shownPlaying = mutableListOf<String>()

        val controller: Player = player(shownRows, { shownIndex }) { from, items ->
            commands += { replace(queue, from, items) }
            replace(shownRows, from, items)
            // Media3 masks a replacement as added, then removed: the next row by the repeat mode takes the playing
            // one's place, and repeat one never leaves it, so that is the first row (resolveSubsequentMediaItemIndex).
            if (shownIndex in from until from + items.size && repeatOne) shownIndex = 0
            shownPlaying += shownRows[shownIndex].mediaId
        }
        private val service: Player = player(queue, { current }) { from, items -> replace(queue, from, items) }

        fun playNext(id: String) {
            commands += { queue.add(current + 1, item(id, "old")) }
        }

        fun change(change: (Player) -> Unit) {
            val number = AndroidQueueChanges.add(change)
            commands += { AndroidQueueChanges.take(number)?.invoke(service) }
        }

        fun run() {
            while (commands.isNotEmpty()) commands.removeFirst()()
        }

        val rows: List<Pair<String, String>> get() = queue.map { it.mediaId to it.mediaMetadata.title.toString() }

        private fun replace(rows: MutableList<MediaItem>, from: Int, items: List<MediaItem>) {
            items.forEachIndexed { offset, item -> rows[from + offset] = item }
        }

        private fun player(rows: List<MediaItem>, index: () -> Int, replace: (Int, List<MediaItem>) -> Unit) = Proxy.newProxyInstance(
            Player::class.java.classLoader, arrayOf(Player::class.java),
        ) { _, method, args ->
            @Suppress("UNCHECKED_CAST")
            when (method.name) {
                "getMediaItemCount" -> rows.size
                "getMediaItemAt" -> rows[args[0] as Int]
                "getCurrentMediaItem" -> rows[index()]
                "getCurrentMediaItemIndex" -> index()
                "getNextMediaItemIndex" -> index() + 1
                "getShuffleModeEnabled" -> false
                "replaceMediaItem" -> replace(args[0] as Int, listOf(args[1] as MediaItem))
                "replaceMediaItems" -> replace(args[0] as Int, args[2] as List<MediaItem>)
                else -> error("unexpected ${method.name}")
            }
        } as Player
    }

    private fun refreshOf(vararg ids: String) = QueueRefresh(
        updates = ids.associate { TrackId(it) to TrackDescriptor(TrackId(it), title = "new", audioUri = "file:$it") },
        previous = ids.associate { TrackId(it) to TrackDescriptor(TrackId(it), title = "old", audioUri = "file:$it") },
    )

    private fun Session.refresh(refresh: QueueRefresh) = change { service -> service.refreshQueue(refresh) { "file:${it.mediaId}" } }

    @Test
    fun aRefreshOfThePlayingRowUnderRepeatOneShowsNoOtherSong() {
        val session = Session("a", "b", "c", "d", current = 2, repeatOne = true)
        session.refresh(refreshOf("c"))
        assertEquals(emptyList(), session.shownPlaying.filter { it != "c" })
        session.run()
        assertEquals(listOf("a" to "old", "b" to "old", "c" to "new", "d" to "old"), session.rows)
    }

    @Test
    fun aRefreshSentWhilePlayNextIsOnItsWayFindsItsRowsWhereTheyAreByThen() {
        val session = Session("a", "b", "c", "d")
        session.playNext("x")
        session.refresh(refreshOf("b", "c"))
        session.run()
        assertEquals(listOf("a" to "old", "x" to "old", "b" to "new", "c" to "new", "d" to "old"), session.rows)
    }

    private fun Session.giveCover(id: String, cover: ByteArray) = change { it.giveCurrentRowCover(id, cover, null) }

    @Test
    fun aGeneratedCoverUnderRepeatOneShowsNoOtherSong() {
        val session = Session("a", "b", "c", current = 1, repeatOne = true)
        val cover = byteArrayOf(1, 2, 3)
        session.giveCover("b", cover)
        assertEquals(emptyList(), session.shownPlaying.filter { it != "b" })
        session.run()
        assertEquals(listOf(null, listOf<Byte>(1, 2, 3), null), session.queue.map { it.mediaMetadata.artworkData?.toList() })
        assertEquals("old", session.queue[1].mediaMetadata.title)
    }

    @Test
    fun aGeneratedCoverIsNotGivenToTheSongThatFollowedMeanwhile() {
        val session = Session("a", "b", current = 1)
        session.giveCover("a", byteArrayOf(1))
        session.run()
        assertEquals(listOf<ByteArray?>(null, null), session.queue.map { it.mediaMetadata.artworkData })
    }

    /** Which rows were replaced when [id] took [artworkUri]. The host has no android.net.Uri: every row says "borrowed". */
    private fun Session.replacedByNewCover(id: String, artworkUri: String?): List<Int> {
        val before = queue.toList()
        change { it.renewCurrentRowCover(id, artworkUri) { "borrowed" } }
        run()
        return queue.indices.filter { queue[it] !== before[it] }
    }

    @Test
    fun aSongQueuedWithABorrowedCoverTakesItsOwnAsItStartsToPlay() {
        val session = Session("a", "b", "c", current = 1)
        assertEquals(listOf(1), session.replacedByNewCover("b", null))
        assertEquals("b" to "old", session.rows[1])
        assertEquals(listOf(1), session.replacedByNewCover("b", "own"))
        assertEquals(emptyList(), session.replacedByNewCover("b", "borrowed"), "the cover it has")
        assertEquals(emptyList(), session.replacedByNewCover("a", null), "another song plays by then")
    }

    @Test
    fun aGeneratedCoverIsKeptWhenItsSongStartsAgain() {
        val session = Session("a", "b", current = 1)
        session.giveCover("b", byteArrayOf(1, 2, 3))
        session.run()
        // Made because the track has no cover, or because the one it names could not be read.
        assertEquals(emptyList(), session.replacedByNewCover("b", null))
        assertEquals(emptyList(), session.replacedByNewCover("b", "unreadable"))
        assertEquals(listOf<Byte>(1, 2, 3), session.queue[1].mediaMetadata.artworkData?.toList())
    }

    @Test
    fun aChangeWhoseCommandWasLostDoesNotRunLater() {
        val lost = AndroidQueueChanges.add { error("its command never arrived") }
        val next = AndroidQueueChanges.add { }
        assertNotNull(AndroidQueueChanges.take(next))
        assertNull(AndroidQueueChanges.take(lost))
        assertNull(AndroidQueueChanges.take(next), "only once")
    }

    private companion object {
        fun item(id: String, title: String): MediaItem = MediaItem.Builder()
            .setMediaId(id)
            .setMediaMetadata(MediaMetadata.Builder().setTitle(title).build())
            .build()
    }
}
