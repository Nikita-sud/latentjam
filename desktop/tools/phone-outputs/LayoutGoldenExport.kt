/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.cluster

import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.EmbeddingBackend
import io.github.nikitasud.latentjam.smart.IndexStore
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.SmartEngineConfig
import io.github.nikitasud.latentjam.smart.StoredIndexSnapshot
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.di.smartEnergyQualifier
import io.github.nikitasud.latentjam.smart.di.smartEngineModule
import io.github.nikitasud.latentjam.smart.di.smartTextIndexQualifier
import io.github.nikitasud.latentjam.smart.readIndexSnapshotFile
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlinx.coroutines.runBlocking
import org.koin.dsl.koinApplication
import org.koin.dsl.module
import kotlin.test.Test

/**
 * The Map layout and its checkpoints over the stand libraries, for desktop/crates/lj-map/tests/layout_golden.rs.
 * Kept outside the Gradle source sets: run.sh beside it copies it into an unpacked tag and runs it there.
 */
class LayoutGoldenExport {
    @Test
    fun exportsLayoutGolden() {
        val out = System.getenv("LJ_LAYOUT_GOLDEN_OUT")?.let(::File) ?: return
        val inputs = File(System.getenv("LJ_PHONE_STAND") ?: error("LJ_PHONE_STAND"), "inputs")
        val only = System.getenv("LJ_LAYOUT_GOLDEN_LIBS")?.split(',')?.toSet()
        out.mkdirs()
        mathSamples(File(out, "math"))
        runBlocking {
            for (lib in listOf("L10_jazz-oldtime", "L05_folk-songwriter", "L03_hiphop-beats", "L12_ambient-chill", "L01_electronic-head", "L08_eclectic")) {
                if (only != null && lib !in only) continue
                val t0 = System.nanoTime()
                Lib(File(inputs, lib), File(out, lib)).export()
                println("layout golden: $lib in ${(System.nanoTime() - t0) / 1_000_000} ms")
            }
        }
    }

    private fun mathSamples(dir: File) {
        dir.mkdirs()
        val xs = ArrayList<Double>()
        var x = 10.0
        while (x > -800.0) { xs += x; x -= 0.0371 }
        for (i in 0 until 4000) xs += -(i * i).toDouble() / 997.0
        xs += listOf(0.0, -0.0, 1.0, -1.0, 2.0, 0.5, -745.0, -745.1332191019411, 709.78, 1e-300, -1e-10, 20.0)
        val b = ByteBuffer.allocate(xs.size * 8 * 4).order(ByteOrder.LITTLE_ENDIAN)
        for (v in xs) {
            b.putLong(v.toRawBits()); b.putLong(kotlin.math.exp(v).toRawBits())
            b.putLong(StrictMath.exp(v).toRawBits())
            b.putLong(if (v > 0) kotlin.math.ln(v).toRawBits() else kotlin.math.ln(-v + 1e-3).toRawBits())
        }
        File(dir, "exp_ln.bin").writeBytes(b.array())
    }

    private class Lib(val dir: File, val out: File) {
        val library: List<TrackDescriptor> = File(dir, "library.jsonl").readLines(Charsets.UTF_8).filter(String::isNotBlank).map(::descriptor)
        lateinit var engine: SimilarityEngine

