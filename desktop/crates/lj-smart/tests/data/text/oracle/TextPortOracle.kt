/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 *
 * The oracle of the desktop text port (desktop/crates/lj-smart/tests/text_oracle.rs): runs the Kotlin text code
 * on the inputs gen_inputs.py writes and writes what it returns. Kept outside the Gradle source sets; copy it to
 * core/smart/src/androidHostTest/kotlin/io/github/nikitasud/latentjam/smart/ to run it, and remove it afterwards.
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.MetadataRerank
import io.github.nikitasud.latentjam.smart.chain.PredictorRuntime
import io.github.nikitasud.latentjam.smart.chain.QueueClasses
import io.github.nikitasud.latentjam.smart.chain.SmartSnapshot
import io.github.nikitasud.latentjam.smart.chain.SmartTrack
import io.github.nikitasud.latentjam.smart.chain.TrackMeta
import io.github.nikitasud.latentjam.smart.chain.songVersionKey
import io.github.nikitasud.latentjam.smart.text.ArtistAdapter
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.ArtistSets
import io.github.nikitasud.latentjam.smart.text.AssetBytes
import io.github.nikitasud.latentjam.smart.text.CreditSegments
import io.github.nikitasud.latentjam.smart.text.HtmlEntities
import io.github.nikitasud.latentjam.smart.text.KnownArtistTable
import io.github.nikitasud.latentjam.smart.text.KnownArtists
import io.github.nikitasud.latentjam.smart.text.MusicEntityResolver
import kotlinx.coroutines.Dispatchers
import java.io.File
import java.text.Normalizer
import kotlin.math.sqrt
import kotlin.random.Random
import kotlin.test.Test

class TextPortOracle {
    private val base = File(System.getenv("TEXT_ORACLE_DIR") ?: "/nonexistent")
    private val input = File(base, "in")
    private val output = File(base, "out")

    private fun esc(s: String?): String = s?.replace("\\", "\\\\")?.replace("\t", "\\t")?.replace("\n", "\\n")?.replace("\r", "\\r") ?: "\\N"

    private fun unesc(s: String): String? {
        if (s == "\\N") return null
        val b = StringBuilder()
        var i = 0
        while (i < s.length) {
            if (s[i] == '\\' && i + 1 < s.length) {
                b.append(when (s[i + 1]) { 't' -> '\t'; 'n' -> '\n'; 'r' -> '\r'; else -> s[i + 1] }); i += 2
            } else b.append(s[i++])
        }
        return b.toString()
    }

    private fun lines(name: String): List<String> = File(input, name).readText().split('\n').dropLast(1)

    private val ml = File("../../androidApp/src/main/assets/ml")
    private val knowledge by lazy {
        val entities = File(ml, "music_entities_250k.bin").readBytes()
        val pack = File(ml, "artist_knowledge.bin").readBytes()
        val adapter = File(ml, "artist_adapter.bin").readBytes()
        ArtistKnowledge(MusicEntityResolver { AssetBytes.of(entities) }, loadAdapter = { adapter }, loadPack = { AssetBytes.of(pack) })
    }

    private fun set(s: io.github.nikitasud.latentjam.smart.text.ArtistSet): String =
        s.artists.joinToString(",") + "/" + s.featured.joinToString(",") + "/" + (s.composer?.toString() ?: "") + "/" + s.rules.joinToString("|")

