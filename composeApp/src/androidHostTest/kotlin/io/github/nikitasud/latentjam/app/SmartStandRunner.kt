/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.SmartImpressionLog
import io.github.nikitasud.latentjam.history.SmartLogStore
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.smart.InMemoryVectorIndex
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.readAudioIndexSnapshot
import io.github.nikitasud.latentjam.smart.readIndexSnapshotFile
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlin.test.Test

/**
 * Offline product-check stand driving the shipped SMART chain with [PersonalListenerSim] and
 * library fixtures when `LJ_STAND_DIR` is set.
 */
class SmartStandRunner {
    @Test
    fun plansTheStandQueues() {
        val dirs = System.getenv("LJ_STAND_DIR")?.split(':')?.filter(String::isNotEmpty)?.map(::File) ?: return
        val outBase = File(checkNotNull(System.getenv("LJ_STAND_OUT")) { "LJ_STAND_OUT" })
        for (dir in dirs) {
            val out = (if (dirs.size > 1) File(outBase, dir.name) else outBase).also { it.mkdirs() }
            runBlocking { run(dir, out) }
        }
    }

    private suspend fun run(dir: File, out: File) {
        io.github.nikitasud.latentjam.smart.SmartTraceHook.themeSink = if (System.getenv("LJ_STAND_THEME_DUMP") == null) null else {
            val themeFile = File(out, "themes.jsonl").also { it.delete() }
            ({ line: String -> themeFile.appendText(line + "\n") })
        }
        io.github.nikitasud.latentjam.smart.SmartTraceHook.sink = if (System.getenv("LJ_STAND_TRACE") == null) null else {
            val traceFile = File(out, "trace.jsonl").also { it.delete() }
            ({ line: String -> traceFile.appendText(line + "\n") })
        }
        val ml = File(System.getenv("LJ_STAND_ML") ?: "../androidApp/src/main/assets/ml")
        fun read(name: String) = File(ml, name).takeIf { it.isFile }?.readBytes()?.let(AssetBytes::of)
        val payload = File(dir, "track_genres.txt").takeIf { it.isFile }?.readText()
        val settings = java.lang.reflect.Proxy.newProxyInstance(
            AppSettings::class.java.classLoader, arrayOf(AppSettings::class.java),
        ) { _, method, args ->
            @Suppress("UNCHECKED_CAST")
            when (method.name) {
                "readTrackGenresPayload" -> payload
                "readTrackGenreLines" -> payload?.let { (args[0] as (Sequence<String>) -> Any?)(it.lineSequence()) }
                "getAlbumFolders" -> kotlinx.coroutines.flow.MutableStateFlow(emptySet<String>())
                else -> error("stand: unexpected settings call ${method.name}")
            }
        } as AppSettings
        val library = GenreEnrichment(settings) { null }.apply(File(dir, "library.tsv").readLines().filter(String::isNotEmpty).map(::track))
        val byId = library.associateBy { it.id }
        val seedFile = System.getenv("LJ_STAND_SEEDS_DIR")?.let { File(it, dir.name + ".tsv") } ?: File(dir, "seeds.tsv")
        val seeds = seedFile.readLines().map(String::trim).filter(String::isNotEmpty).mapNotNull { byId[TrackId(it)] }
            .let { all -> System.getenv("LJ_STAND_SEEDS")?.toInt()?.let(all::take) ?: all }
        val files = File(dir, "files")

        val vectors = checkNotNull(readAudioIndexSnapshot(files, "smart_index", AUDIO_MODEL_VERSION)) { "smart_index" }
        val energies = readIndexSnapshotFile(versioned(files, "smart_energy", "semantic-energy-v1-$AUDIO_MODEL_VERSION"), "semantic-energy-v1-$AUDIO_MODEL_VERSION")
            ?.entries?.mapValues { it.value[0].toDouble() }.orEmpty()
        val texts = readIndexSnapshotFile(File(files, "smart_text_index.bin"), "student-s256x3m-emb4-int8-trusted-v1")?.entries.orEmpty()
        println("SMART stand: ${texts.size} text vectors")
        val knowledge = ArtistKnowledge(
            MusicEntityResolver { read("music_entities_250k.bin") },
            loadAdapter = { File(ml, "artist_adapter.bin").takeIf { it.isFile }?.readBytes() },
        ) { read("artist_knowledge.bin") }
        if (System.getenv("LJ_STAND_PERSONAL_SIM") == "1") {
            val engine = chainEngine(dir, files, knowledge, library)
            val lines = PersonalListenerSim(engine, library, seeds).runAll(out)
            lines.forEach { println("PERSONAL SIM ${dir.name} $it") }
            return
        }

        val historyLines = File(files, "listening_history.log").readLines().filter(String::isNotEmpty)
        val history = DefaultListeningHistory(object : HistoryStore {
            override suspend fun append(line: String) = Unit
            override suspend fun readAll(): List<String> = historyLines
            override suspend fun clear() = Unit
        })
        val lastListen = history.recentEvents(1).firstOrNull()?.startedAtMs ?: 0L
        val favourites = File(files, "favorites.txt").takeIf { it.isFile }?.readLines()
            ?.map(String::trim)?.filter(String::isNotEmpty)?.associate { TrackId(it) to null as Long? }.orEmpty()
        val playlistLines = File(files, "playlists.txt").takeIf { it.isFile && System.getenv("LJ_STAND_PLAYLISTS") != "0" }?.readLines().orEmpty()
        val standPlaylists = DefaultPlaylists(object : PlaylistStore {
            override suspend fun read(): List<String> = playlistLines
            override suspend fun write(lines: List<String>) = Unit
        }).all()
        val personalPlaylists = standPlaylists.smartPersonalPlaylists()
        val chainEngine = chainEngine(dir, files, knowledge, library)
        val marks = System.getenv("LJ_STAND_MARKS")?.let { name ->
            File(dir, name).takeIf { it.exists() }?.readLines()?.mapNotNull { l -> l.split('\t').takeIf { it.size >= 2 } }
                ?.groupBy({ it[0] }, { TrackId(it[1]) })?.values?.map { it.toSet() }
        }.orEmpty()
        val queues = StringBuilder()
        var stagedHops = 0
        var nonZeroHops = 0
        var changedHops = 0
        io.github.nikitasud.latentjam.smart.personal.PersonalDiagnostics.hop = { _, _, adds -> if (adds.values.any { it != 0f }) nonZeroHops++ }
        io.github.nikitasud.latentjam.smart.personal.PersonalDiagnostics.sink = { _, changed -> stagedHops++; if (changed) changedHops++ }
        for (seed in seeds) {
            for (full in listOf(false, true)) {
                val session = System.getenv("LJ_STAND_SESSION") == "1"
                var now = if (session) lastListen + SESSION_CLOCK_MS else System.getenv("LJ_STAND_NOW")?.toLong() ?: (lastListen + 60_000)
                val seedHistory = if (!session) history else DefaultListeningHistory(object : HistoryStore {
                    override suspend fun append(line: String) = Unit
                    override suspend fun readAll(): List<String> = historyLines
                    override suspend fun clear() = Unit
                })
                val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
                val plans = HashMap<TrackId, Pair<String, String>>()
                var queueModel = ""
                val recorder = SmartLogRecorder(SmartImpressionLog(MemoryLog()), scope, clock = { now })
                val log = object : SmartPlanLog by recorder {
                    override suspend fun planned(queue: String, plan: Int, rankOffset: Int, model: String, rows: List<SmartPlanRow>) {
                        if (plan == 0) queueModel = model
                        for (r in rows) plans[r.trackId] = r.source to "$plan"
                        recorder.planned(queue, plan, rankOffset, model, rows)
                    }
                }
                val chainFull = System.getenv("LJ_STAND_CHAIN_FULL") == "1"
                if (full && !chainFull) continue
                val chooser = EngineNextTrackChooser(
                    engine = chainEngine, history = seedHistory, library = { library },
                    learnFromHabits = { full && chainFull },
                    smartLog = log,
                    favourites = { favourites }, useFavourites = { true }, clock = { now },
                    personalPlaylists = { personalPlaylists },
                    companionGroups = { marks },
                    personalModel = if (System.getenv("LJ_STAND_PERSONAL") == "0") null else {
                        val cache = PersonalModelCache(seedHistory, chainEngine::artistKeysOf, clock = { now })
                        ({ lib: List<TrackDescriptor> -> cache.model(lib) })
                    },
                )
                suspend fun played(track: TrackDescriptor, at: Long, start: io.github.nikitasud.latentjam.history.ListenStart): Long {
                    val heard = track.durationMs ?: 180_000L
                    seedHistory.record(
                        io.github.nikitasud.latentjam.history.ListenEvent(
                            track.id, at, heard, track.durationMs, completed = true, skipped = false, listenedMs = heard,
                            origin = io.github.nikitasud.latentjam.history.ListenOrigin(start),
                        ),
                    )
                    return at + heard + SESSION_STEP_MS
                }
                for (press in 0 until (System.getenv("LJ_STAND_PRESSES")?.toInt() ?: PRESSES)) {
                    if (session) played(seed, now - (seed.durationMs ?: 180_000L) - SESSION_STEP_MS, io.github.nikitasud.latentjam.history.ListenStart.USER_PICK)
                    val queue = mutableListOf(seed)
                    val picks = ArrayList<String>()
                    repeat(HOPS) {
                        val queued = queue.mapTo(HashSet()) { it.id }
                        val choice = chooser.choose(
                            queue.last(), queue.dropLast(1).takeLast(10).map { it.id }, library.filter { it.id !in queued },
                        ) ?: return@repeat
                        queue += choice.track
                        val (source, plan) = plans[choice.track.id] ?: ("?" to "?")
                        picks += "{\"id\":${q(choice.track.id.value)},\"pos\":${choice.planPosition ?: 0},\"source\":${q(source)},\"plan\":$plan}"
                    }
                    if (session) {
                        var at = now
                        for (track in queue.drop(1).take(SESSION_PLAYED)) at = played(track, at, io.github.nikitasud.latentjam.history.ListenStart.AUTO_ADVANCE)
                        now = maxOf(now + PRESS_GAP_MS, at + SESSION_AFTER_MS) - PRESS_GAP_MS
                    }
                    queues.append("{\"seed\":${q(seed.id.value)},\"mode\":\"${if (full) "FULL" else "CORE"}\",\"press\":$press,")
                        .append("\"model\":${q(queueModel)},\"picks\":[").append(picks.joinToString(",")).append("]}\n")
                    now += PRESS_GAP_MS
                }
                scope.cancel()
            }
        }
        File(out, "queues.jsonl").writeText(queues.toString())
        io.github.nikitasud.latentjam.smart.personal.PersonalDiagnostics.hop = null
        io.github.nikitasud.latentjam.smart.personal.PersonalDiagnostics.sink = null
        File(out, "personal.txt").writeText("staged hops $stagedHops, with a personal addition $nonZeroHops, changed $changedHops\n" +
            "habit pairs (>= 2 own sessions): " + PersonalModelCache(history, chainEngine::artistKeysOf, clock = { lastListen + 60_000 }).model(library)?.habitPairs() + "\n")
        File(out, "build.txt").writeText(
            "model chain\nencoder $AUDIO_MODEL_VERSION\nlibrary ${library.size}\nvectors ${vectors.entries.size}\nenergies ${energies.size}\nseeds ${seeds.size}\n",
        )
        println("stand: ${seeds.size} seeds -> $out")
    }