        suspend fun export() {
            out.mkdirs()
            engine = buildEngine()
            val ids = library.map { it.id }
            val rows = checkNotNull(engine.libraryMixRows(ids))
            val n = rows.trackIds.size
            val dim = rows.dim
            val matrix = dumpRows("rows", rows)
            val inputVersion = "${LibraryLayout.cacheVersion}|${rows.source.name}|$dim|refresh-v2"
            File(out, "meta.txt").writeText(
                "n=$n\ndim=$dim\nsource=${rows.source.name}\nfingerprint=${rows.fingerprint}\ninputVersion=$inputVersion\n",
            )

            // The production path (AppMapPage, nothing stored): LibraryLayoutRefresh.build.
            val built = checkNotNull(LibraryLayoutRefresh.build(checkNotNull(engine.libraryMixRows(ids)), emptyMap(), inputVersion))
            points("layout", built.points)
            built.snapshot?.let { File(out, "layout.state").writeBytes(encode(it)) }

            // The stored codec (IndexStore.saveLayout).
            val capture = Capture()
            capture.saveLayout(built.points, rows.fingerprint)
            File(out, "layout.store.txt").writeText(buildString {
                append(capture.version).append('\n')
                for ((id, v) in capture.entries) {
                    append(id.value.toByteArray(Charsets.UTF_8).joinToString("") { "%02x".format(it) })
                    for (f in v) append(' ').append(Integer.toHexString(f.toRawBits()))
                    append('\n')
                }
            })

            // Checkpoints.
            val source = LayoutRowSource { row, o -> System.arraycopy(matrix, row * dim, o, 0, dim) }
            val reduced = checkNotNull(SampledTsne.reduce(source, n, dim, null, LibraryLayout.COMPONENTS, 0x1A7E27, null) { true })
            floats("reduced", reduced)
            val k = reduced.size / n
            if (n <= LibraryLayout.EXACT_MAX_TRACKS) {
                floats("p", Tsne.affinities(reduced, n, k) { true })
                checkpoints { active -> Tsne.embed(reduced, n, k, 0x1A7E27, null, active) }
            } else {
                val kk = minOf(n - 1, BarnesHutTsne.NEIGHBORS)
                val nb = checkNotNull(BarnesHutTsne.nearestNeighbours(reduced, n, k, kk) { true })
                ints("nb_index", nb.index); floats("nb_distance", nb.distance)
                val p = checkNotNull(BarnesHutTsne.jointProbabilities(nb, n, kk) { true })
                ints("p_start", p.start); ints("p_column", p.column); floats("p_value", p.value)
                checkpoints { active -> BarnesHutTsne.embed(reduced, n, k, 0x1A7E27, null, active) }
            }

            // Warm start: a cold layout of A, then B (some of A removed, some added) warm from it.
            val idsA = ids.filterIndexed { i, _ -> i % 13 != 5 }
            val idsB = ids.filterIndexed { i, _ -> i % 17 != 3 }
            val rowsA = checkNotNull(engine.libraryMixRows(idsA))
            val rowsB = checkNotNull(engine.libraryMixRows(idsB))
            dumpRows("warm_a_rows", checkNotNull(engine.libraryMixRows(idsA)))
            dumpRows("warm_b_rows", checkNotNull(engine.libraryMixRows(idsB)))
            val a = checkNotNull(LibraryLayout.compute(rowsA))
            points("warm_a", a)
            val previous = a.associate { it.trackId to floatArrayOf(it.x, it.y) }
            points("warm_b", checkNotNull(LibraryLayout.compute(rowsB, previous)))

            // Refresh (Barnes-Hut sizes): C built, then D (C's last 30 back, every 100th from 7 removed) refreshed.
            if (LibraryLayoutRefresh.refreshable(n)) {
                val idsC = ids.dropLast(30)
                val idsD = ids.filterIndexed { i, _ -> i % 100 != 7 }
                dumpRows("refresh_c_rows", checkNotNull(engine.libraryMixRows(idsC)))
                dumpRows("refresh_d_rows", checkNotNull(engine.libraryMixRows(idsD)))
                val c = checkNotNull(LibraryLayoutRefresh.build(checkNotNull(engine.libraryMixRows(idsC)), emptyMap(), inputVersion))
                points("refresh_c", c.points)
                val cState = encode(checkNotNull(c.snapshot))
                File(out, "refresh_c.state").writeBytes(cState)
                val state = checkNotNull(MapRefreshStateCodec.read(ArrayMapRefreshBytes(cState)))
                val prev = c.points.associate { it.trackId to floatArrayOf(it.x, it.y) }
                val d = LibraryLayoutRefresh.refresh(checkNotNull(engine.libraryMixRows(idsD)), prev, state, inputVersion)
                if (d == null) {
                    File(out, "refresh_d.txt").writeText("null\n")
                } else {
                    File(out, "refresh_d.txt").writeText("refreshed=${d.refreshed}\nchanged=${d.changedSinceFull}\nstale=${d.stale}\n")
                    points("refresh_d", d.points)
                    d.snapshot?.let { File(out, "refresh_d.state").writeBytes(encode(it)) }
                }
            }
        }