    @Test
    fun dump() {
        if (!input.isDirectory) return
        output.mkdirs()
        val known = knowledge.knownArtists()
        val table = KnownArtistTable.parse(AssetBytes.of(File("src/androidHostTest/resources/artist_known.bin").readBytes()))!!
        File(output, "strings.txt").bufferedWriter().use { w ->
            for (line in lines("strings.txt")) {
                val s = unesc(line)!!
                val f = ArrayList<String?>()
                f += ArtistSets.normalize(s)
                f += set(ArtistSets.parse(s, null, KnownArtists.NONE))
                f += set(ArtistSets.parse(s, null, KnownArtists.NONE, as2 = true))
                f += set(ArtistSets.parse(s, null, known))
                f += set(ArtistSets.parse(s, null, table, as2 = true))
                f += set(ArtistSets.parse("Daft Punk", s, KnownArtists.NONE))
                f += set(ArtistSets.parse("Orchestra", s, KnownArtists.NONE, composer = s, genreFamily = "classical"))
                f += ArtistSets.isPlaceholder(s).toString() + "," + ArtistSets.isPlaceholder(s, as2 = true)
                f += MetadataRerank.normalizeTitle(s)
                f += MetadataRerank.normalizeTitle(s, keepParts = true)
                f += MetadataRerank.normalizeArtist(s)
                f += MetadataRerank.detectLanguage(s, null)
                f += Genres.normalize(s)
                f += Genres.families(s).joinToString("|")
                f += Genres.nameFamilies(s).joinToString("|")
                f += Genres.isHub(s).toString()
                f += Genres.rawSet(s).joinToString("|")
                f += Genres.aliasFamily(s)
                f += HtmlEntities.unescape(s)
                f += CreditSegments.fold(s)
                f += known.canonicalOf(s)?.toString()
                val facts = knowledge.facts(s)
                f += facts?.let { "${it.language}/${it.decade}" }
                f += knowledge.entity(s)?.toString()
                f += Normalizer.normalize(s, Normalizer.Form.NFKC)
                w.write(f.joinToString("\t") { esc(it) })
                w.write("\n")
            }
        }
        File(output, "triples.txt").bufferedWriter().use { w ->
            val knownWhole: (String) -> Boolean = { known.canonicalOf(it) != null }
            for (line in lines("triples.txt")) {
                val (name, credit, title) = line.split('\t').map { unesc(it)!! }
                w.write(if (CreditSegments.matches(name, credit, title, knownWhole)) "1\n" else "0\n")
            }
        }
        File(output, "gelu.txt").bufferedWriter().use { w ->
            for (line in lines("gelu.txt")) {
                val x = Float.fromBits(line.toLong(16).toInt())
                w.write("%08x\n".format(ArtistAdapter.gelu(x).toRawBits()))
            }
        }
        // The shipped adapter on Random(7) unit vectors, and on the trusted strings' style of inputs.
        val adapter = ArtistAdapter.parse(File(ml, "artist_adapter.bin").readBytes())!!
        File(output, "adapter.txt").bufferedWriter().use { w ->
            val random = Random(7)
            repeat(300) {
                val x = FloatArray(adapter.width) { random.nextFloat() - 0.5f }
                var norm = 0.0
                for (v in x) norm += v.toDouble() * v
                for (i in x.indices) x[i] = (x[i] / sqrt(norm)).toFloat()
                w.write(adapter.descriptor(x)!!.joinToString(",") { "%08x".format(it.toRawBits()) })
                w.write("\n")
            }
        }
        File(output, "unicode_seq.txt").bufferedWriter().use { w ->
            for (line in lines("unicode_seq.txt")) {
                val s = unesc(line)!!
                w.write(listOf(Normalizer.Form.NFC, Normalizer.Form.NFD, Normalizer.Form.NFKC, Normalizer.Form.NFKD)
                    .joinToString("\t") { esc(Normalizer.normalize(s, it)) })
                w.write("\n")
            }
        }
        File(output, "unicode_cp.txt").bufferedWriter().use { w ->
            for (cp in 0..0x10FFFF) {
                if (cp in 0xD800..0xDFFF) continue
                val s = String(Character.toChars(cp))
                val forms = listOf(Normalizer.Form.NFC, Normalizer.Form.NFD, Normalizer.Form.NFKC, Normalizer.Form.NFKD)
                    .map { Normalizer.normalize(s, it) }
                val type = Character.getType(cp)
                if (forms.any { it != s } || type != Character.UNASSIGNED.toInt()) {
                    w.write("%x\t%d\t".format(cp, type))
                    w.write(forms.joinToString("\t") { if (it == s) "=" else it.codePoints().toArray().joinToString(" ") { c -> "%x".format(c) } })
                    w.write("\n")
                }
            }
        }
        File(input, "libs").listFiles()!!.sortedBy { it.name }.forEach { lib -> dumpLibrary(lib) }
    }

    private fun descriptor(fields: List<String?>): TrackDescriptor = TrackDescriptor(
        id = TrackId(fields[0]!!),
        title = fields[1],
        artist = fields[2],
        album = fields[3],
        genre = fields[4],
        year = fields[5]?.toInt(),
        originalYear = fields[6]?.toInt(),
        durationMs = fields[7]?.toLong(),
        artists = fields[8]?.takeIf(String::isNotEmpty)?.split('\u001f') ?: emptyList(),
        fileName = fields[9],
        folderPath = fields[10],
        albumArtist = fields[11],
        scannerAlbum = fields[12],
    )

    private fun pair(p: Pair<String, String>?): String? = p?.let { "${it.first}\u001e${it.second}" }

