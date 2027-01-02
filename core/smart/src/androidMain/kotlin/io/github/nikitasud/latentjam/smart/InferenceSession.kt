// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.text.TextEncoder
import java.io.Closeable

/** The only supported model sources are the application's own packaged assets. */
internal class InferenceSession(model: ByteArray, private val graph: Graph, parallelAudio: Boolean = false) : Closeable {
    enum class Graph(val code: Int) { Audio(1), Text(2), Semantic(3) }

    private var handle = InferenceNative.open(model, graph.code, parallelAudio).let { opened ->
        // A rejected parallel open must not disable the normal single-thread path.
        if (opened == 0L && parallelAudio) InferenceNative.open(model, graph.code, false) else opened
    }.also { check(it != 0L) { "lj-infer rejected the ${graph.name} graph" } }

    // The native session owns its weights and scratch space. Serialize close with run even
    // for standalone callers outside DefaultSimilarityEngine's inference mutex.
    // A native rejection can be signal-dependent. Contract and lifecycle errors still throw.
    @Synchronized
    fun audio(waveform: FloatArray, callerOnly: Boolean = false): FloatArray? {
        check(handle != 0L && graph == Graph.Audio)
        require(waveform.size == 320_000)
        val output = FloatArray(AUDIO_EMBEDDING_DIM)
        return if (InferenceNative.audio(handle, waveform, output, callerOnly)) output else null
    }

    @Synchronized
    fun tokens(ids: IntArray): FloatArray {
        check(handle != 0L && graph == Graph.Text)
        require(ids.size in 1..TextEncoder.MAX_TOKENS)
        val output = FloatArray(ids.size * TextEncoder.TEXT_DIM)
        check(InferenceNative.text(handle, ids, output)) { "Text inference failed" }
        return output
    }

    @Synchronized
    fun semantic(input: FloatArray, rows: Int): FloatArray {
        check(handle != 0L && graph == Graph.Semantic)
        require(rows in 1..4096 && input.size == rows * AUDIO_EMBEDDING_DIM)
        val output = FloatArray(rows * TrackSemantics.OUTPUT_SIZE)
        check(InferenceNative.semantic(handle, input, rows, output)) { "Semantic inference failed" }
        return output
    }

    @Synchronized
    override fun close() {
        val old = handle
        handle = 0L
        if (old != 0L) InferenceNative.close(old)
    }
}

private object InferenceNative {
    init { System.loadLibrary("lj_infer") }
    external fun open(bytes: ByteArray, kind: Int, parallel: Boolean): Long
    external fun audio(handle: Long, waveform: FloatArray, output: FloatArray, callerOnly: Boolean): Boolean
    external fun text(handle: Long, ids: IntArray, output: FloatArray): Boolean
    external fun semantic(handle: Long, input: FloatArray, rows: Int, output: FloatArray): Boolean
    external fun close(handle: Long)
}
