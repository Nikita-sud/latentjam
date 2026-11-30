/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.CentredRows
import io.github.nikitasud.latentjam.smart.chain.ScaledRows
import io.github.nikitasud.latentjam.smart.chain.SmartSnapshot
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledgePack
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.EntityIndexBytes
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.minutes

/**
 * What one SMART press holds in memory, and that holding less of it changes nothing it plans.
 *
 * The fixture is a library the size where the hub penalty samples its anchors, built the way the app
 * builds one: audio and text vectors in the engine's own indexes, descriptors from an artist pack (for
 * the artists it knows) and the adapter (for the rest), rows without any text, energies on some, a
 * restart whose history names tracks the library no longer lists, marked playlists and a top-up.
 * Every value is derived from integer arithmetic, so the floats are the same on every platform.
 */
internal class SmartPressFootprintTest {
    private val limit = 10.minutes

    @Test
    fun `a SMART press builds the recorded snapshot and plans the recorded queues`() = runTest(timeout = limit) {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val first = engine(audioStore, textStore)
        first.initialize()
        assertEquals(library.size, first.indexLibrary(library).indexed)
        first.ensureMetadataVectors(library)
        first.persistPendingAnalysis()

        val planned = buildList {
            for (seed in listOf(3, 404, 777)) add("plain $seed: " + first.smartQueue(library[seed], library, 12).text())
        }
        val firstSnapshot = digest(requireNotNull(first.smartSnapshot(emptyList())))

        // A restart restores both indexes; the library it lists has lost its last hundred tracks, and the
        // history still names a few of them. Judged scoring, a run penalty, marked playlists and a top-up.
        val restarted = engine(audioStore, textStore, judged = true)
        restarted.initialize()
        val listed = library.dropLast(100)
        val groups = listOf(
            (200 until 230).map { library[it].id }.toSet(),
            (600 until 612).map { library[it].id }.toSet(),
        )
        val start = restarted.smartQueue(library[205], listed, 12, history, groups)
        val tail = listed.first { it.id == start.last() }
        val rest = listed.filter { it.id !in start && it.id != library[205].id }
        val topUp = restarted.continueSmartQueue(
            tail, rest, 12, history, groups, precedingTrackIds = listOf(library[205].id) + start.dropLast(1),
        )
        val restartedSnapshot = digest(requireNotNull(restarted.smartSnapshot(history)))

        val queues = planned + listOf("judged start: " + start.text(), "judged top-up: " + topUp.text())
        assertEquals(RECORDED_FIRST_SNAPSHOT, firstSnapshot, "first engine's snapshot")
        assertEquals(RECORDED_RESTARTED_SNAPSHOT, restartedSnapshot, "restarted engine's snapshot")
        assertEquals(RECORDED_QUEUES, queues)
    }