        fun checkpoints(embed: (() -> Boolean) -> FloatArray) {
            var polls = 0
            embed { polls++; true }
            val before = polls - Tsne.ITERATIONS
            File(out, "polls.txt").writeText("total=$polls\nbefore=$before\n")
            for (done in intArrayOf(1, 251, Tsne.ITERATIONS)) {
                var count = 0
                floats("y$done", embed { count++ < before + done })
            }
        }

        suspend fun dumpRows(name: String, rows: LibraryVectorRows): FloatArray {
            val n = rows.trackIds.size
            val m = FloatArray(n * rows.dim)
            val row = FloatArray(rows.dim)
            for (i in 0 until n) { rows.read(i, row); System.arraycopy(row, 0, m, i * rows.dim, rows.dim) }
            floats(name, m)
            File(out, "$name.ids").writeText(rows.trackIds.joinToString("") { it.value + "\n" }, Charsets.UTF_8)
            File(out, "$name.meta").writeText("${rows.dim} ${rows.source.name} ${rows.fingerprint}\n")
            return m
        }

        fun floats(name: String, v: FloatArray) {
            val b = ByteBuffer.allocate(v.size * 4).order(ByteOrder.LITTLE_ENDIAN)
            for (x in v) b.putInt(x.toRawBits())
            File(out, "$name.f32").writeBytes(b.array())
        }

        fun ints(name: String, v: IntArray) {
            val b = ByteBuffer.allocate(v.size * 4).order(ByteOrder.LITTLE_ENDIAN)
            for (x in v) b.putInt(x)
            File(out, "$name.i32").writeBytes(b.array())
        }

        fun points(name: String, p: List<LayoutPoint>) {
            File(out, "$name.ids").writeText(p.joinToString("") { it.trackId.value + "\n" }, Charsets.UTF_8)
            floats("$name.xy", FloatArray(p.size * 2) { if (it % 2 == 0) p[it / 2].x else p[it / 2].y })
        }

        fun encode(s: MapRefreshSnapshot): ByteArray = ArrayMapRefreshSink().also { MapRefreshStateCodec.write(s, it) }.toByteArray()

        class Capture : IndexStore {
            var version: String? = null
            var entries: Map<TrackId, FloatArray> = emptyMap()
            override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? = null
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) {
                version = modelVersion; this.entries = LinkedHashMap(entries)
            }
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) = error("snapshot")
            override suspend fun clear() = Unit
        }

        fun fileStore(file: File): IndexStore = object : IndexStore {
            override suspend fun load(modelVersion: String) = loadSnapshot(modelVersion)?.entries
            override suspend fun loadSnapshot(modelVersion: String) = file.takeIf { it.isFile }?.let { readIndexSnapshotFile(it, modelVersion) }
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) = Unit
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) = Unit
            override suspend fun clear() = Unit
        }

        suspend fun buildEngine(): SimilarityEngine {
            val backend = object : EmbeddingBackend {
                override suspend fun loadModel(): Result<Unit> = Result.success(Unit)
                override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> = Result.failure(IllegalStateException("no encoder"))
                override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> = Result.failure(IllegalStateException("no head"))
                override fun close() = Unit
            }
            val app = koinApplication {
                modules(
                    smartEngineModule,
                    module {
                        single { SmartEngineConfig(embeddingDim = 960, modelLocator = "ml/mnv4_audio.onnx", modelVersion = AUDIO_MODEL_VERSION) }
                        single<EmbeddingBackend> { backend }
                        single<IndexStore> { fileStore(File(dir, "audio_index.ljix")) }
                        single<IndexStore>(smartTextIndexQualifier) { fileStore(File(dir, "text_index.ljix")) }
                        single<IndexStore>(smartEnergyQualifier) { fileStore(File(dir, "energy.ljix")) }
                    },
                )
            }
            val engine = app.koin.get<SimilarityEngine>()
            app.close()
            engine.initialize().getOrThrow()
            engine.synchronizeLibrary(library = library, pruneMissing = true)
            return engine
        }
    }
}

