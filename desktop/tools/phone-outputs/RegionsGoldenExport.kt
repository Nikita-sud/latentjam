/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.EmbeddingBackend
import io.github.nikitasud.latentjam.smart.HalfRowStore
import io.github.nikitasud.latentjam.smart.InMemoryVectorIndex
import io.github.nikitasud.latentjam.smart.IndexStore
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.SmartEngineConfig
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.StoredIndexSnapshot
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.VectorIndex
import io.github.nikitasud.latentjam.smart.cluster.IdentityRegion
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorlds
import io.github.nikitasud.latentjam.smart.cluster.RegionIdentity
import io.github.nikitasud.latentjam.smart.cluster.RegionIdentityCodec
import io.github.nikitasud.latentjam.smart.cluster.RegionIdentitySnapshot
import io.github.nikitasud.latentjam.smart.cluster.WorldNamingGroups
import io.github.nikitasud.latentjam.smart.di.smartEnergyQualifier
import io.github.nikitasud.latentjam.smart.di.smartEngineBTextQualifier
import io.github.nikitasud.latentjam.smart.di.smartEngineModule
import io.github.nikitasud.latentjam.smart.di.smartTextIndexQualifier
import io.github.nikitasud.latentjam.smart.readIndexSnapshotFile
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlinx.coroutines.runBlocking
import org.koin.dsl.koinApplication
import org.koin.dsl.module
import kotlin.test.Test

/**
 * Region discovery, naming and identity over the stand libraries, for desktop/crates/lj-smart/tests/regions_golden.rs.
 * Kept outside the Gradle source sets: run.sh beside it copies it into an unpacked tag and runs it there.
 */
class RegionsGoldenExport {
    @Test
    fun exportsRegions() {
        val root = System.getenv("LJ_PHONE_STAND")?.let(::File) ?: return
        val out = File(System.getenv("LJ_REGIONS_GOLDEN_OUT") ?: return).also { it.mkdirs() }
        runBlocking {
            for (name in LIBS) {
                val line = export(File(root, "inputs/$name"))
                File(out, "$name.json").writeText(line + "\n", Charsets.UTF_8)
                println("regions golden: $name")
            }
        }
    }

    private val ml = File(System.getenv("LJ_GOLDEN_ML") ?: "../androidApp/src/main/assets/ml")
    private fun asset(n: String): ByteArray? = File(ml, n).takeIf { it.isFile }?.readBytes()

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