    @Test
    fun `tracks the library does not show keep their analysis and SMART reads what it read without them`() = runTest(timeout = limit) {
        // Hidden tracks and the tracks of a source switched off: here the last hundred, four of them in the history.
        val shown = library.dropLast(100)
        val notShown = library.takeLast(100).mapTo(HashSet()) { it.id }
        suspend fun restored(): Triple<DefaultSimilarityEngine, FakeIndexStore, FakeIndexStore> {
            val audioStore = FakeIndexStore()
            val textStore = FakeIndexStore()
            val built = engine(audioStore, textStore)
            built.initialize()
            built.indexLibrary(library)
            built.ensureMetadataVectors(library)
            built.persistPendingAnalysis()
            built.release()
            return Triple(engine(audioStore, textStore).also { it.initialize() }, audioStore, textStore)
        }
        // As it was: their analysis dropped with that of tracks that are gone.
        val (pruned) = restored()
        pruned.synchronizeLibrary(shown, pruneMissing = true)
        val (kept, audioStore, textStore) = restored()
        kept.synchronizeLibrary(shown, pruneMissing = true, notShown = notShown)

        assertEquals(notShown, notShown.filterTo(HashSet()) { kept.embedding(it) != null }, "nothing to analyse again")
        assertEquals(
            digest(requireNotNull(pruned.smartSnapshot(history))),
            digest(requireNotNull(kept.smartSnapshot(history))),
            "the rows SMART measures against are the shown library's, with or without the kept analysis",
        )
        for (seed in listOf(3, 404, 777)) {
            val queue = kept.smartQueue(library[seed], shown, 12, history)
            assertEquals(pruned.smartQueue(library[seed], shown, 12, history), queue)
            assertEquals(emptyList(), queue.filter { it in notShown }, "never offered")
        }
        assertEquals(emptyList(), kept.semanticSearch("Rock", limit = library.size).filter { it.trackId in notShown })
        assertEquals(pruned.semanticSearch("Rock", limit = 20), kept.semanticSearch("Rock", limit = 20))
        assertEquals(pruned.state.value, kept.state.value, "the count of analysed tracks is of the shown ones")

        // Kept on storage too, and a track that is truly gone still loses its analysis.
        val gone = shown.last()
        kept.synchronizeLibrary(shown.dropLast(1), pruneMissing = true, notShown = notShown)
        assertEquals(null, kept.embedding(gone.id))
        kept.release()
        val restarted = engine(audioStore, textStore).also { it.initialize() }
        restarted.synchronizeLibrary(shown.dropLast(1), pruneMissing = true, notShown = notShown)
        assertEquals(notShown.size, notShown.count { restarted.embedding(it) != null })
        assertEquals(null, restarted.embedding(gone.id))
        // Shown again (un-hidden, the source switched back on): offered again, with nothing analysed anew.
        val back = library.last()
        restarted.synchronizeLibrary(shown.dropLast(1) + back, pruneMissing = true, notShown = notShown - back.id)
        assertEquals(true, requireNotNull(restarted.smartSnapshot(emptyList())).tracks.any { it.id == back.id })
    }

    @Test
    fun `an engine told what the library does not show plans without those tracks before any sync`() = runTest(timeout = limit) {
        // A process with no screen (a headset, a car, the widget) restores the index and plans; nothing has
        // synchronized the library there. The last hundred tracks are hidden, four of them in the history.
        val shown = library.dropLast(100)
        val notShown = library.takeLast(100).mapTo(HashSet()) { it.id }
        suspend fun stored(): Pair<FakeIndexStore, FakeIndexStore> {
            val audioStore = FakeIndexStore()
            val textStore = FakeIndexStore()
            val built = engine(audioStore, textStore)
            built.initialize()
            built.indexLibrary(library)
            built.ensureMetadataVectors(library)
            built.persistPendingAnalysis()
            built.release()
            return audioStore to textStore
        }
        // As 0.9.5 had it: the hidden tracks' rows pruned.
        val pruned = stored().let { (audio, text) -> engine(audio, text) }
        pruned.initialize()
        pruned.synchronizeLibrary(shown, pruneMissing = true)

        val headless = stored().let { (audio, text) -> engine(audio, text) }
        headless.setNotShown(notShown)
        headless.initialize()
        assertEquals(notShown.size, notShown.count { headless.embedding(it) != null }, "their analysis is restored")

        for (seed in listOf(3, 404, 777)) {
            val queue = headless.smartQueue(library[seed], shown, 12, history)
            assertEquals(pruned.smartQueue(library[seed], shown, 12, history), queue)
            assertEquals(emptyList(), queue.filter { it in notShown })
        }
        val rows = requireNotNull(headless.smartSnapshot(history)).tracks.map { it.id }
        assertEquals(emptyList(), rows.filter { it in notShown }, "no hidden track is a row, history or not")
        assertEquals(digest(requireNotNull(pruned.smartSnapshot(history))), digest(requireNotNull(headless.smartSnapshot(history))))
        assertEquals(pruned.state.value, headless.state.value, "the count is of the shown tracks")
        assertEquals(emptyList(), headless.semanticSearch("Rock", limit = library.size).filter { it.trackId in notShown })
        assertEquals(emptyList(), headless.audioNeighbours(library[3].id, k = library.size).filter { it.trackId in notShown })
        val next = headless.nextTrack(ListeningContext(seed = library.last()))
        assertEquals(false, (next as? NextTrackResult.Match)?.trackId in notShown, "the nearest track to a hidden one is a shown one")

        // A scan that saw only part of the device adds to what is out of sight and takes nothing away.
        val also = shown.last().id
        headless.setNotShown(setOf(also), complete = false)
        val after = requireNotNull(headless.smartSnapshot(history)).tracks.map { it.id }
        assertEquals(emptyList(), after.filter { it in notShown })
    }