    private suspend fun chainEngine(
        dir: File, files: File, knowledge: ArtistKnowledge, library: List<TrackDescriptor>,
    ): io.github.nikitasud.latentjam.smart.SimilarityEngine {
        val keepShort = System.getenv("LJ_STAND_KEEP_SHORT") == "1"
        val shortIds = library.filter { (it.durationMs ?: 0L) <= 10_000L }.mapTo(HashSet()) { it.id }
        fun store(name: String) = object : io.github.nikitasud.latentjam.smart.IndexStore {
            override suspend fun load(modelVersion: String) = loadSnapshot(modelVersion)?.entries
            override suspend fun loadSnapshot(modelVersion: String) = readIndexSnapshotFile(File(files, name), modelVersion)?.let { s ->
                if (!keepShort) s else s.copy(identities = s.identities.mapValues { (id, identity) ->
                    if (id in shortIds && identity.startsWith("audio-v1|")) "audio-v1-repeat|" + identity.removePrefix("audio-v1|") else identity
                })
            }
            override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) = Unit
            override suspend fun saveSnapshot(modelVersion: String, snapshot: io.github.nikitasud.latentjam.smart.StoredIndexSnapshot) = Unit
            override suspend fun clear() = Unit
        }
        val semantics = File(dir, "semantics.tsv").readLines().filter(String::isNotEmpty).associate { l ->
            val f = l.split('\t')
            f[0] to FloatArray(f.size - 1) { f[it + 1].toFloat() }
        }
        val vectors = checkNotNull(readAudioIndexSnapshot(files, "smart_index", AUDIO_MODEL_VERSION))
        val byVector = HashMap<List<Int>, String>()
        val probe = InMemoryVectorIndex(vectors.entries.values.first().size)
        for ((id, v) in vectors.entries) { probe.adopt(id, v.copyOf()); byVector[probe.vector(id)!!.map { it.toRawBits() }] = id.value }
        val backend = object : io.github.nikitasud.latentjam.smart.EmbeddingBackend {
            override suspend fun loadModel(): Result<Unit> = Result.success(Unit)
            override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> = Result.failure(IllegalStateException("stand: no encoder"))
            override suspend fun classify(embeddings: List<FloatArray>): Result<List<FloatArray>> = runCatching {
                embeddings.map { e -> checkNotNull(semantics[byVector[e.map { it.toRawBits() }]]) { "stand: no semantics for a vector" } }
            }
            override fun close() = Unit
        }
        val config = io.github.nikitasud.latentjam.smart.SmartEngineConfig(
            embeddingDim = 960, modelLocator = "ml/mnv4_audio.onnx", modelVersion = AUDIO_MODEL_VERSION, typicalityWeight = 0f,
            continueAfterExhaustion = true, judgedScoring = true,
            artistRunPenalty = ARTIST_VARIETY_PENALTIES[System.getenv("LJ_STAND_ARTIST_VARIETY")?.toInt() ?: DEFAULT_ARTIST_VARIETY],
            queueClassPenalty = System.getenv("LJ_STAND_CLASS")?.toFloat() ?: SMART_QUEUE_CLASS_PENALTY,
            judgedCorrection = if (System.getenv("LJ_STAND_JUDGED") != null) true else if (System.getenv("LJ_STAND_NO_JUDGED") != null) false else SMART_JUDGED_CORRECTION,
            correctionWeights = System.getenv("LJ_STAND_CORRECTION")?.split(',')?.map { it.trim().toFloat() },
            artistSets = System.getenv("LJ_STAND_ARTIST_SETS")?.let { it == "1" } ?: SMART_ARTIST_SETS,
            themeWeights = System.getenv("LJ_STAND_THEME").let { env ->
                if (env == null) SMART_THEME_WEIGHTS else if (env == "off") null else env.split(',').map { it.trim().toFloat() }
            },
            themeSlots = System.getenv("LJ_STAND_THEME_SLOTS")?.toInt() ?: SMART_THEME_SLOTS,
            themeBonus = System.getenv("LJ_STAND_THEME_BONUS")?.toFloat() ?: SMART_THEME_BONUS,
            engineB = System.getenv("LJ_STAND_ENGINE_B") == "1",
            textPoolChannel = System.getenv("LJ_STAND_TEXT_POOL") == "1",
            sessionSteering = System.getenv("LJ_STAND_SESSION_STEERING")?.toFloat() ?: 0f,
            sequencerEnergyWeight = System.getenv("LJ_STAND_SEQ_ENERGY")?.toFloat() ?: 0f,
            sequencerGenreWeight = System.getenv("LJ_STAND_SEQ_GENRE")?.toFloat() ?: 0f,
            moodClashWeight = System.getenv("LJ_STAND_MOOD_CLASH")?.toFloat() ?: 0f,
        )
        val engine = io.github.nikitasud.latentjam.smart.createHostSimilarityEngine(
            config, backend, store(versioned(files, "smart_index", AUDIO_MODEL_VERSION).name), store("smart_text_index.bin"),
            store(versioned(files, "smart_energy", "semantic-energy-v1-$AUDIO_MODEL_VERSION").name), knowledge,
            half = System.getenv("LJ_STAND_FP32") != "1",
            semanticText = System.getenv("LJ_STAND_ENGINE_B_TEXT")?.takeIf { config.engineB && it.isNotBlank() }?.let { rawPath ->
                val f = File(rawPath).let { if (it.isDirectory) File(it, dir.name + ".bin") else it }
                readIndexSnapshotFile(f, "student-s256x3m-emb4-int8-trusted-v1")?.entries
            },
        )
        engine.initialize().getOrThrow()
        engine.synchronizeLibrary(library = library, pruneMissing = false)
        if (System.getenv("LJ_STAND_SEMANTICS") == "1") engine.libraryMixFeatures(library.map { it.id }, loadMissingSemantics = true)
        return engine
    }

    private fun q(s: String?) = if (s == null) "null" else buildString {
        append('"')
        for (c in s) when (c) {
            '"' -> append("\\\""); '\\' -> append("\\\\"); '\n' -> append("\\n"); '\t' -> append("\\t")
            else -> if (c.code < 0x20) append("\\u%04x".format(c.code)) else append(c)
        }
        append('"')
    }

    private fun versioned(files: File, base: String, version: String): File =
        File(files, io.github.nikitasud.latentjam.smart.VersionedIndexStore.fileNameFor(base, version)).takeIf { it.isFile } ?: File(files, "$base.bin")

    private fun track(line: String): TrackDescriptor {
        val f = line.split('\t').map { it.ifEmpty { null } }
        return TrackDescriptor(
            id = TrackId(f[0]!!), title = f[1], artist = f[2], album = f[3], albumArtist = f[4], genre = f[5],
            durationMs = f[6]?.toLongOrNull(), year = f[7]?.toIntOrNull(), sizeBytes = f[8]?.toLongOrNull(),
            folderPath = f[9], fileName = f[10], storageVolume = f[11], sourceRevision = f.getOrNull(12),
            audioUri = "content://media/external/audio/media/${f[0]}",
        )
    }

    private class MemoryLog : SmartLogStore {
        private val text = StringBuilder()
        override suspend fun append(text: String) { this.text.append(text) }
        override suspend fun size(): Long = text.length.toLong()
        override suspend fun keepTail(maxBytes: Long) = Unit
        override suspend fun forEachLine(line: (String) -> Unit) = text.lines().filter(String::isNotEmpty).forEach(line)
        override suspend fun clear() { text.clear() }
    }

    private companion object {
        const val HOPS = 40
        const val PRESSES = 3
        const val PRESS_GAP_MS = 10L * 60_000
        const val SESSION_CLOCK_MS: Long = 20L * 60L * 1_000L
        const val SESSION_PLAYED: Int = 3
        const val SESSION_STEP_MS: Long = 5_000L
        const val SESSION_AFTER_MS: Long = 60_000L
    }
}
