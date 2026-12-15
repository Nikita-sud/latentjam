/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.EmbeddingBackend
import io.github.nikitasud.latentjam.smart.HalfRowStore
import io.github.nikitasud.latentjam.smart.InMemoryVectorIndex
import io.github.nikitasud.latentjam.smart.IndexStore
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.SmartEngineConfig
import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.SmartTraceHook
import io.github.nikitasud.latentjam.smart.StoredIndexSnapshot
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.VectorIndex
import io.github.nikitasud.latentjam.smart.di.smartEnergyQualifier
import io.github.nikitasud.latentjam.smart.di.smartEngineBTextQualifier
import io.github.nikitasud.latentjam.smart.di.smartEngineModule
import io.github.nikitasud.latentjam.smart.di.smartTextIndexQualifier
import io.github.nikitasud.latentjam.smart.personal.PersonalInputs
import io.github.nikitasud.latentjam.smart.readIndexSnapshotFile
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.File
import java.io.OutputStream
import java.io.PrintStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import java.util.TimeZone
import kotlinx.coroutines.runBlocking
import org.koin.dsl.koinApplication
import org.koin.dsl.module
import kotlin.test.Test

/**
 * Golden data for a port of the SMART queue engine: drives the production engine (the Koin [smartEngineModule] with
 * the app's own SmartEngineConfig values) and the production [EngineNextTrackChooser] over the synthetic stand
 * libraries, and writes every input the engine saw and every queue it returned as line-delimited JSON.
 *
 * Runs only when LJ_GOLDEN_DIR names the golden folder (its README describes the layout). LJ_GOLDEN_STAGE:
 * - `strings`: records the metadata strings the engine asks its text encoder for (inputs/<lib>/text/strings.txt);
 * - `golden` (default): builds the text indexes from text/vectors.f32 (desktop run of the shipped text encoder on
 *   those strings), then plays every scenario into LJ_GOLDEN_OUT (default <dir>/out).
 * LJ_GOLDEN_TRACE: `first` (default; per-candidate traces of each engine's first seed), `all` or `none`.
 */
class SmartGoldenExport {
    @Test
    fun exportsSmartGolden() {
        val dir = System.getenv("LJ_GOLDEN_DIR")?.let(::File) ?: return
        val savedZone = TimeZone.getDefault()
        val savedOut = System.out
        TimeZone.setDefault(TimeZone.getTimeZone(TIME_ZONE))
        try {
            runBlocking {
                when (System.getenv("LJ_GOLDEN_STAGE") ?: "golden") {
                    "strings" -> Exporter(dir).strings()
                    "golden" -> Exporter(dir).golden(File(System.getenv("LJ_GOLDEN_OUT") ?: File(dir, "out").path))
                    else -> error("LJ_GOLDEN_STAGE")
                }
            }
        } finally {
            System.setOut(savedOut)
            TimeZone.setDefault(savedZone)
            SmartTraceHook.sink = null
        }
    }

    private class Lib(val name: String, val dir: File, val library: List<TrackDescriptor>, val seeds: List<TrackDescriptor>, val seedsFull: List<TrackDescriptor>)

    private class Exporter(val root: File) {
        val inputs = File(root, "inputs")
        val ml = File(System.getenv("LJ_GOLDEN_ML") ?: "../androidApp/src/main/assets/ml")
        val packBytes = HashMap<String, ByteArray>()
        fun asset(name: String): ByteArray? = File(ml, name).takeIf { it.isFile }?.let { f -> packBytes.getOrPut(name) { f.readBytes() } }

        /** One ArtistKnowledge per engine, as one per app process: its caches never cross engines. */
        fun knowledge() = ArtistKnowledge(
            MusicEntityResolver { asset("music_entities_250k.bin")?.let(AssetBytes::of) },
            loadAdapter = { asset("artist_adapter.bin") },
        ) { asset("artist_knowledge.bin")?.let(AssetBytes::of) }

        val settings = java.lang.reflect.Proxy.newProxyInstance(
            AppSettings::class.java.classLoader, arrayOf(AppSettings::class.java),
        ) { _, method, _ ->
            when (method.name) {
                "readTrackGenresPayload" -> null
                "readTrackGenreLines" -> null
                "getAlbumFolders" -> kotlinx.coroutines.flow.MutableStateFlow(emptySet<String>())
                else -> error("golden: unexpected settings call ${method.name}")
            }
        } as AppSettings

        suspend fun lib(name: String): Lib {
            val d = File(inputs, name)
            val library = GenreEnrichment(settings) { null }.apply(File(d, "library.tsv").readLines().filter(String::isNotEmpty).map(::track))
            val byId = library.associateBy { it.id }
            fun seeds(file: String) = File(d, file).takeIf { it.isFile }?.readLines()?.map(String::trim)?.filter(String::isNotEmpty)
                ?.map { checkNotNull(byId[TrackId(it)]) { "seed $it not in $name" } }.orEmpty()
            return Lib(name, d, library, seeds("seeds.tsv"), seeds("seeds_full.tsv"))
        }

