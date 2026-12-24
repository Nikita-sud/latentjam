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
import kotlin.test.assertTrue

/** Refreshing many rows of a long queue: how many player commands it takes, and what the player keeps through them. */
internal class QueueRowsRefreshTest {

    /**
     * A player that keeps Media3's rules for a replacement (ExoPlayerImpl 1.10.1): a range whose every row keeps its
     * address is updated in place; one row with another address in it gives every row of the range a new source.
     */
    private class FakePlayer(size: Int, val current: Int, val shuffled: Boolean = false) {
        val items = MutableList(size) { item("row-$it", "old") }
        val commands = ArrayList<IntRange>()
        val newSources = HashSet<Int>()
        val seeks = ArrayList<Pair<Int, Long>>()

        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
            when (method.name) {
                "getMediaItemCount" -> items.size
                "getMediaItemAt" -> items[args[0] as Int]
                "getCurrentMediaItemIndex" -> current
                "getNextMediaItemIndex" -> current + 1
                "getShuffleModeEnabled" -> shuffled
                "getCurrentPosition" -> 42_000L
                "replaceMediaItem" -> replace(args[0] as Int, listOf(args[1] as MediaItem))
                "replaceMediaItems" -> {
                    @Suppress("UNCHECKED_CAST")
                    val fresh = args[2] as List<MediaItem>
                    assertEquals((args[1] as Int) - (args[0] as Int), fresh.size, "a refresh changes no row's place")
                    replace(args[0] as Int, fresh)
                }
                "seekTo" -> { seeks += (args[0] as Int) to (args[1] as Long); Unit }
                else -> error("unexpected ${method.name}")
            }
        } as Player

        private fun replace(from: Int, fresh: List<MediaItem>) {
            val range = from until from + fresh.size
            commands += range
            if (fresh.indices.any { fresh[it].title == MOVED && items[from + it].title != MOVED }) newSources += range
            fresh.forEachIndexed { offset, item ->
                assertEquals(items[from + offset].mediaId, item.mediaId)
                items[from + offset] = item
            }
        }

        /** The host has no android.net.Uri, so every row's address is made of its id. */
        fun refresh(retagged: Collection<Int>, moved: Collection<Int> = emptyList(), unknown: Set<Int> = emptySet()) {
            val rows = (retagged + moved).sorted().map { index ->
                val id = "row-$index"
                val isMoved = index in moved
                QueueRowRefresh(
                    index,
                    TrackDescriptor(TrackId(id), title = if (isMoved) MOVED else NEW, audioUri = if (isMoved) "new:$id" else "old:$id"),
                    coverChanged = false,
                    previousAudioUri = "old:$id",
                )
            }
            player.refreshTracksAt(rows) { item -> "old:${item.mediaId}".takeUnless { item.mediaId.removePrefix("row-").toInt() in unknown } }
        }

        fun assertTitles(retagged: Collection<Int>, moved: Collection<Int> = emptyList()) {
            val new = retagged.toSet()
            val gone = moved.toSet()
            items.forEachIndexed { index, item ->
                assertEquals(if (index in gone) MOVED else if (index in new) NEW else "old", item.title, "row $index")
            }
        }
    }

    @Test
    fun aThousandSongsRetaggedAcrossALongQueueTakeABoundedNumberOfCommands() {
        val fake = FakePlayer(30_000, current = 12_000)
        val retagged = (0 until 30_000 step 30).toList()

        fake.refresh(retagged)

        assertTrue(fake.commands.size <= 20, "${fake.commands.size} player commands")
        fake.assertTitles(retagged)
        assertEquals(emptySet<Int>(), fake.newSources)
        assertEquals(emptyList(), fake.seeks)
    }

    @Test
    fun thePlayingRowIsReplacedOnlyByItselfAndOnlyWhenItChanged() {
        for (playingChanged in listOf(true, false)) {
            val fake = FakePlayer(2_000, current = 1_001)
            val retagged = (0 until 2_000 step 2).toList() + if (playingChanged) listOf(1_001) else emptyList()

            fake.refresh(retagged)

            // MediaController shows a replaced range as removed: with others in it, another song shows as playing.
            assertEquals(if (playingChanged) listOf(1_001..1_001) else emptyList(), fake.commands.filter { 1_001 in it })
            fake.assertTitles(retagged)
        }
    }

    @Test
    fun aFewScatteredRowsAreSentAloneWithoutTheRowsBetweenThem() {
        val fake = FakePlayer(30_000, current = 5)
        fake.refresh(listOf(0, 1, 2, 15_000, 29_999))
        assertEquals(setOf(0..2, 15_000..15_000, 29_999..29_999), fake.commands.toSet())
    }

    @Test
    fun movedFilesGiveNoNewSourceToTheRowPreloadedNext() {
        val fake = FakePlayer(3_000, current = 1_000)
        val moved = (0 until 3_000 step 3).filter { it != 1_000 && it != 1_001 }

        fake.refresh(retagged = emptyList(), moved = moved)

        assertTrue(fake.commands.size <= 40, "${fake.commands.size} player commands")
        fake.assertTitles(emptyList(), moved)
        assertTrue(1_000 !in fake.newSources && 1_001 !in fake.newSources)
        assertEquals(emptyList(), fake.seeks)
    }

    @Test
    fun aShuffledQueueGivesANewSourceOnlyToTheMovedFiles() {
        // Media3 draws a row with a new source a random place in the shuffled order.
        val fake = FakePlayer(3_000, current = 1_000, shuffled = true)
        val moved = (0 until 3_000 step 60).toList() - 1_000
        val retagged = (1 until 3_000 step 3).toList() - 1_000

        fake.refresh(retagged, moved)

        assertEquals(moved.toSet(), fake.newSources)
        fake.assertTitles(retagged, moved)
    }

    @Test
    fun aPlayingFileThatMovedKeepsItsPosition() {
        val fake = FakePlayer(100, current = 50)
        fake.refresh(retagged = listOf(1, 2), moved = listOf(49, 50, 51))
        assertEquals(listOf(50 to 42_000L), fake.seeks)
        assertEquals(listOf(50..50), fake.commands.filter { 50 in it })
        fake.assertTitles(listOf(1, 2), listOf(49, 50, 51))
    }

    @Test
    fun aRowWhoseAddressThePlayerDoesNotTellIsNeverSentUnchanged() {
        val fake = FakePlayer(1_000, current = 0)
        val retagged = (2 until 1_000 step 2).toList()
        fake.refresh(retagged, unknown = setOf(501))
        assertTrue(fake.commands.none { 501 in it })
        assertTrue(fake.commands.size <= 40, "${fake.commands.size} player commands")
        fake.assertTitles(retagged)
    }

    private companion object {
        const val NEW = "new"
        const val MOVED = "moved"

        val MediaItem.title: String get() = mediaMetadata.title.toString()

        fun item(id: String, title: String): MediaItem = MediaItem.Builder()
            .setMediaId(id)
            .setMediaMetadata(MediaMetadata.Builder().setTitle(title).build())
            .build()
    }
}
