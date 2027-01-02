// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.smart.AUDIO_EMBEDDING_DIM
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldContent
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource as Source
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldSemanticTitle as Title
import kotlin.math.sqrt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

/**
 * Presentation pass after matching persistent identities. Never feed the captions back into
 * discovery, playlist matching, representative selection, or the stored identity snapshot.
 */
internal suspend fun withSoundNames(
    engine: SimilarityEngine,
    library: List<TrackId>,
    fingerprint: Long,
    worlds: List<LibraryWorld>,
): List<LibraryWorld> {
    if (AUDIO_MODEL_VERSION != "fp-window48000-bn-qat-b32-51495f03-v1" || !engine.supportsSoundSearch ||
        engine.audioIndexUnreadable || worlds.none { it.canDescribe() }
    ) return worlds
    return withContext(AppGraph.mapLayoutDispatcher) {
        try {
            val bytes = Res.readBytes("files/sound_titles.ljt")
            require(io.github.nikitasud.latentjam.smart.Sha256.digest(bytes).toHexString() == "0ee2520320a48715c890886c38c85c8243436619fc670b749b5c67e731101984")
            val model = SoundMixNames.decode(bytes)
            val named = model.assign(worlds, library) { engine.audioRows(it).vectors }
            // A background indexing pass can replace vectors between the bounded reads.
            if (engine.libraryMixCoverage(library)?.fingerprint == fingerprint) {
                val count = named.count { it.semanticTitle?.fromSound == true }
                println("SMART: sound titles applied to $count of ${worlds.size} regions")
                named
            } else worlds
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // Optional model: a missing resource or unavailable index must leave both pages usable.
            println("SMART: sound titles unavailable")
            worlds
        }
    }
}

// Refine a broad genre only within its family. A specific tag or a decade already has a meaning.
private val refinements = mapOf(
    "soundtrack" to setOf(Title.SOUND_ORCHESTRAL, Title.SOUND_CINEMATIC),
    "electronic" to setOf(Title.SOUND_EDM, Title.SOUND_SYNTH, Title.SOUND_BASS, Title.SOUND_BREAKS,
        Title.SOUND_DOWNTEMPO, Title.SOUND_AMBIENT),
    "dance" to setOf(Title.SOUND_CLUB, Title.SOUND_EDM, Title.SOUND_BREAKS, Title.SOUND_DANCE_POP, Title.SOUND_DISCO),
    "pop" to setOf(Title.SOUND_DANCE_POP),
    "rock" to setOf(Title.SOUND_HEAVY, Title.SOUND_INDIE),
    "hip hop" to setOf(Title.SOUND_TRAP),
    "classical" to setOf(Title.SOUND_PIANO, Title.SOUND_CLASSICAL),
)

private fun LibraryWorld.canDescribe(): Boolean {
    if (semanticTitle != null || tracks.size < 4 ||
        (content != LibraryWorldContent.MUSIC && content != LibraryWorldContent.UNKNOWN)
    ) return false
    return when (nameSource) {
        Source.GENERIC, Source.MAJOR_FAMILIES, Source.LEADING_STYLE -> true
        Source.GENRE, Source.SEMANTIC -> name.lowercase() in refinements
        else -> false
    }
}

/** Each axis combines a few of the search model's acoustic concepts (tools/research/pack_sound_titles.py). */
internal class SoundMixNames private constructor(private val axes: List<Axis>) {
    private class Axis(val title: Title, val mean: Float, val sd: Float, val direction: FloatArray)

    private fun scores(vector: FloatArray): DoubleArray? {
        if (vector.size != AUDIO_EMBEDDING_DIM) return null
        var norm = 0.0
        for (v in vector) norm += v.toDouble() * v
        if (norm !in 0.99..1.01) return null
        return DoubleArray(axes.size) { j ->
            val axis = axes[j]
            val direction = axis.direction
            var dot = 0f
            for (i in vector.indices) dot += vector[i] * direction[i]
            ((dot - axis.mean) / axis.sd).toDouble()
        }
    }

    private class Claim(val index: Int, val title: Title, val strength: Double)