// ------------------------------------------------------------------ a flat JSON object reader

private fun descriptor(line: String): TrackDescriptor {
    val m = flatJson(line)
    fun s(k: String) = m[k] as String?
    fun l(k: String) = (m[k] as String?)?.toLong()
    fun i(k: String) = (m[k] as String?)?.toInt()
    @Suppress("UNCHECKED_CAST")
    return TrackDescriptor(
        id = TrackId(s("id")!!), title = s("title"), artist = s("artist"), album = s("album"), genre = s("genre"),
        durationMs = l("durationMs"), audioUri = s("audioUri"), artworkUri = s("artworkUri"), addedAtMs = l("addedAtMs"),
        folderPath = s("folderPath"), year = i("year"), energy = s("energy")?.toFloat(), sourceRevision = s("sourceRevision"),
        artists = (m["artists"] as List<String>?).orEmpty(), originalYear = i("originalYear"), sizeBytes = l("sizeBytes"),
        fileName = s("fileName"), language = s("language"), trackNumber = i("trackNumber"), discNumber = i("discNumber"),
        albumArtist = s("albumArtist"), albumArtworkUri = s("albumArtworkUri"), storageVolume = s("storageVolume"),
        modifiedAtMs = l("modifiedAtMs"), scannerAlbum = s("scannerAlbum"),
    )
}

/** Values: String (strings and numbers as text), null, List<String>. */
private fun flatJson(text: String): Map<String, Any?> {
    var at = 0
    fun ws() { while (text[at].isWhitespace()) at++ }
    fun str(): String {
        check(text[at] == '"'); at++
        val sb = StringBuilder()
        while (text[at] != '"') {
            val c = text[at++]
            if (c != '\\') { sb.append(c); continue }
            when (val e = text[at++]) {
                'n' -> sb.append('\n'); 't' -> sb.append('\t'); 'r' -> sb.append('\r'); 'b' -> sb.append('\b'); 'f' -> sb.append('\u000c')
                'u' -> { sb.append(text.substring(at, at + 4).toInt(16).toChar()); at += 4 }
                else -> sb.append(e)
            }
        }
        at++
        return sb.toString()
    }
    fun value(): Any? {
        ws()
        return when {
            text[at] == '"' -> str()
            text.startsWith("null", at) -> { at += 4; null }
            text.startsWith("true", at) -> { at += 4; "true" }
            text.startsWith("false", at) -> { at += 5; "false" }
            text[at] == '[' -> {
                at++; val list = ArrayList<String>(); ws()
                if (text[at] == ']') { at++ } else {
                    while (true) { list += value() as String; ws(); if (text[at++] == ']') break }
                }
                list
            }
            else -> { val start = at; while (text[at] != ',' && text[at] != '}') at++; text.substring(start, at).trim() }
        }
    }
    val map = LinkedHashMap<String, Any?>()
    ws(); check(text[at++] == '{'); ws()
    if (text[at] == '}') return map
    while (true) {
        ws(); val k = str(); ws(); check(text[at++] == ':'); map[k] = value(); ws()
        if (text[at++] == '}') break
    }
    return map
}