    @Test
    fun `with the hub kept a cold press computes the exact hub and every press plans the recorded queues`() = runTest(timeout = limit) {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val first = engine(audioStore, textStore, backgroundHub = true)
        first.initialize()
        assertEquals(library.size, first.indexLibrary(library).indexed)
        first.ensureMetadataVectors(library)
        first.persistPendingAnalysis()

        // Cold: no kept hub fits these rows, so the build computes it, as every build did in 0.9.3 (review 0.9.4 round
        // 4: a stand-in of zeros planned other queues than the exact hub).
        val cold = requireNotNull(first.smartSnapshot(emptyList()))
        assertEquals(RECORDED_FIRST_SNAPSHOT, digest(cold), "a cold press has the exact hub")
        first.awaitBackgroundHub()
        val planned = buildList {
            for (seed in listOf(3, 404, 777)) add("plain $seed: " + first.smartQueue(library[seed], library, 12).text())
        }
        assertEquals(RECORDED_FIRST_SNAPSHOT, digest(requireNotNull(first.smartSnapshot(emptyList()))), "first engine's snapshot")

        val restarted = engine(audioStore, textStore, judged = true, backgroundHub = true)
        restarted.initialize()
        val listed = library.dropLast(100)
        val groups = listOf(
            (200 until 230).map { library[it].id }.toSet(),
            (600 until 612).map { library[it].id }.toSet(),
        )
        // A cold press (the restored library is listed by the press itself) computes the hub; the recorded ones reuse it.
        restarted.smartQueue(library[205], listed, 12, history, groups)
        restarted.awaitBackgroundHub()
        val start = restarted.smartQueue(library[205], listed, 12, history, groups)
        val tail = listed.first { it.id == start.last() }
        val rest = listed.filter { it.id !in start && it.id != library[205].id }
        val topUp = restarted.continueSmartQueue(
            tail, rest, 12, history, groups, precedingTrackIds = listOf(library[205].id) + start.dropLast(1),
        )
        assertEquals(RECORDED_RESTARTED_SNAPSHOT, digest(requireNotNull(restarted.smartSnapshot(history))), "restarted")
        assertEquals(RECORDED_QUEUES, planned + listOf("judged start: " + start.text(), "judged top-up: " + topUp.text()))
    }

    @Test
    fun `a warm-up before the first press gives that press the exact hub and keeps no snapshot`() = runTest(timeout = limit) {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val built = engine(audioStore, textStore)
        built.initialize()
        built.indexLibrary(library)
        built.ensureMetadataVectors(library)
        built.persistPendingAnalysis()
        built.release()

        // The same restored index without the background hub: its first press computes the hub itself.
        val computed = engine(audioStore, textStore)
        computed.initialize()
        computed.synchronizeLibrary(library, pruneMissing = false)
        val expected = requireNotNull(computed.smartSnapshot(emptyList()))

        val restarted = engine(audioStore, textStore, backgroundHub = true)
        restarted.initialize()
        restarted.synchronizeLibrary(library, pruneMissing = false)
        restarted.warmSmart()
        restarted.awaitBackgroundHub()
        val first = requireNotNull(restarted.smartSnapshot(emptyList()))
        assertEquals(digest(expected), digest(first), "the first press after a warm-up has the exact hub")
        assertEquals(computed.smartQueue(library[3], library, 12), restarted.smartQueue(library[3], library, 12))

        // The rows change (a removal here; new analysis alike): the next warm-up refreshes the hub, not a stand-in.
        val smaller = library.dropLast(100)
        computed.synchronizeLibrary(smaller, pruneMissing = true)
        restarted.synchronizeLibrary(smaller, pruneMissing = true)
        restarted.warmSmart()
        restarted.awaitBackgroundHub()
        assertEquals(
            digest(requireNotNull(computed.smartSnapshot(emptyList()))),
            digest(requireNotNull(restarted.smartSnapshot(emptyList()))),
            "the warm-up after a change of rows has the exact hub",
        )
    }