    private fun dumpLibrary(lib: File) {
        val tracks = lib.readText().split('\n').dropLast(1).map { line -> descriptor(line.split('\t').map(::unesc)) }
        val engine = DefaultSimilarityEngine(
            backend = FakeEmbeddingBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = FakeIndexStore(),
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "test-model", artistSets = true),
            dispatcher = Dispatchers.Default,
            artistKnowledge = knowledge,
        )
        val cls = DefaultSimilarityEngine::class.java
        val knownField = cls.getDeclaredField("knownTracks").apply { isAccessible = true }
        val table = knownField.get(engine) as TrackTable
        for (t in tracks) table[t.id] = t
        val artistSetOf = cls.getDeclaredMethod("artistSetOf", TrackDescriptor::class.java).apply { isAccessible = true }
        val packLanguagesOf = cls.getDeclaredMethod("packLanguagesOf", TrackDescriptor::class.java).apply { isAccessible = true }
        val mainArtistKeysOf = cls.getDeclaredMethod("mainArtistKeysOf", TrackDescriptor::class.java).apply { isAccessible = true }
        val metas = ArrayList<TrackMeta>()
        File(output, "lib_${lib.nameWithoutExtension}.txt").bufferedWriter().use { w ->
            for (t in tracks) {
                @Suppress("UNCHECKED_CAST")
                val keys = artistSetOf.invoke(engine, t) as List<String>
                @Suppress("UNCHECKED_CAST")
                val langs = packLanguagesOf.invoke(engine, t) as Set<String>
                val dedup = engine.placeholderDedupKey(t, keys)
                val meta = TrackMeta(
                    t.title, t.artist, t.rankingAlbum, t.genre, t.year, t.durationMs,
                    primaryArtist = t.artists.firstOrNull(), originalYear = t.originalYear,
                    artistSet = keys, artistLanguages = langs, dedupKey = dedup,
                )
                metas += meta
                @Suppress("UNCHECKED_CAST")
                val main = mainArtistKeysOf.invoke(engine, t) as Set<Long>
                val f = listOf(
                    t.id.value,
                    keys.joinToString(","),
                    langs.sorted().joinToString(","),
                    pair(dedup),
                    main.joinToString(","),
                    engine.artistKeyOf(t),
                    engine.artistKeysOf(t).joinToString(","),
                    songVersionKey(t),
                    songVersionKey(t, v2 = true),
                    HabitSlots.artistKey(t),
                    meta.language,
                    meta.languages.joinToString(","),
                    meta.normalizedTitle,
                    meta.isHub.toString(),
                    meta.genreFamilies.joinToString("|"),
                    meta.guardFamilies.joinToString("|"),
                    meta.artistKey,
                    meta.artists.joinToString(","),
                    pair(meta.titleArtistKey),
                )
                w.write(f.joinToString("\t") { esc(it) })
                w.write("\n")
            }
        }
        File(output, "pairs_${lib.nameWithoutExtension}.txt").bufferedWriter().use { w ->
            val n = metas.size
            for (i in 0 until n) {
                for (j in listOf((i + 1) % n, (i * 7 + 3) % n)) {
                    val m = MetadataRerank.adjustMultiplier(metas[i], metas[j])
                    w.write("%d\t%d\t%08x\t%d\n".format(i, j, m.toRawBits(), if (metas[i].sharesLanguageWith(metas[j])) 1 else 0))
                }
            }
        }
        val random = Random(lib.name.hashCode())
        val snapshot = SmartSnapshot.build(
            tracks.mapIndexed { i, t ->
                SmartTrack(t.id, FloatArray(PredictorRuntime.EMBEDDING_DIM) { random.nextFloat() + 0.1f }, meta = metas[i])
            },
        )!!
        File(output, "classes_${lib.nameWithoutExtension}.txt").bufferedWriter().use { w ->
            for (seed in (0 until 25).map { (it * 61) % tracks.size }) {
                val rows = QueueClasses(1f).penalised(snapshot, snapshot.rowOf(tracks[seed].id))
                val paying = rows.indices.filter { rows[it] }.map { snapshot.tracks[it].id.value }.sorted()
                w.write("${tracks[seed].id.value}\t${paying.joinToString(",")}\n")
            }
        }
        File(output, "exclusion_${lib.nameWithoutExtension}.txt").bufferedWriter().use { w ->
            for (k in 0 until 40) {
                val t = tracks[(k * 37) % tracks.size]
                val name = when (k % 4) {
                    0 -> t.artist ?: ""
                    1 -> t.artist?.split(" & ", ", ", " feat. ")?.last() ?: ""
                    2 -> t.artist?.split(' ')?.firstOrNull() ?: ""
                    else -> (t.artist ?: "") + " & " + (tracks[(k * 53) % tracks.size].artist ?: "")
                }
                val hides = engine.artistExclusion(listOf(name))
                val hidden = tracks.filter(hides).map { it.id.value }
                w.write("${esc(name)}\t${hidden.joinToString(",")}\n")
            }
        }
    }
}