    private fun fileStore(file: File?): IndexStore = object : IndexStore {
        override suspend fun load(modelVersion: String) = loadSnapshot(modelVersion)?.entries
        override suspend fun loadSnapshot(modelVersion: String) = file?.takeIf { it.isFile }?.let { readIndexSnapshotFile(it, modelVersion) }
        override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) = Unit
        override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) = Unit
        override suspend fun clear() = Unit
    }

    private fun encoder(dir: File): TextEncoder {
        val strings = File(dir, "text/strings.txt").readLines(Charsets.UTF_8)
        val buf = ByteBuffer.wrap(File(dir, "text/vectors.f32").readBytes()).order(ByteOrder.LITTLE_ENDIAN)
        val map = HashMap<String, FloatArray>()
        for (s in strings) map[s] = FloatArray(TextEncoder.TEXT_DIM) { buf.float }
        return object : TextEncoder {
            override suspend fun load() = Result.success(Unit)
            override fun encode(metadata: String): FloatArray? = map[metadata]?.copyOf()
            override fun close() = Unit
        }
    }

    private suspend fun engine(dir: File, library: List<TrackDescriptor>): SimilarityEngine {
        val backend = object : EmbeddingBackend {
            override suspend fun loadModel(): Result<Unit> = Result.success(Unit)
            override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> = Result.failure(IllegalStateException("no encoder"))
            override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> = Result.failure(IllegalStateException("no head"))
            override fun close() = Unit
        }
        val knowledge = ArtistKnowledge(
            MusicEntityResolver { asset("music_entities_250k.bin")?.let(AssetBytes::of) },
            loadAdapter = { asset("artist_adapter.bin") },
        ) { asset("artist_knowledge.bin")?.let(AssetBytes::of) }
        val app = koinApplication {
            modules(
                smartEngineModule,
                module {
                    single {
                        SmartEngineConfig(
                            embeddingDim = 960, modelLocator = "ml/mnv4_audio.onnx", modelVersion = AUDIO_MODEL_VERSION,
                            typicalityWeight = 0f, continueAfterExhaustion = true, judgedScoring = true, engineB = true,
                        )
                    }
                    single<EmbeddingBackend> { backend }
                    single<IndexStore> { fileStore(File(dir, "audio_index.ljix")) }
                    single<IndexStore>(smartTextIndexQualifier) { fileStore(File(dir, "text_index.ljix")) }
                    single<IndexStore>(smartEnergyQualifier) { fileStore(File(dir, "energy.ljix")) }
                    single<IndexStore>(smartEngineBTextQualifier) { fileStore(File(dir, "engineb_text_index.ljix")) }
                    single<VectorIndex>(smartEngineBTextQualifier) { InMemoryVectorIndex(TextEncoder.TEXT_DIM, HalfRowStore(TextEncoder.TEXT_DIM)) }
                    single<ArtistKnowledge> { knowledge }
                    single<TextEncoder> { encoder(dir) }
                },
            )
        }
        val engine = app.koin.get<SimilarityEngine>()
        app.close()
        engine.initialize().getOrThrow()
        engine.synchronizeLibrary(library = library, pruneMissing = true)
        return engine
    }

    private fun track(line: String): TrackDescriptor {
        val f = line.split('\t').map { it.ifEmpty { null } }
        return TrackDescriptor(
            id = TrackId(f[0]!!), title = f[1], artist = f[2], album = f[3], albumArtist = f[4], genre = f[5],
            durationMs = f[6]?.toLongOrNull(), year = f[7]?.toIntOrNull(), sizeBytes = f[8]?.toLongOrNull(),
            folderPath = f[9], fileName = f[10], storageVolume = f[11], sourceRevision = f.getOrNull(12),
            audioUri = "content://media/external/audio/media/${f[0]}",
        )
    }

    private fun fnvBits(v: FloatArray): Long {
        var h = -0x340d631b7bdddcdbL
        for (x in v) { h = h xor (x.toRawBits().toLong() and 0xFFFFFFFFL); h *= 0x100000001b3L }
        return h
    }

    private suspend fun export(dir: File): String {
        val library = GenreEnrichment(settings) { null }.apply(File(dir, "library.tsv").readLines().filter(String::isNotEmpty).map(::track))
        val engine = engine(dir, library)
        val ids = library.map { it.id }
        val space = checkNotNull(engine.libraryMixVectors(ids))
        val source = space.source
        val dim = space.dim
        val spaceIds = space.trackIds.map { it.value }
        val fingerprint = space.fingerprint
        val prod = LibraryWorlds.discover(library, space, emptyMap(), isActive = { true }, workBudgetBytes = Long.MAX_VALUE)
        val n = spaceIds.size
        val k = minOf(((maxOf(n, 1) - 1) / 60 + 1).coerceIn(8, 16), maxOf(n / 4, 1))
        val kmeans = LibraryWorlds.discover(library, checkNotNull(engine.libraryMixVectors(ids)), k, 4, emptyMap())

        val stand = DefaultPlaylists(object : PlaylistStore {
            override suspend fun read(): List<String> = File(dir, "full/playlists.txt").readLines()
            override suspend fun write(lines: List<String>) = Unit
        }).all()
        val playlists = stand.map { PlaylistPresentationIdentity(it.id, it.name, it.trackIds.toList()) } +
            prod.withIndex().filter { it.index % 2 == 0 }.take(3).map { (i, w) ->
                PlaylistPresentationIdentity("syn-$i", "Synthetic $i", w.tracks.take(maxOf(1, w.tracks.size * 7 / 10)).map { it.id.value })
            }
        val albums = LibraryCatalog.build(library).albums.map { it.title to it.tracks }
        val naming = WorldNamingGroups.of(ids.toHashSet(), playlists.map { p -> p.name to p.trackIds.map(::TrackId) }, albums)
        val named = LibraryWorlds.namedAfterGroups(prod, naming)
        val namedK = LibraryWorlds.namedAfterGroups(kmeans, naming)

        val rows = checkNotNull(engine.libraryMixRows(ids))
        val hashes = RegionIdentity.hashes(rows)
        val initial = RegionIdentity.initial(namedK, rows)
        val settled = rows.trackIds.filterIndexed { i, _ -> i % 10 != 3 }.toHashSet()
        val rediscovered = RegionIdentity.rediscover(initial, named, settled, rows, RegionIdentity.DELTA)
        val changed = library.filterIndexed { i, _ -> i % 13 == 5 }
        val present = rows.trackIds.filterIndexed { i, _ -> i % 17 != 2 }.toHashSet()
        val joined = RegionIdentity.join(rediscovered, changed, present, rows)
        val context = RegionIdentityKeeper.context(playlists, false, true, true)
        val byId = library.associateBy { it.id }
        val tags = LongArray(rows.size) { i ->
            var h = -0x340d631b7bdddcdbL
            for (c in byId[rows.trackIds[i]]?.worldIdentity().toString()) h = (h xor c.code.toLong()) * 0x100000001b3L
            h
        }
        val snapshot = RegionIdentitySnapshot(
            MapRefreshFlag.inputVersion(rows.source, rows.dim), rows.trackIds, hashes,
            BooleanArray(rows.size) { it % 7 == 0 }, rediscovered, RegionIdentity.nextId(rediscovered) + 2, context, tags,
            BooleanArray(rows.size) { it % 11 == 0 },
        )
        val bytes = RegionIdentityCodec.encode(snapshot)

        fun world(w: LibraryWorld) = obj(linkedMapOf(
            "name" to q(w.name), "nameSource" to q(w.nameSource.name), "content" to q(w.content.name),
            "semanticTitle" to q(w.semanticTitle?.name), "families" to arr(w.blendFamilies.map(::q)),
            "ids" to arr(w.tracks.map { q(it.id.value) }), "rep" to q(w.representative.id.value),
        ))
        fun region(r: IdentityRegion) = obj(linkedMapOf(
            "id" to "${r.id}", "colour" to "${r.colour}", "floor" to "${r.floor.toRawBits()}",
            "centroid" to q(fnvBits(r.centroid).toString()), "world" to world(r.world),
        ))
        return obj(linkedMapOf(
            "lib" to q(dir.name), "source" to q(source.name), "dim" to "$dim", "fingerprint" to q(fingerprint.toString()),
            "ids" to arr(spaceIds.map(::q)), "rowHashes" to arr(hashes.map { q(it.toString()) }), "k" to "$k",
            "prod" to arr(prod.map(::world)), "kmeans" to arr(kmeans.map(::world)),
            "playlists" to arr(playlists.map { p -> obj(linkedMapOf("id" to q(p.id), "name" to q(p.name), "trackIds" to arr(p.trackIds.map(::q)))) }),
            "albums" to arr(albums.map { (t, tr) -> obj(linkedMapOf("title" to q(t), "ids" to arr(tr.map { q(it.id.value) }))) }),
            "named" to arr(named.map(::world)), "namedK" to arr(namedK.map(::world)),
            "context" to q(context), "tagHashes" to arr(tags.map { q(it.toString()) }),
            "initial" to arr(initial.map(::region)), "rediscovered" to arr(rediscovered.map(::region)),
            "joined" to arr(joined.map(::region)),
            "snapshot" to q(bytes.joinToString("") { "%02x".format(it) }),
        ))
    }

    private companion object {
        val LIBS = listOf("L10_jazz-oldtime", "L08_eclectic", "L03_hiphop-beats", "L05_folk-songwriter", "L09_rock-heavy", "L13_spoken-mixed")

        fun q(s: String?): String = if (s == null) "null" else buildString {
            append('"')
            for (c in s) when (c) {
                '"' -> append("\\\""); '\\' -> append("\\\\"); '\n' -> append("\\n"); '\r' -> append("\\r"); '\t' -> append("\\t")
                else -> if (c.code < 0x20) append("\\u%04x".format(c.code)) else append(c)
            }
            append('"')
        }

        fun obj(m: Map<String, String>): String = m.entries.joinToString(",", "{", "}") { (k, v) -> q(k) + ":" + v }
        fun arr(items: List<String>): String = items.joinToString(",", "[", "]")
    }
}