    @Test
    fun `a snapshot rebuilt for a tag change while the hub pass runs still gets the exact hub`() = runTest(timeout = limit) {
        val engine = engine(FakeIndexStore(), FakeIndexStore(), backgroundHub = true)
        engine.initialize()
        engine.indexLibrary(library)
        engine.ensureMetadataVectors(library)
        engine.smartSnapshot(emptyList())
        // A tag edit re-encodes one text vector: the snapshot is rebuilt for the same audio rows, the pass keeps running.
        val edited = library[10].copy(title = "Edited title")
        engine.ensureMetadataVectors(listOf(edited))
        engine.smartSnapshot(emptyList())
        engine.awaitBackgroundHub()
        val warm = requireNotNull(engine.smartSnapshot(emptyList()))
        val exact = SmartSnapshot.computeHubPenalty(warm.centeredAudio)
        assertEquals(exact.map(Float::toRawBits), warm.hubPenalty.map(Float::toRawBits))
    }

    @Test
    fun `a folder name the library no longer shows as an album is still what SMART ranks with`() = runTest(timeout = limit) {
        // As the scan reports songs whose files name no album: filed under their folder's name. Every sixth
        // track here, the untagged ones among them, in folders whose names are class words too.
        val folders = listOf("Audiobooks", "Karaoke", "Interviews", "Music")
        val scanned = library.mapIndexed { k, track ->
            if (k % 6 != 1) track else track.copy(album = folders[k % folders.size], folderPath = "Music/" + folders[k % folders.size])
        }
        // As the library publishes them: no album to show, the scanner's kept beside it.
        val shown = scanned.map { if (it.folderPath == null) it else it.copy(album = null, scannerAlbum = it.album) }
        assertEquals(184, shown.count { it.album == null && it.rankingAlbum != null })

        for (judged in listOf(false, true)) {
            suspend fun built(tracks: List<TrackDescriptor>): DefaultSimilarityEngine {
                val engine = engine(FakeIndexStore(), FakeIndexStore(), judged = judged)
                engine.initialize()
                engine.indexLibrary(tracks)
                engine.ensureMetadataVectors(tracks)
                return engine
            }
            val fromScan = built(scanned)
            val fromShown = built(shown)
            val expected = requireNotNull(fromScan.smartSnapshot(history))
            val actual = requireNotNull(fromShown.smartSnapshot(history))
            assertEquals(digest(expected), digest(actual), "judged=$judged: the rows")
            // The album of the same-album term, the class text and the repeat identity of an uncredited row.
            assertEquals(expected.tracks.map { it.meta }, actual.tracks.map { it.meta }, "judged=$judged: the metadata")
            for (seed in listOf(1, 7, 13, 3, 404, 777)) {
                assertEquals(
                    fromScan.smartQueue(scanned[seed], scanned, 12, history),
                    fromShown.smartQueue(shown[seed], shown, 12, history),
                    "judged=$judged: the queue from $seed",
                )
            }
        }
    }

    /** A real index that counts the calls that copy a stored vector: [VectorIndex.vector] and [VectorIndex.entries]. */
    private class CopyCountingIndex(private val inner: InMemoryVectorIndex) : VectorIndex by inner {
        var copiedVectors = 0

        override fun vector(id: TrackId): FloatArray? = inner.vector(id).also { if (it != null) copiedVectors++ }

        override fun entries(): Map<TrackId, FloatArray> = inner.entries().also { copiedVectors += it.size }
    }

    @Test
    fun `a SMART press reads the stored vectors without copying them`() = runTest(timeout = limit) {
        val audio = CopyCountingIndex(InMemoryVectorIndex(SmartSnapshot.AUDIO_DIM))
        val text = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val engine = engine(FakeIndexStore(), FakeIndexStore(), audio = audio, text = text)
        engine.initialize()
        engine.indexLibrary(library)
        engine.ensureMetadataVectors(library)
        audio.copiedVectors = 0
        text.copiedVectors = 0

        assertEquals(12, engine.smartQueue(library[3], library, 12, history).size)

        // Before, every row was copied out of the audio index and twice out of the text index (its
        // text vector, and the input of its descriptor): 1,101 and 2,112 copies for this library.
        assertEquals(0, audio.copiedVectors, "audio vectors copied by one press")
        assertEquals(0, text.copiedVectors, "text vectors copied by one press")
    }