        fun baseLibs(): List<String> = inputs.listFiles().orEmpty().filter { it.isDirectory && Regex("L\\d\\d_[a-z-]+").matches(it.name) }.map { it.name }.sorted()

        // ---------------------------------------------------------------- stage 1: the strings the engine encodes

        suspend fun strings() {
            for (name in baseLibs()) {
                val lib = lib(name)
                val asked = LinkedHashSet<String>()
                val encoder = object : TextEncoder {
                    override suspend fun load() = Result.success(Unit)
                    override fun encode(metadata: String): FloatArray? { asked += metadata; return null }
                    override fun close() = Unit
                }
                val built = buildEngine(lib, audio = File(lib.dir, AUDIO_FILE), text = null, semText = null, level = DEFAULT_ARTIST_VARIETY, encoder = encoder)
                built.engine.ensureMetadataVectors(lib.library)
                for (s in asked) check('\n' !in s && '\r' !in s) { "a metadata string holds a line break" }
                File(lib.dir, "text").mkdirs()
                File(lib.dir, "text/strings.txt").writeText(asked.joinToString("") { it + "\n" }, Charsets.UTF_8)
                println("golden strings: $name ${lib.library.size} tracks, ${asked.size} strings")
            }
        }

        // ---------------------------------------------------------------- engine construction (production wiring)

        class Built(val engine: SimilarityEngine, val real: Any, val encoderMisses: () -> Int)

        fun prodConfig(level: Int) = SmartEngineConfig(
            // Every value as AppGraph's SmartEngineConfig binding sets it, from the same constants.
            embeddingDim = 960,
            modelLocator = "ml/mnv4_audio.onnx",
            modelVersion = AUDIO_MODEL_VERSION,
            typicalityWeight = 0f,
            continueAfterExhaustion = true,
            judgedScoring = true,
            artistRunPenalty = ARTIST_VARIETY_PENALTIES[sanitizeArtistVariety(level)],
            queueClassPenalty = SMART_QUEUE_CLASS_PENALTY,
            artistSets = SMART_ARTIST_SETS,
            backgroundHub = true,
            themeWeights = SMART_THEME_WEIGHTS,
            themeSlots = SMART_THEME_SLOTS,
            themeBonus = SMART_THEME_BONUS,
            judgedCorrection = SMART_JUDGED_CORRECTION,
            engineB = true,
        )

