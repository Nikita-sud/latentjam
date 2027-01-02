// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldContent as Content
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource as Source
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldSemanticTitle as Title
import io.github.nikitasud.latentjam.smart.cluster.RegionIdentityCodec
import io.github.nikitasud.latentjam.smart.readIndexSnapshotFile
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.sqrt
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertSame
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking

class SoundMixNamesTest {
    private val pack = File("src/commonMain/composeResources/files/sound_titles.ljt").readBytes()
    private val model = SoundMixNames.decode(pack)
    private val tracks = List(100) { TrackDescriptor(TrackId("track$it")) }
    private val ids = tracks.map { it.id }
    private val mix = LibraryWorld("Discovery mix", tracks.take(6), Source.GENERIC, Content.MUSIC)

    // Exercise the real packed directions without depending on a private music library.
    private fun direction(key: String): FloatArray {
        val buffer = ByteBuffer.wrap(pack).order(ByteOrder.LITTLE_ENDIAN)
        buffer.int
        repeat(buffer.int) {
            val name = ByteArray(buffer.get().toInt()).also { buffer.get(it) }.decodeToString()
            buffer.position(buffer.position() + 8)
            val vector = FloatArray(384) { buffer.get().toFloat() }
            if (key == name) {
                val norm = sqrt(vector.sumOf { it.toDouble() * it })
                return FloatArray(384) { (vector[it] / norm).toFloat() }
            }
        }
        error(key)
    }

    private val positive = direction("jazz")
    private val background = FloatArray(384) { -positive[it] }
    private fun name(worlds: List<LibraryWorld>, positives: Int = 6): List<LibraryWorld> = runBlocking {
        model.assign(worlds, ids) { batch ->
            assertTrue(batch.size <= 96)
            batch.associateWith { if (ids.indexOf(it) < positives) positive else background }
        }
    }

    @Test
    fun labelsOnlyDistinctiveClustersAndKeepsUnderlyingIdentity() {
        // A uniform background makes related directions statistically indistinguishable.
        // Vary unrelated axes deterministically to break that tie.
        val random = kotlin.random.Random(322)
        val rows = ids.associateWith {
            if (it in ids.take(6)) positive else {
                val v = FloatArray(384) { random.nextFloat() - 0.5f }
                val norm = sqrt(v.sumOf { x -> x.toDouble() * x })
                FloatArray(384) { j -> (v[j] / norm).toFloat() }
            }
        }
        val named = runBlocking { model.assign(listOf(mix), ids) { b -> b.associateWith { rows.getValue(it) } } }.single()
        assertTrue(named.semanticTitle?.fromSound == true)
        assertSame(mix.tracks, named.tracks)
        assertEquals(mix, named.copy(semanticTitle = null))
        assertEquals(listOf("Localized"), regionDisplayNames(listOf(named), "Fallback", mapOf(named.semanticTitle!! to "Localized")))
    }

    @Test
    fun explicitNamesAndNonMusicDoNotReadAudio() = runBlocking {
        val keep = listOf(Source.ALBUM, Source.ARTIST, Source.PLAYLIST, Source.DECADE, Source.GENRE_BLEND)
            .map { mix.copy(nameSource = it) } + listOf(
            mix.copy(nameSource = Source.GENRE, name = "Glam Metal"),
            mix.copy(content = Content.NOVELTY), mix.copy(content = Content.SPOKEN),
            mix.copy(content = Content.SOUND_EFFECTS), mix.copy(semanticTitle = Title.INSTRUMENTAL),
        )
        assertSame(keep, model.assign(keep, ids) { error("should not read audio") })
    }

    @Test
    fun missingAudioOutliersAndUniformLibraryCannotForceATitle() = runBlocking {
        assertEquals(mix, name(listOf(mix), positives = 1).single())
        assertEquals(mix, name(listOf(mix), positives = 100).single())
        val invalid = mapOf(ids[0] to FloatArray(960), ids[1] to FloatArray(384) { Float.NaN }, ids[2] to FloatArray(384))
        assertEquals(mix, model.assign(listOf(mix), ids) { invalid }.single())
        assertEquals(mix, model.assign(listOf(mix), ids) { emptyMap() }.single())
    }

    @Test
    fun onlyOneOfTwoEqualClaimsWinsRegardlessOfPresentationOrder() {
        val second = mix.copy(tracks = tracks.subList(6, 12))
        val original = name(listOf(mix, second), 12)
        assertEquals(1, original.count { it.semanticTitle != null })
        assertEquals(original, name(listOf(second, mix), 12).reversed())
    }

    @Test
    fun titleDirectionsMatchTheWindowEncoder() {
        assertEquals("fp-window48000-bn-qat-b32-51495f03-v1", AUDIO_MODEL_VERSION)
        val digest = java.security.MessageDigest.getInstance("SHA-256").digest(pack).toHexString()
        assertEquals("0ee2520320a48715c890886c38c85c8243436619fc670b749b5c67e731101984", digest)
    }

    @Test
    fun refusesMalformedOrMismatchedResources() {
        assertFailsWith<IllegalArgumentException> { SoundMixNames.decode(pack.copyOf(pack.size - 1)) }
        assertFailsWith<IllegalArgumentException> { SoundMixNames.decode(pack + 0) }
        assertFailsWith<IllegalArgumentException> { SoundMixNames.decode(pack.copyOf().also { it[0] = 0 }) }
    }

    /** Optional local replay. No music, file names, playlist names or track IDs in the report. */
    @Test
    fun replayLocalSnapshot() {
        val dir = System.getenv("LJ_SOUND_NAMES_DIR")?.let(::File) ?: return
        val snapshot = checkNotNull(RegionIdentityCodec.decode(File(dir, "regions.bin").readBytes()))
        val worlds = snapshot.regions.sortedBy { it.id }.map { it.world }
        val rows = runBlocking { checkNotNull(readIndexSnapshotFile(File(dir, "index.bin"), AUDIO_MODEL_VERSION)).entries }
        val named = runBlocking {
            model.assign(worlds, snapshot.ids) { b -> b.mapNotNull { id -> rows[id]?.let { id to it } }.toMap() }
        }
        val result = named.mapIndexedNotNull { index, world ->
            val old = worlds[index]
            assertEquals(old, world.copy(semanticTitle = old.semanticTitle))
            val title = world.semanticTitle?.takeIf { it.fromSound } ?: return@mapIndexedNotNull null
            "$index\t${world.tracks.size}\t${world.nameSource}\t$title"
        }
        assertEquals(result.size, result.map { it.substringAfterLast('\t') }.distinct().size)
        File(dir, "assigned.tsv").writeText(result.joinToString("\n", postfix = "\n"))
    }
}