    suspend fun assign(
        worlds: List<LibraryWorld>,
        library: List<TrackId>,
        read: suspend (List<TrackId>) -> Map<TrackId, FloatArray>,
    ): List<LibraryWorld> {
        // Limit both reads and scratch space. Worlds are stored centre-out, so sample the
        // whole range, including the edges. Keep the representative in the sample.
        fun sample(n: Int, limit: Int, id: (Int) -> TrackId): List<TrackId> {
            val size = minOf(n, limit)
            return List(size) { id((it.toLong() * (n - 1) / maxOf(1, size - 1)).toInt()) }
        }
        val groups = worlds.indices.filter { worlds[it].canDescribe() }.associateWith { i ->
            val tracks = worlds[i].tracks
            sample(tracks.size, 64) { tracks[it].id }
        }
        if (groups.isEmpty()) return worlds
        val reference = sample(library.size, 2048) { library[it] }
        val required = reference.toMutableSet()
        for (group in groups.values) required.addAll(group)
        val rows = mutableMapOf<TrackId, DoubleArray>()
        for (batch in required.chunked(96)) {
            currentCoroutineContext().ensureActive()
            for ((id, vector) in read(batch)) scores(vector)?.let { rows[id] = it }
        }
        val background = reference.mapNotNull { rows[it] }
        if (background.size < 12) return worlds
        val means = DoubleArray(axes.size)
        val scales = DoubleArray(axes.size)
        for (j in axes.indices) {
            val mean = background.sumOf { it[j] } / background.size
            means[j] = mean
            val variance = background.sumOf { (it[j] - mean) * (it[j] - mean) } / background.size
            scales[j] = sqrt(variance).coerceAtLeast(0.25)
        }
        val claims = groups.mapNotNull { (i, ids) ->
            val members = ids.mapNotNull { rows[it] }
            if (members.size < 4 || members.size * 4 < ids.size * 3) return@mapNotNull null
            val world = worlds[i]
            // Clip outliers before taking the mean. Positive absolute evidence prevents a
            // comparatively quiet rock cluster from automatically being named quiet piano.
            val strength = DoubleArray(axes.size) { j ->
                members.sumOf { ((it[j] - means[j]) / scales[j]).coerceIn(-2.75, 2.75) } / members.size
            }
            // In a library with only two distinct sounds, standardizing each axis gives
            // identical local scores to unrelated labels. Resolve near-ties by the training
            // reference before applying the support checks, independent of resource order.
            val peak = strength.max()
            val best = strength.indices.filter { strength[it] >= peak - 0.02 }.maxBy { j ->
                members.sumOf { it[j] }
            }
            val title = axes[best].title
            val specific = world.nameSource == Source.GENRE || world.nameSource == Source.SEMANTIC
            if (specific && title !in refinements[world.name.lowercase()].orEmpty()) return@mapNotNull null
            val minimum = if (specific || members.size < 6) 1.65 else 1.40
            if (strength[best] < minimum ||
                members.sumOf { it[best].coerceIn(-2.75, 2.75) } / members.size < 0.65
            ) return@mapNotNull null
            val supporting = members.count { it[best] > 0.0 && it[best] > means[best] + 0.55 * scales[best] }
            if (supporting * 3 < members.size * 2) return@mapNotNull null
            Claim(i, title, strength[best])
        }
        // One winner per label, with a stable tie-break. Never force a weak second choice.
        val used = worlds.mapNotNullTo(mutableSetOf()) { it.semanticTitle }
        val result = worlds.toMutableList()
        for (claim in claims.sortedWith(compareByDescending<Claim> { it.strength }
            .thenBy { worlds[it.index].representative.id.value })) {
            if (used.add(claim.title)) {
                result[claim.index] = worlds[claim.index].copy(semanticTitle = claim.title)
            }
        }
        return result
    }

    companion object {
        fun decode(bytes: ByteArray): SoundMixNames {
            var pos = 0
            fun int(): Int {
                require(pos + 4 <= bytes.size)
                var result = 0
                for (n in 0..3) result = result or ((bytes[pos++].toInt() and 255) shl (8 * n))
                return result
            }
            require(int() == 0x31544a4c && AUDIO_EMBEDDING_DIM == 384)
            val remaining = Title.entries.filter { it.fromSound }.toMutableSet()
            require(int() == remaining.size)
            val axes = List(remaining.size) {
                require(pos < bytes.size)
                val length = bytes[pos++].toInt()
                require(length > 0 && pos + length + 8 + AUDIO_EMBEDDING_DIM <= bytes.size)
                val key = bytes.decodeToString(pos, pos + length)
                pos += length
                val title = Title.valueOf("SOUND_" + key.uppercase())
                require(remaining.remove(title))
                val mean = Float.fromBits(int())
                val sd = Float.fromBits(int())
                require(mean in -1f..1f && sd in 0.00001f..1f)
                val vector = FloatArray(AUDIO_EMBEDDING_DIM) { bytes[pos++].toFloat() }
                val lengthSquared = vector.sumOf { it.toDouble() * it }
                require(lengthSquared > 0.0)
                val scale = (1 / sqrt(lengthSquared)).toFloat()
                for (j in vector.indices) vector[j] *= scale
                Axis(title, mean, sd, vector)
            }
            require(pos == bytes.size)
            return SoundMixNames(axes)
        }
    }
}