        fun fileStore(file: File?): IndexStore = object : IndexStore {
            override suspend fun load(modelVersion: String) = loadSnapshot(modelVersion)?.entries
            override suspend fun loadSnapshot(modelVersion: String) = file?.takeIf { it.isFile }?.let { readIndexSnapshotFile(it, modelVersion) }
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) = Unit
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) = Unit
            override suspend fun clear() = Unit
        }

        class CaptureStore : IndexStore {
            var version: String? = null
            var snapshot: StoredIndexSnapshot? = null
            override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? = null
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) = error("golden: plain save")
            override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
                version = modelVersion
                // The engine may pass live arrays: copy now.
                val entries = LinkedHashMap<TrackId, FloatArray>()
                for ((id, v) in snapshot.entries) entries[id] = v.copyOf()
                this.snapshot = StoredIndexSnapshot(entries, LinkedHashMap(snapshot.identities), LinkedHashMap(snapshot.failedIdentities))
            }
            override suspend fun clear() = Unit
        }

        var classifyCalls = 0
        var embedCalls = 0
        /** Seed embeds asked in the metadata scenarios (an unanalysed queue tail); everywhere else there must be none. */
        var metaEmbedCalls = 0

        suspend fun buildEngine(
            lib: Lib, audio: File, text: Any?, semText: Any?, level: Int, encoder: TextEncoder?,
            library: List<TrackDescriptor> = lib.library,
        ): Built {
            val backend = object : EmbeddingBackend {
                override suspend fun loadModel(): Result<Unit> = Result.success(Unit)
                override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> {
                    embedCalls++
                    if (currentScenario.startsWith("metadata/")) metaEmbedCalls++
                    return Result.failure(IllegalStateException("golden: no audio encoder"))
                }
                override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> {
                    classifyCalls++
                    return Result.failure(IllegalStateException("golden: no semantic head"))
                }
                override fun close() = Unit
            }
            fun storeOf(spec: Any?): IndexStore = when (spec) {
                null -> io.github.nikitasud.latentjam.smart.NoopIndexStore()
                is IndexStore -> spec
                is File -> fileStore(spec)
                else -> error("store")
            }
            val knowledge = knowledge()
            val app = koinApplication {
                modules(
                    smartEngineModule,
                    module {
                        single { prodConfig(level) }
                        single<EmbeddingBackend> { backend }
                        single<IndexStore> { fileStore(audio) }
                        single<IndexStore>(smartTextIndexQualifier) { storeOf(text) }
                        single<IndexStore>(smartEnergyQualifier) { fileStore(File(lib.dir, ENERGY_FILE)) }
                        single<IndexStore>(smartEngineBTextQualifier) { storeOf(semText) }
                        // Android keeps Engine B's rows as halves (MappedRowStore half = true); the audio rows are
                        // halves in the common binding already, the metadata rows float32 as on Android.
                        single<VectorIndex>(smartEngineBTextQualifier) { InMemoryVectorIndex(TextEncoder.TEXT_DIM, HalfRowStore(TextEncoder.TEXT_DIM)) }
                        single<ArtistKnowledge> { knowledge }
                        if (encoder != null) single<TextEncoder> { encoder }
                    },
                )
            }
            val engine = app.koin.get<SimilarityEngine>()
            // Koin keeps a single's instance in the module's factory, and smartEngineModule is one shared object:
            // closing the application drops it, so the next engine is a new one (the engine itself keeps working).
            app.close()
            engine.initialize().getOrThrow()
            engine.synchronizeLibrary(library = library, pruneMissing = true)
            return Built(engine, engine, { 0 })
        }

        // ---------------------------------------------------------------- stage 2: the golden run

        lateinit var out: File
        lateinit var calls: StringBuilder
        lateinit var queues: StringBuilder
        lateinit var traces: StringBuilder
        lateinit var scenarios: StringBuilder
        var traceMode = "first"
        var currentScenario = ""
        var currentEngine = ""
        var seq = 0
        var tracing = false
        var engineCount = 0
        val misses = LinkedHashMap<String, Int>()

        fun lookupEncoder(lib: Lib): TextEncoder {
            val strings = File(lib.dir, "text/strings.txt").readLines(Charsets.UTF_8)
            val bytes = File(lib.dir, "text/vectors.f32").readBytes()
            check(bytes.size == strings.size * TextEncoder.TEXT_DIM * 4) { "vectors.f32 does not match strings.txt in ${lib.name}" }
            val buf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
            val map = HashMap<String, FloatArray>(strings.size * 2)
            for (s in strings) map[s] = FloatArray(TextEncoder.TEXT_DIM) { buf.float }
            return object : TextEncoder {
                override suspend fun load() = Result.success(Unit)
                override fun encode(metadata: String): FloatArray? =
                    map[metadata]?.copyOf() ?: run { misses[lib.name] = (misses[lib.name] ?: 0) + 1; null }
                override fun close() = Unit
            }
        }

        /** The text and Engine B indexes as the engine writes them after encoding the whole library (inputs/<lib>). */
        suspend fun buildTextIndexes(lib: Lib) {
            val text = CaptureStore()
            val sem = CaptureStore()
            val built = buildEngine(lib, File(lib.dir, AUDIO_FILE), text, sem, DEFAULT_ARTIST_VARIETY, lookupEncoder(lib))
            built.engine.ensureMetadataVectors(lib.library)
            writeLjix(File(lib.dir, TEXT_FILE), checkNotNull(text.version), checkNotNull(text.snapshot) { "no text snapshot" })
            writeLjix(File(lib.dir, SEMTEXT_FILE), checkNotNull(sem.version), checkNotNull(sem.snapshot) { "no Engine B snapshot" })
            println("golden text: ${lib.name} text ${text.snapshot!!.entries.size} engineB ${sem.snapshot!!.entries.size}")
        }

        fun writeLjix(file: File, version: String, s: StoredIndexSnapshot) {
            val dim = s.entries.values.firstOrNull()?.size ?: 0
            DataOutputStream(file.outputStream().buffered()).use { o ->
                fun sized(v: String?) { if (v == null) o.writeInt(-1) else v.toByteArray(Charsets.UTF_8).let { o.writeInt(it.size); o.write(it) } }
                o.writeInt(0x4C4A4958); o.writeInt(3); sized(version); o.writeInt(dim); o.writeInt(s.entries.size)
                for ((id, v) in s.entries) { sized(id.value); for (x in v) o.writeFloat(x); sized(s.identities[id]) }
                o.writeInt(s.failedIdentities.size)
                for ((id, i) in s.failedIdentities) { sized(id.value); sized(i) }
            }
        }

        /** L10 under the audio-corpus gate: 48 of its 570 audio rows (the seeds among them), the rest unanalysed. */
        suspend fun buildMetaVariant(base: Lib) {
            val d = File(inputs, META_LIB).also { it.mkdirs() }
            val full = checkNotNull(readIndexSnapshotFile(File(base.dir, AUDIO_FILE), AUDIO_MODEL_VERSION))
            val keep = LinkedHashSet<TrackId>()
            base.seeds.take(META_SEEDS).forEach { keep += it.id }
            for (id in full.entries.keys) { if (keep.size >= META_AUDIO_ROWS) break; keep += id }
            val entries = LinkedHashMap<TrackId, FloatArray>()
            for ((id, v) in full.entries) if (id in keep) entries[id] = v
            writeLjix(File(d, AUDIO_FILE), AUDIO_MODEL_VERSION, StoredIndexSnapshot(entries, full.identities.filterKeys { it in keep }))
        }

        fun history(lines: List<String>): ListeningHistory = DefaultListeningHistory(object : HistoryStore {
            override suspend fun append(line: String) = Unit
            override suspend fun readAll(): List<String> = lines
            override suspend fun clear() = Unit
        })

        suspend fun golden(outDir: File) {
            out = outDir.also { it.deleteRecursively(); it.mkdirs() }
            traceMode = System.getenv("LJ_GOLDEN_TRACE") ?: "first"
            calls = StringBuilder(); queues = StringBuilder(); traces = StringBuilder(); scenarios = StringBuilder()
            val libsByName = LinkedHashMap<String, Lib>()
            for (name in baseLibs()) libsByName[name] = lib(name)
            for (lib in libsByName.values) buildTextIndexes(lib)
            val l10 = libsByName.values.first { it.name.startsWith("L10") }
            buildMetaVariant(l10)
            for (lib in libsByName.values) writeLibraryInputs(lib)
            val captured = ByteArrayOutputStream()
            val original = System.out
            System.setOut(PrintStream(object : OutputStream() {
                override fun write(b: Int) { original.write(b); captured.write(b) }
                override fun write(b: ByteArray, off: Int, len: Int) { original.write(b, off, len); captured.write(b, off, len) }
                override fun flush() = original.flush()
            }, true, "UTF-8"))
            this.captured = captured
            SmartTraceHook.sink = { line -> if (tracing) traces.append("{\"scenario\":").append(q(currentScenario)).append(",\"engine\":").append(q(currentEngine)).append(",\"seq\":").append(seq).append(",\"trace\":").append(line).append("}\n") }

            fun pick(prefix: String) = libsByName.values.first { it.name.startsWith(prefix) }
            val topupLibs = listOf("L03", "L05", "L08", "L10").map(::pick)

            // 1. Planned starts, empty history, every library.
            for (lib in libsByName.values) {
                startScenario("start/empty/${lib.name}", lib, variant = Variant.EMPTY, seeds = lib.seeds, lengths = START_LENGTHS)
            }
            // 2. Planned starts with a real history.
            for (lib in topupLibs) startScenario("start/history/${lib.name}", lib, Variant.FULL, lib.seedsFull.take(5), START_LENGTHS)
            // 3. Top-ups through the chooser.
            for (lib in topupLibs) {
                topupScenario("topup/empty/${lib.name}/personal-off", lib, Variant.EMPTY, lib.seeds.take(5), personal = false, presses = 3)
                topupScenario("topup/history/${lib.name}/personal-off", lib, Variant.FULL, lib.seedsFull.take(5), personal = false, presses = 3)
                topupScenario("topup/history/${lib.name}/personal-on", lib, Variant.FULL, lib.seedsFull.take(5), personal = true, presses = 3)
            }
            // 4. Every artist-variety level.
            for (level in ARTIST_VARIETY_PENALTIES.indices) {
                for (lib in listOf(pick("L01"), pick("L10"))) {
                    startScenario("variety/$level/start/${lib.name}", lib, Variant.EMPTY, lib.seeds.take(5), listOf(20), level = level)
                }
                val l05 = pick("L05")
                topupScenario("variety/$level/topup/${l05.name}/history/personal-on", l05, Variant.FULL, l05.seedsFull.take(3), personal = true, presses = 1, level = level)
            }
            // 5. Engine B not active (no artist-free text rows yet: the state of a cold upgrade).
            for (lib in listOf(pick("L03"), pick("L10"))) {
                startScenario("engineB-off/start/${lib.name}", lib, Variant.EMPTY, lib.seeds.take(5), START_LENGTHS, engineB = false)
                topupScenario("engineB-off/topup/${lib.name}/history/personal-on", lib, Variant.FULL, lib.seedsFull.take(3), personal = true, presses = 1, engineB = false)
            }
            // 6. Under the audio-corpus gate: the metadata fallback.
            startScenario("metadata/start/$META_LIB", l10, Variant.META, l10.seeds.take(META_SEEDS), START_LENGTHS)
            topupScenario("metadata/topup/$META_LIB/empty/personal-off", l10, Variant.META, l10.seeds.take(3), personal = false, presses = 1)
            // 7. A playlist marked "keep together in SMART" (the mark is synthetic: the stand's playlists carry none).
            val l08 = pick("L08")
            startScenario("companion/start/${l08.name}/history", l08, Variant.FULL, l08.seedsFull.take(5), listOf(20), markFirstPlaylist = true)
            topupScenario("companion/topup/${l08.name}/history/personal-on", l08, Variant.FULL, l08.seedsFull.take(3), personal = true, presses = 1, markFirstPlaylist = true)

            System.setOut(original)
            File(out, "scenarios.jsonl").writeText(scenarios.toString(), Charsets.UTF_8)
            File(out, "calls.jsonl").writeText(calls.toString(), Charsets.UTF_8)
            File(out, "queues.jsonl").writeText(queues.toString(), Charsets.UTF_8)
            File(out, "traces.jsonl").writeText(traces.toString(), Charsets.UTF_8)
            File(out, "run.json").writeText(
                "{\"engines\":$engineCount,\"calls\":$seq,\"encoderMisses\":${obj(misses.mapValues { it.value.toString() })}," +
                    "\"embedCalls\":$embedCalls,\"classifyCalls\":$classifyCalls,\"traceMode\":${q(traceMode)}}\n",
                Charsets.UTF_8,
            )
            check(metaEmbedCalls == embedCalls && classifyCalls == 0) { "the engine asked for audio inference: embed $embedCalls classify $classifyCalls" }
            check(misses.isEmpty()) { "text encoder misses $misses" }
            println("golden: $engineCount engines, $seq engine calls -> $out")
        }

        lateinit var captured: ByteArrayOutputStream

        enum class Variant { EMPTY, FULL, META }

        // ---------------------------------------------------------------- inputs written once per library

        suspend fun writeLibraryInputs(lib: Lib) {
            File(lib.dir, "library.jsonl").writeText(lib.library.joinToString("") { descriptorJson(it) + "\n" }, Charsets.UTF_8)
            val hist = File(lib.dir, "full/listening_history.log")
            if (hist.isFile) {
                val history = history(hist.readLines().filter(String::isNotEmpty))
                File(lib.dir, "full/listen_events.jsonl").writeText(history.allEvents().joinToString("") { e ->
                    obj(linkedMapOf(
                        "trackId" to q(e.trackId.value), "startedAtMs" to "${e.startedAtMs}", "playedMs" to "${e.playedMs}",
                        "trackDurationMs" to "${e.trackDurationMs}", "completed" to "${e.completed}", "skipped" to "${e.skipped}",
                        "shuffleMode" to q(e.shuffleMode), "listenedMs" to "${e.listenedMs}",
                        "origin" to (e.origin?.let { o ->
                            obj(linkedMapOf(
                                "start" to q(o.start?.name), "smartPlanPosition" to "${o.smartPlanPosition}", "parentId" to q(o.parentId),
                                "pickSurface" to q(o.pickSurface?.name), "personalChanged" to "${o.personalChanged}",
                            ))
                        } ?: "null"),
                    )) + "\n"
                }, Charsets.UTF_8)
            }
        }

        fun descriptorJson(t: TrackDescriptor): String = obj(linkedMapOf(
            "id" to q(t.id.value), "title" to q(t.title), "artist" to q(t.artist), "album" to q(t.album), "genre" to q(t.genre),
            "durationMs" to "${t.durationMs}", "audioUri" to q(t.audioUri), "artworkUri" to q(t.artworkUri), "addedAtMs" to "${t.addedAtMs}",
            "folderPath" to q(t.folderPath), "year" to "${t.year}", "energy" to (t.energy?.let(::fl) ?: "null"),
            "sourceRevision" to q(t.sourceRevision), "artists" to arr(t.artists.map(::q)), "originalYear" to "${t.originalYear}",
            "sizeBytes" to "${t.sizeBytes}", "fileName" to q(t.fileName), "language" to q(t.language), "trackNumber" to "${t.trackNumber}",
            "discNumber" to "${t.discNumber}", "albumArtist" to q(t.albumArtist), "albumArtworkUri" to q(t.albumArtworkUri),
            "storageVolume" to q(t.storageVolume), "modifiedAtMs" to "${t.modifiedAtMs}", "scannerAlbum" to q(t.scannerAlbum),
            "rankingAlbum" to q(t.rankingAlbum),
        ))

        // ---------------------------------------------------------------- one scenario = one fresh engine

        class Setup(
            val built: Built, val engine: SimilarityEngine, val history: ListeningHistory, val historyBase: List<SmartHistoryEvent>,
            val historyFile: String?, val clock0: Long, val favourites: Map<TrackId, Long?>, val playlists: List<Playlist>,
            val companionGroups: List<Set<TrackId>>, val personalPlaylists: List<List<TrackId>>, val library: List<TrackDescriptor>,
        )

        suspend fun setup(
            id: String, lib: Lib, variant: Variant, level: Int, engineB: Boolean, markFirstPlaylist: Boolean, extra: Map<String, String>,
        ): Setup {
            engineCount++
            currentScenario = id
            currentEngine = "E%03d".format(engineCount)
            val audio = if (variant == Variant.META) File(inputs, "$META_LIB/$AUDIO_FILE") else File(lib.dir, AUDIO_FILE)
            val textFile = File(lib.dir, TEXT_FILE)
            val semFile = File(lib.dir, SEMTEXT_FILE).takeIf { engineB }
            val full = variant == Variant.FULL
            val historyLines = if (full) File(lib.dir, "full/listening_history.log").readLines().filter(String::isNotEmpty) else emptyList()
            val history = history(historyLines)
            val lastListen = history.recentEvents(1).firstOrNull()?.startedAtMs
            val clock0 = if (lastListen != null) lastListen + 60_000L else FIXED_NOW_MS
            val favourites = if (full) File(lib.dir, "full/favorites.txt").readLines().map(String::trim).filter(String::isNotEmpty)
                .associate { TrackId(it) to null as Long? } else emptyMap()
            val playlistLines = if (full) File(lib.dir, "full/playlists.txt").readLines() else emptyList()
            var playlists = DefaultPlaylists(object : PlaylistStore {
                override suspend fun read(): List<String> = playlistLines
                override suspend fun write(lines: List<String>) = Unit
            }).all()
            if (markFirstPlaylist) playlists = playlists.mapIndexed { i, p -> if (i == 0) p.copy(includeInSmart = true) else p }
            val companionGroups = playlists.smartCompanionMemberships()
            val personalPlaylists = playlists.smartPersonalPlaylists()
            val built = buildEngine(lib, audio, textFile, semFile, level, lookupEncoder(lib))
            // The chooser's own projection; the current track it appends is recorded per call.
            val base = smartHistoryFor(history, lib.library.first()) { clock0 }.dropLast(1)
            val historyFile = if (full) "inputs/${lib.name}/full/smart_history_events.jsonl" else null
            if (full) File(root, historyFile!!).writeText(base.joinToString("") { historyJson(it) + "\n" }, Charsets.UTF_8)
            val real = built.real
            fun field(name: String) = runCatching {
                real.javaClass.getDeclaredField(name).apply { isAccessible = true }.get(real) as VectorIndex?
            }.getOrNull()
            val config = prodConfig(level)
            scenarios.append(obj(linkedMapOf(
                "scenario" to q(id), "engine" to q(currentEngine), "library" to q(lib.name),
                "variant" to q(variant.name.lowercase()),
                "libraryFile" to q("inputs/${lib.name}/library.jsonl"),
                "libraryRows" to "${lib.library.size}",
                "files" to obj(linkedMapOf(
                    "audio" to fileRef(audio, AUDIO_MODEL_VERSION),
                    "energy" to fileRef(File(lib.dir, ENERGY_FILE), "semantic-energy-v1-$AUDIO_MODEL_VERSION"),
                    "text" to fileRef(textFile, TEXT_VERSION),
                    "engineBText" to (semFile?.let { fileRef(it, "$TEXT_VERSION-b") } ?: "null"),
                )),
                "loadedRows" to obj(linkedMapOf(
                    "audio" to "${field("index")?.size}", "text" to "${field("textIndex")?.size}",
                    "engineBText" to "${field("semTextIndex")?.size}",
                )),
                "history" to obj(linkedMapOf(
                    "log" to q(if (full) "inputs/${lib.name}/full/listening_history.log" else null),
                    "listenEvents" to q(if (full) "inputs/${lib.name}/full/listen_events.jsonl" else null),
                    "smartEvents" to q(historyFile), "smartEventCount" to "${base.size}",
                )),
                "favourites" to arr(favourites.keys.map { q(it.value) }),
                "playlists" to arr(playlists.map { p -> obj(linkedMapOf("name" to q(p.name), "includeInSmart" to "${p.includeInSmart}", "trackIds" to arr(p.trackIds.map(::q)))) }),
                "companionGroups" to groupsJson(companionGroups),
                "personalPlaylists" to arr(personalPlaylists.map { l -> arr(l.map { q(it.value) }) }),
                "clockMs" to "$clock0", "timeZone" to q(TIME_ZONE),
                "settings" to obj(linkedMapOf(
                    "artistVarietyLevel" to "$level", "artistRunPenalty" to fl(config.artistRunPenalty),
                    "engineBText" to "$engineB", "markFirstPlaylist" to "$markFirstPlaylist",
                ) + extra),
                "engineConfig" to configJson(config),
            )) + "\n")
            return Setup(built, built.engine, history, base, historyFile, clock0, favourites, playlists, companionGroups, personalPlaylists, lib.library)
        }

        fun fileRef(f: File, version: String) = obj(linkedMapOf(
            "path" to q(f.relativeTo(root).path), "version" to q(version), "bytes" to "${f.length()}", "sha256" to q(sha256(f)),
        ))

        suspend fun startScenario(
            id: String, lib: Lib, variant: Variant, seeds: List<TrackDescriptor>, lengths: List<Int>,
            level: Int = DEFAULT_ARTIST_VARIETY, engineB: Boolean = true, markFirstPlaylist: Boolean = false,
        ) {
            val s = setup(id, lib, variant, level, engineB, markFirstPlaylist, linkedMapOf("kind" to q("smartQueue"), "lengths" to arr(lengths.map { "$it" })))
            for ((i, seed) in seeds.withIndex()) {
                tracing = traceMode == "all" || (traceMode == "first" && i == 0)
                for (length in lengths) {
                    val history = smartHistoryFor(s.history, seed) { s.clock0 }
                    val ids = recordCall(s, "smartQueue", "direct", seed, s.library, length, history, s.companionGroups, null, null, s.clock0) {
                        s.engine.smartQueue(seed, s.library, length, history, s.companionGroups)
                    }
                    check(ids.size <= length)
                }
            }
            tracing = false
        }

        suspend fun topupScenario(
            id: String, lib: Lib, variant: Variant, seeds: List<TrackDescriptor>, personal: Boolean, presses: Int,
            level: Int = DEFAULT_ARTIST_VARIETY, engineB: Boolean = true, markFirstPlaylist: Boolean = false,
        ) {
            val s = setup(id, lib, variant, level, engineB, markFirstPlaylist, linkedMapOf(
                "kind" to q("chooser"), "personalLayers" to "$personal", "useFavourites" to "true", "chainLength" to "$CHAIN_LENGTH",
                "recentWindow" to "$RECENT_WINDOW", "hops" to "$HOPS", "presses" to "$presses", "pressGapMs" to "$PRESS_GAP_MS",
            ))
            var now = s.clock0
            val recorder = object : SimilarityEngine by s.engine {
                override suspend fun continueSmartQueue(
                    seed: TrackDescriptor, library: List<TrackDescriptor>, length: Int, history: List<SmartHistoryEvent>,
                    companionGroups: List<Set<TrackId>>, precedingTrackIds: List<TrackId>, personal: PersonalInputs?,
                ): List<TrackId> {
                    var changed: Set<TrackId>? = null
                    val wrapped = personal?.let { p ->
                        PersonalInputs(p.model, p.hearts, p.playlists, p.recency, { c -> changed = c; p.onPersonalChanged(c) }, p.artistTerm)
                    }
                    return recordCall(s, "continueSmartQueue", "chooser", seed, library, length, history, companionGroups, precedingTrackIds, personal, now, { changed }) {
                        s.engine.continueSmartQueue(seed, library, length, history, companionGroups, precedingTrackIds, wrapped)
                    }
                }
            }
            val chooser = EngineNextTrackChooser(
                engine = recorder, history = s.history, library = { s.library },
                companionGroups = { s.companionGroups },
                learnFromHabits = { personal },
                useFavourites = { true },
                favourites = { s.favourites },
                personalPlaylists = { s.personalPlaylists },
                personalModel = PersonalModelCache(s.history, s.engine::artistKeysOf, clock = { now }).let { cache ->
                    ({ library: List<TrackDescriptor> -> cache.model(library) })
                },
                clock = { now },
            )
            for ((i, seed) in seeds.withIndex()) {
                tracing = traceMode == "all" || (traceMode == "first" && i == 0)
                for (press in 0 until presses) {
                    val queue = mutableListOf(seed)
                    val picks = ArrayList<String>()
                    var stopped = "hops"
                    for (hop in 0 until HOPS) {
                        val queued = queue.mapTo(HashSet()) { it.id }
                        val before = seq
                        val choice = chooser.choose(queue.last(), queue.dropLast(1).takeLast(RECENT_WINDOW).map { it.id }, s.library.filter { it.id !in queued })
                        if (choice == null) { stopped = "abstained"; break }
                        queue += choice.track
                        picks += obj(linkedMapOf(
                            "id" to q(choice.track.id.value), "planPosition" to "${choice.planPosition}",
                            "plannedBy" to if (seq != before) "$seq" else "null",
                        ))
                    }
                    queues.append(obj(linkedMapOf(
                        "scenario" to q(id), "engine" to q(currentEngine), "seed" to q(seed.id.value), "press" to "$press", "clockMs" to "$now",
                        "picks" to arr(picks), "stopped" to q(stopped),
                    ))).append('\n')
                    now += PRESS_GAP_MS
                }
            }
            tracing = false
        }

        /** Runs one engine call and writes it with everything it was given and what it returned. */
        suspend fun recordCall(
            s: Setup, kind: String, via: String, seed: TrackDescriptor, library: List<TrackDescriptor>, length: Int,
            history: List<SmartHistoryEvent>, groups: List<Set<TrackId>>, preceding: List<TrackId>?, personal: PersonalInputs?,
            clock: Long, changed: () -> Set<TrackId>? = { null }, call: suspend () -> List<TrackId>,
        ): List<TrackId> {
            seq++
            // The candidates are the library in its order, less what the queue already holds: record the exclusions.
            val offered = library.mapTo(HashSet()) { it.id }
            val excluded = s.library.filter { it.id !in offered }.map { it.id }
            check(library == s.library.filter { it.id in offered }) { "candidates are not the library order" }
            check(history.dropLast(1) == s.historyBase) { "history is not the recorded projection" }
            val current = history.last()
            check(current.trackId == seed.id && current.playedFraction == 1f && current.completed && !current.skipped)
            captured.reset()
            val embedsBefore = embedCalls
            val ids = call()
            val embedAttempts = embedCalls - embedsBefore
            val printed = captured.toString(Charsets.UTF_8)
            // A seed without an audio row is embedded first; the stand has no audio encoder, so that fails and the engine
            // plans the metadata fallback without printing a queue line.
            val label = Regex("SMART: queue=([a-z-]+)").findAll(printed).lastOrNull()?.groupValues?.get(1)
                ?: if (embedAttempts > 0) "metadata-seed-unanalysed" else "none"
            val engineB = runCatching {
                s.built.real.javaClass.getDeclaredField("snapshotEngineB").apply { isAccessible = true }.getBoolean(s.built.real)
            }.getOrNull()
            calls.append(obj(linkedMapOf(
                "scenario" to q(currentScenario), "engine" to q(currentEngine), "seq" to "$seq", "kind" to q(kind), "via" to q(via),
                "seed" to q(seed.id.value), "length" to "$length",
                "library" to obj(linkedMapOf("base" to q("all"), "excluded" to arr(excluded.map { q(it.value) }), "count" to "${library.size}")),
                "history" to obj(linkedMapOf(
                    "base" to q(s.historyFile), "baseCount" to "${s.historyBase.size}",
                    "current" to obj(linkedMapOf("trackId" to q(current.trackId.value), "startedAtMs" to "${current.startedAtMs}")),
                )),
                "companionGroups" to groupsJson(groups),
                "precedingTrackIds" to (preceding?.let { p -> arr(p.map { q(it.value) }) } ?: "null"),
                "personal" to (personal?.let { p ->
                    obj(linkedMapOf(
                        "hearts" to arr(p.hearts.map { q(it.value) }), "playlists" to groupsJson(p.playlists),
                        "recency" to q(p.recency.name), "artistTerm" to "${p.artistTerm}", "modelNowMs" to "$clock",
                    ))
                } ?: "null"),
                "clockMs" to "$clock", "traced" to "$tracing", "seedEmbedAttempts" to "$embedAttempts",
                "out" to obj(linkedMapOf(
                    "ids" to arr(ids.map { q(it.value) }), "label" to q(label),
                    "engineB" to if (label.startsWith("audio")) "$engineB" else "null",
                    "personalChanged" to (changed()?.let { c -> arr(c.map { q(it.value) }) } ?: "null"),
                )),
            ))).append('\n')
            return ids
        }

        fun historyJson(e: SmartHistoryEvent) = obj(linkedMapOf(
            "trackId" to q(e.trackId.value), "startedAtMs" to "${e.startedAtMs}", "playedFraction" to fl(e.playedFraction),
            "completed" to "${e.completed}", "skipped" to "${e.skipped}",
        ))

        fun groupsJson(groups: List<Set<TrackId>>) = arr(groups.map { g -> arr(g.map { q(it.value) }) })

        fun configJson(c: SmartEngineConfig) = obj(linkedMapOf(
            "embeddingDim" to "${c.embeddingDim}", "modelLocator" to q(c.modelLocator), "modelVersion" to q(c.modelVersion),
            "typicalityWeight" to fl(c.typicalityWeight), "continueAfterExhaustion" to "${c.continueAfterExhaustion}",
            "judgedScoring" to "${c.judgedScoring}", "artistRunPenalty" to fl(c.artistRunPenalty),
            "queueClassPenalty" to fl(c.queueClassPenalty), "judgedCorrection" to "${c.judgedCorrection}",
            "correctionWeights" to (c.correctionWeights?.let { w -> arr(w.map(::fl)) } ?: "null"),
            "artistSets" to "${c.artistSets}", "themeWeights" to (c.themeWeights?.let { w -> arr(w.map(::fl)) } ?: "null"),
            "themeSlots" to "${c.themeSlots}", "themeBonus" to fl(c.themeBonus), "backgroundHub" to "${c.backgroundHub}",
            "engineB" to "${c.engineB}",
        ))

        val shaCache = HashMap<String, String>()
        fun sha256(f: File): String = shaCache.getOrPut(f.canonicalPath + ":" + f.length() + ":" + f.lastModified()) {
            MessageDigest.getInstance("SHA-256").digest(f.readBytes()).joinToString("") { "%02x".format(it) }
        }
    }

    private companion object {
        const val TIME_ZONE = "Europe/Berlin"
        /** 2026-12-15T12:00:00Z: the clock of scenarios without a history. */
        val FIXED_NOW_MS: Long = java.time.Instant.parse("2026-12-15T12:00:00Z").toEpochMilli()
        const val AUDIO_FILE = "audio_index.ljix"
        const val ENERGY_FILE = "energy.ljix"
        const val TEXT_FILE = "text_index.ljix"
        const val SEMTEXT_FILE = "engineb_text_index.ljix"
        const val TEXT_VERSION = "student-s256x3m-emb4-int8-trusted-v1"
        const val META_LIB = "L10_jazz-oldtime_meta"
        const val META_AUDIO_ROWS = 48
        const val META_SEEDS = 5
        val START_LENGTHS = listOf(10, 20, 40)
        /** EngineNextTrackChooser.CHAIN_LENGTH and PlaybackController.RECENT_WINDOW (both private there). */
        const val CHAIN_LENGTH = 12
        const val RECENT_WINDOW = 10
        const val HOPS = 40
        const val PRESS_GAP_MS = 10L * 60_000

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

        /** A float as {"v": decimal, "bits": IEEE-754 hex}. */
        fun fl(x: Float): String = "{\"v\":${if (x.isFinite()) x.toString() else q(x.toString())},\"bits\":\"0x%08x\"}".format(x.toRawBits())

        fun track(line: String): TrackDescriptor {
            val f = line.split('\t').map { it.ifEmpty { null } }
            return TrackDescriptor(
                id = TrackId(f[0]!!), title = f[1], artist = f[2], album = f[3], albumArtist = f[4], genre = f[5],
                durationMs = f[6]?.toLongOrNull(), year = f[7]?.toIntOrNull(), sizeBytes = f[8]?.toLongOrNull(),
                folderPath = f[9], fileName = f[10], storageVolume = f[11], sourceRevision = f.getOrNull(12),
                audioUri = "content://media/external/audio/media/${f[0]}",
            )
        }
    }
}