    @Test
    fun `shipped Engine B reads stored vectors without copying and restores identically`() = runTest(timeout = limit) {
        val audioStore = FakeIndexStore()
        val textStore = FakeIndexStore()
        val semTextStore = FakeIndexStore()
        val audio = CopyCountingIndex(InMemoryVectorIndex(SmartSnapshot.AUDIO_DIM))
        val text = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val semText = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val first = engine(
            audioStore, textStore, judged = true, audio = audio, text = text,
            engineB = true, semText = semText, semTextStore = semTextStore,
        )
        first.initialize()
        first.indexLibrary(library)
        first.ensureMetadataVectors(library)
        first.persistPendingAnalysis()
        audio.copiedVectors = 0
        text.copiedVectors = 0
        semText.copiedVectors = 0

        val planned = listOf(3, 404, 777).map { seed -> first.smartQueue(library[seed], library, 12, history) }
        assertEquals(listOf(12, 12, 12), planned.map { it.size })
        assertEquals(0, audio.copiedVectors, "audio vectors copied by Engine B presses")
        assertEquals(0, text.copiedVectors, "text vectors copied by Engine B presses")
        assertEquals(0, semText.copiedVectors, "semantic text vectors copied by Engine B presses")

        val sem1 = requireNotNull(requireNotNull(first.smartSnapshot(history)).semanticText) {
            "Engine B snapshot carries centred artist-free semanticText"
        }
        val sem1Rows = Array(sem1.size) { r -> FloatArray(sem1.dim).also { sem1.copyRow(r, it) } }
        first.release()

        val restartedAudio = CopyCountingIndex(InMemoryVectorIndex(SmartSnapshot.AUDIO_DIM))
        val restartedText = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val restartedSemText = CopyCountingIndex(InMemoryVectorIndex(TextEncoder.TEXT_DIM))
        val restarted = engine(
            audioStore, textStore, judged = true, audio = restartedAudio, text = restartedText,
            engineB = true, semText = restartedSemText, semTextStore = semTextStore,
        )
        restarted.initialize()
        restarted.synchronizeLibrary(library, pruneMissing = false)
        restartedAudio.copiedVectors = 0
        restartedText.copiedVectors = 0
        restartedSemText.copiedVectors = 0

        val restoredPlanned = listOf(3, 404, 777).map { seed -> restarted.smartQueue(library[seed], library, 12, history) }
        assertEquals(planned, restoredPlanned, "restored Engine B queues match")
        assertEquals(0, restartedAudio.copiedVectors, "restored audio vectors copied by Engine B presses")
        assertEquals(0, restartedText.copiedVectors, "restored text vectors copied by Engine B presses")
        assertEquals(0, restartedSemText.copiedVectors, "restored semantic text vectors copied by Engine B presses")

        val sem2 = requireNotNull(requireNotNull(restarted.smartSnapshot(history)).semanticText)
        assertEquals(sem1.size, sem2.size, "restored semanticText row count")
        assertEquals(sem1.dim, sem2.dim, "restored semanticText dim")
        val row2 = FloatArray(sem2.dim)
        var maxDelta = 0f
        for (r in 0 until sem2.size) {
            sem2.copyRow(r, row2)
            for (d in 0 until sem2.dim) {
                val delta = abs(sem1Rows[r][d] - row2[d])
                if (delta > maxDelta) maxDelta = delta
            }
        }
        assertTrue(maxDelta < 1e-5f, "restored semanticText matches within 1-ULP adopt re-norm (maxDelta=$maxDelta)")
    }

    // ---------------------------------------------------------------- fixture

    private fun engine(
        audioStore: IndexStore,
        textStore: IndexStore,
        judged: Boolean = false,
        audio: VectorIndex = InMemoryVectorIndex(SmartSnapshot.AUDIO_DIM),
        text: VectorIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
        backgroundHub: Boolean = false,
        engineB: Boolean = false,
        semText: VectorIndex = InMemoryVectorIndex(TextEncoder.TEXT_DIM),
        semTextStore: IndexStore? = null,
    ) =
        DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(audioVectors),
            index = audio,
            store = audioStore,
            config = SmartEngineConfig(
                embeddingDim = SmartSnapshot.AUDIO_DIM, modelVersion = "footprint",
                continueAfterExhaustion = judged, judgedScoring = judged, artistRunPenalty = if (judged) 0.5f else 0f,
                backgroundHub = backgroundHub, engineB = engineB,
            ),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "footprint"),
            textEncoder = FixtureTextEncoder,
            textIndex = text,
            textStore = textStore,
            artistKnowledge = knowledge,
            semTextIndex = if (engineB) semText else null,
            semTextStore = semTextStore,
        )

    private fun List<TrackId>.text() = joinToString(" ") { it.value }

    /** xorshift64*; the top 24 bits give exact floats in [0, 1). */
    private class Stream(seed: Long) {
        private var state = seed or 1L
        fun nextLong(): Long {
            state = state xor (state ushr 12)
            state = state xor (state shl 25)
            state = state xor (state ushr 27)
            return state * 2685821657736338717L
        }
        fun nextInt(bound: Int): Int = ((nextLong() ushr 33) % bound).toInt()
        fun unit(): Float = (nextLong() ushr 40).toInt() / 16_777_216f
        fun centred(): Float = unit() + unit() + unit() - 1.5f
    }

    private val syllables = listOf("ka", "lo", "mi", "ra", "zu", "te", "no", "vi", "sa", "dre")
    private val artists = List(48) { a ->
        (syllables[a % 10] + syllables[(a / 10 + a) % 10] + syllables[(a * 7 + 3) % 10]).replaceFirstChar { it.uppercase() }
    }

    /** The pack knows the first sixteen; the adapter guesses the rest from their text vectors. */
    private val knownArtists = artists.take(16)
    private val genres = listOf("Rock", "Pop", "Jazz", "Electronic", "Folk", "Hip-Hop", "Classical", "Metal")

    private val library: List<TrackDescriptor> = run {
        val stream = Stream(0x5EED)
        List(1_100) { k ->
            val id = TrackId("t" + k.toString().padStart(4, '0'))
            val untagged = k % 25 == 7
            val artist = artists[stream.nextInt(artists.size)]
            val partner = if (k % 19 == 4) artists[stream.nextInt(artists.size)] else null
            TrackDescriptor(
                id = id,
                title = if (untagged) null else "Song $k",
                artist = when {
                    untagged -> null
                    partner != null -> "$artist & $partner"
                    else -> artist
                },
                artists = if (partner != null) listOf(artist, partner) else emptyList(),
                album = if (untagged) null else "Album ${k / 12}",
                genre = if (untagged) null else genres[artists.indexOf(artist) % genres.size],
                year = if (untagged || k % 5 == 0) null else 1960 + (k * 7) % 60,
                durationMs = 120_000L + (k * 977L) % 240_000L,
                energy = if (k % 3 == 0) (k % 10) / 10f else null,
                audioUri = "test://$k",
            )
        }
    }

    /** Sixteen sound clusters around a shared offset, as real embeddings share a mean direction. */
    private val audioVectors: MutableMap<TrackId, FloatArray> = run {
        val stream = Stream(0xA0D10)
        val offset = FloatArray(SmartSnapshot.AUDIO_DIM) { stream.centred() * 0.8f }
        val centres = List(16) { FloatArray(SmartSnapshot.AUDIO_DIM) { stream.centred() } }
        library.associateTo(mutableMapOf()) { track ->
            val centre = centres[stream.nextInt(centres.size)]
            track.id to FloatArray(SmartSnapshot.AUDIO_DIM) { d -> offset[d] + centre[d] + 0.7f * stream.centred() }
        }
    }

    private val history: List<SmartHistoryEvent> = listOf(1_010, 1_050, 12, 1_099, 330, 1_020).mapIndexed { i, k ->
        SmartHistoryEvent(library[k].id, startedAtMs = 1_000L * i, playedFraction = 0.5f + i / 20f, completed = i % 2 == 0, skipped = i == 3)
    }

    /** Genre and artist set the direction, the rest of the string a little noise: like the student, roughly. */
    private object FixtureTextEncoder : TextEncoder {
        override suspend fun load(): Result<Unit> = Result.success(Unit)
        override fun encode(metadata: String): FloatArray {
            val words = metadata.split("; ")
            val genre = Stream(hash(words.first()))
            val rest = Stream(hash(metadata))
            return FloatArray(TextEncoder.TEXT_DIM) { genre.centred() + 0.4f * rest.centred() }
        }
        override fun close(): Unit = Unit
    }

    private val knowledge = ArtistKnowledge(
        MusicEntityResolver {
            AssetBytes.of(
                EntityIndexBytes.of(
                    *knownArtists.mapIndexed { id, name -> name.lowercase() to intArrayOf(id) }.toTypedArray(),
                    entityCount = knownArtists.size,
                ),
            )
        },
        loadAdapter = { adapterBytes() },
        loadPack = { AssetBytes.of(packBytes()) },
    )

    /** Version 2: 384 wide, two sub-spaces of four centroids, every known artist confident. */
    private fun packBytes(): ByteArray {
        val out = ArrayList<Byte>()
        fun u8(value: Int) { out += value.toByte() }
        fun u16(value: Int) { u8(value and 0xff); u8(value shr 8) }
        fun u32(value: Int) { u16(value and 0xffff); u16(value ushr 16) }
        val stream = Stream(0xBAC4)
        "LJKNOW1\u0000".encodeToByteArray().forEach { out += it }
        u32(2); u16(TextEncoder.TEXT_DIM); u8(2); u16(4); u32(knownArtists.size)
        repeat(2 * 4 * TextEncoder.TEXT_DIM / 2) { u16(HALVES[stream.nextInt(HALVES.size)]) }
        knownArtists.forEachIndexed { id, name ->
            u8(id % 4); u8((id / 4) % 4); u16(ArtistKnowledgePack.fingerprint(name))
            u8(if (id % 3 == 0) ArtistKnowledgePack.LANGUAGES.indexOf("ro") + 1 else 0); u8(0)
            u8(if (id % 2 == 0) (1970 - 1000) / 10 + 1 + id % 4 else 0)
            u8(200)
        }
        return out.toByteArray()
    }

    /**
     * Version 1: input 384, hidden 8. The first layer is zero, so the guess is the track's text vector
     * plus a fixed offset: GELU's tanh may round differently on another platform, GELU(0) cannot.
     */
    private fun adapterBytes(): ByteArray {
        val out = ArrayList<Byte>()
        fun u16(value: Int) { out += (value and 0xff).toByte(); out += (value shr 8).toByte() }
        val stream = Stream(0xADA97)
        val width = TextEncoder.TEXT_DIM
        val hidden = 8
        "LJADPT1\u0000".encodeToByteArray().forEach { out += it }
        u16(1); u16(0); u16(width); u16(hidden)
        repeat(hidden * width + hidden) { u16(0) }
        repeat(width * hidden + width) { u16(HALVES[stream.nextInt(HALVES.size)]) }
        return out.toByteArray()
    }

    // ---------------------------------------------------------------- digests

    /** One FNV-1a 64 per field, so a mismatch names what moved. */
    private fun digest(snapshot: SmartSnapshot): String = with(snapshot) {
        listOf(
            "size=$size",
            "ids=" + fnv { tracks.forEach { track -> track.id.value.encodeToByteArray().forEach(::byte) } },
            "energy=" + fnv { tracks.forEach { floatBits(it.energy) } },
            "rawAudio=" + rows(rawAudio),
            "centeredAudio=" + centred(centeredAudio),
            "hubPenalty=" + floats(hubPenalty),
            "typicality=" + floats(typicality),
            "centeredText=" + centred(centeredText),
            "hasText=" + booleans(hasText),
            "rawText=" + rows(rawText),
            "descriptorDim=$descriptorDim",
            "centeredDescriptor=" + centred(centeredDescriptor),
            "hasDescriptor=" + booleans(hasDescriptor),
        ).joinToString("\n")
    }

    private class Fnv {
        var hash = -0x340d631b7bdddcdbL
        fun byte(value: Byte) {
            hash = (hash xor (value.toLong() and 0xff)) * 0x100000001b3L
        }
        fun floatBits(value: Float) {
            val bits = value.toRawBits()
            for (shift in 0 until 32 step 8) byte((bits ushr shift).toByte())
        }
    }

    private fun fnv(fill: Fnv.() -> Unit): String = Fnv().apply(fill).hash.toULong().toString(16)

    private fun floats(values: FloatArray?): String =
        if (values == null) "null" else "${values.size}:" + fnv { values.forEach(::floatBits) }

    /**
     * As [floats] over the centred rows laid end to end: the digest the centred matrix had before the snapshot stopped
     * holding one, so the recorded digests below still pin every centred float.
     */
    private fun centred(values: CentredRows?): String =
        if (values == null) "null" else "${values.size * values.dim}:" + fnv {
            val row = FloatArray(values.dim)
            for (r in 0 until values.size) {
                values.copyRow(r, row)
                row.forEach(::floatBits)
            }
        }

    /** As [floats] over the rows laid end to end: the digest a matrix of them would have. */
    private fun rows(values: ScaledRows?): String =
        if (values == null) "null" else "${values.size * values.dim}:" + fnv {
            for (row in 0 until values.size) for (d in 0 until values.dim) floatBits(values[row, d])
        }

    private fun booleans(values: BooleanArray?): String =
        if (values == null) "null" else "${values.count { it }}/${values.size}:" + fnv { values.forEach { byte(if (it) 1 else 0) } }

    private companion object {
        // Recorded on fix/low-memory-launch (10d997b1), where the engine copied every row out of both
        // indexes and the snapshot kept those copies and the decoded descriptors for its lifetime.
        val RECORDED_FIRST_SNAPSHOT = """
            size=1100
            ids=20b983bccbb82217
            energy=53b4618bdf687be2
            rawAudio=1056000:aa0581cd6e317998
            centeredAudio=1056000:43af54e706928b34
            hubPenalty=1100:7dbc15cd62357426
            typicality=1100:1d61bfa0f90cb040
            centeredText=422400:680ecd119088f9ee
            hasText=1056/1100:50c93651befb3c45
            rawText=422400:b0c16aec78ea6922
            descriptorDim=384
            centeredDescriptor=422400:91f8af2ac45217f5
            hasDescriptor=1057/1100:b830b4143d899f10
        """.trimIndent()

        val RECORDED_RESTARTED_SNAPSHOT = """
            size=1004
            ids=1c2f678a39cbb857
            energy=86315682949ace46
            rawAudio=963840:c2b9a9ea55e54b1f
            centeredAudio=963840:28cf7f3f8d0252ea
            hubPenalty=1004:e3f3cbbdc6fc988e
            typicality=1004:db9512c85be2b51e
            centeredText=385536:7938ef89bc340844
            hasText=964/1004:923d8d45e328dc59
            rawText=385536:fd7d97554967899
            descriptorDim=384
            centeredDescriptor=385536:998ab39d5f8679cc
            hasDescriptor=961/1004:38536dbd15782020
        """.trimIndent()

        // 0.9.4 (docs/review-0.9.4.md): the judged start changed with ChainConfig.HUB_PENALTY_BETA 1.0 → 0.25, the
        // judged top-up with it and with the pack-language sets (TrackMeta.artistLanguages: the fixture's known
        // artists carry pack languages). Both pieces reverted give the 0.9.3 queues back; queue hygiene, genre sets
        // and the artist-key union do not move these queues. The plain chain's three are unchanged. Review round 2: the
        // languages compare by script when either side has no pack language (rule K), which moved the top-up again.
        val RECORDED_QUEUES = listOf(
            "plain 3: t1000 t0210 t0199 t0304 t0610 t0965 t0665 t0984 t0057 t0080 t0781 t0016",
            "plain 404: t0296 t0548 t0932 t0351 t0678 t0647 t0677 t0970 t0393 t0457 t0624 t0632",
            "plain 777: t0142 t0906 t0973 t1091 t0857 t0246 t0444 t0134 t0582 t0122 t0921 t0837",
            "judged start: t0931 t0449 t0715 t0983 t0416 t0600 t0105 t0834 t0710 t0167 t0997 t0042",
            "judged top-up: t0154 t0676 t0445 t0720 t0021 t0256 t0828 t0130 t0590 t0361 t0439 t0171",
        )

        /** ±1/16, ±1/8 and 0 as FP16 bit patterns: exact, so the decoded floats are too. */
        val HALVES = intArrayOf(0x2C00, 0xAC00, 0x3000, 0xB000, 0x0000)

        fun hash(text: String): Long {
            var hash = -0x340d631b7bdddcdbL
            for (byte in text.encodeToByteArray()) hash = (hash xor (byte.toLong() and 0xff)) * 0x100000001b3L
            return hash
        }
    }
}
