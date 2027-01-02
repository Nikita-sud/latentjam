/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import android.os.Debug
import androidx.test.platform.app.InstrumentationRegistry
import io.github.nikitasud.latentjam.smart.text.ArtistAdapter
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledgePack
import io.github.nikitasud.latentjam.smart.text.MusicEntityIndex
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.zip.CRC32
import kotlin.math.sin
import kotlin.random.Random

/**
 * Times and weighs model bundles side by side on a device, without touching the installed app.
 *
 * Each bundle is a folder of this test package's files, `files/bench/<name>/`, holding the files the
 * app ships under `assets/ml` (pushed there with `adb … | run-as <test package> sh -c 'cat > …'`). Every
 * graph runs with the app's session options (sequential, one intra-op and one inter-op thread) on
 * inputs of production shapes. Skipped when no bundle is present, so ordinary device runs are unaffected.
 *
 * Output, one logcat line per graph or table: `LJ_BENCH bundle=… asset=… load_ms=… first_ms=… warm_us=…
 * native_kb=…`, warm time the median of [REPEATS] runs, native_kb the native heap the session holds.
 *
 * With `dump=true` the first output is written in little endian order for offline parity checks.
 */
class ModelBenchmarkDeviceTest {

    @Test
    fun benchmarkBundles() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val root = File(context.filesDir, "bench")
        val bundles = root.listFiles { file -> file.isDirectory }?.sortedBy { it.name }.orEmpty()
        assumeTrue("no bundles under $root", bundles.isNotEmpty())
        val arguments = InstrumentationRegistry.getArguments()
        outputs = File(context.filesDir, "bench-outputs").takeIf { arguments.getString("dump") == "true" }
        outputs?.mkdirs()
        repeat(2) { round -> // round 0 warms the process (JIT, allocator); round 1 is reported
            for (bundle in bundles) {
                for ((asset, feeds) in graphs()) {
                    val file = File(bundle, asset)
                    if (!file.isFile) continue
                    dumpTo = outputs?.takeIf { round == 1 }?.let { File(it, "${bundle.name}-$asset.f32") }
                    val result = measureGraph(file.readBytes(), feeds)
                    if (round == 1) report(bundle.name, asset, result)
                }
                if (round == 1) measureTables(bundle)
            }
        }
    }

    private var outputs: File? = null
    private var dumpTo: File? = null

    private class Measured(val loadMs: Double, val firstMs: Double, val warmUs: Long, val nativeKb: Long, val checksum: Long)

    private class Probe(val graph: InferenceSession.Graph, val run: (InferenceSession) -> FloatArray)

    private fun measureGraph(bytes: ByteArray, probe: Probe): Measured {
        System.gc()
        val before = Debug.getNativeHeapAllocatedSize()
        val loadStarted = System.nanoTime()
        InferenceSession(bytes, probe.graph).use { session ->
            val loadMs = (System.nanoTime() - loadStarted) / 1e6
            val firstStarted = System.nanoTime()
            val values = probe.run(session)
            val firstMs = (System.nanoTime() - firstStarted) / 1e6
            val raw = java.nio.ByteBuffer.allocate(values.size * 4).order(java.nio.ByteOrder.LITTLE_ENDIAN)
            raw.asFloatBuffer().put(values)
            val checksum = CRC32().apply { update(raw.array()) }.value
            dumpTo?.writeBytes(raw.array())
            val times = LongArray(REPEATS) {
                val started = System.nanoTime()
                val result = probe.run(session)
                val elapsed = (System.nanoTime() - started) / 1000
                check(result.contentEquals(values))
                elapsed
            }
            val nativeKb = (Debug.getNativeHeapAllocatedSize() - before) / 1024
            times.sort()
            return Measured(loadMs, firstMs, times[REPEATS / 2], nativeKb, checksum)
        }
    }

    private fun report(bundle: String, asset: String, m: Measured) {
        println(
            "LJ_BENCH bundle=$bundle asset=$asset runtime=lj-infer load_ms=${"%.1f".format(m.loadMs)} " +
                "first_ms=${"%.2f".format(m.firstMs)} warm_us=${m.warmUs} native_kb=${m.nativeKb} " +
                "out_crc=${m.checksum.toString(16)}",
        )
    }

    private fun measureTables(bundle: File) {
        fun time(asset: String, parse: (ByteArray) -> Any?) {
            val file = File(bundle, asset)
            if (!file.isFile) return
            val bytes = file.readBytes()
            val runs = DoubleArray(TABLE_REPEATS) {
                val started = System.nanoTime()
                checkNotNull(parse(bytes)) { "$asset did not parse" }
                (System.nanoTime() - started) / 1e6
            }
            val first = runs[0]
            runs.sort()
            println(
                "LJ_BENCH bundle=${bundle.name} asset=$asset first_parse_ms=${"%.1f".format(first)} " +
                    "median_parse_ms=${"%.1f".format(runs[TABLE_REPEATS / 2])} bytes=${bytes.size}",
            )
        }
        time("music_entities_250k.bin") { MusicEntityIndex.parse(it) }
        time("artist_knowledge.bin") { ArtistKnowledgePack.parse(it) }
        time("artist_adapter.bin") { ArtistAdapter.parse(it) }
    }

    private fun graphs(): List<Pair<String, Probe>> {
        val random = Random(7)
        fun unit(size: Int): FloatArray {
            val v = FloatArray(size) { random.nextFloat() - 0.5f }
            val norm = kotlin.math.sqrt(v.sumOf { (it * it).toDouble() }).toFloat()
            return FloatArray(size) { v[it] / norm }
        }
        val wave = FloatArray(320_000) { (0.1 * sin(2 * Math.PI * 440 * it / 32_000)).toFloat() }
        val rows = unit(384) + unit(384)
        val ids = intArrayOf(2, 1500, 3000, 47, 900, 12, 44, 1201, 77, 3)
        return listOf(
            "mnv4_audio.onnx" to Probe(InferenceSession.Graph.Audio) { checkNotNull(it.audio(wave)) },
            "universal_semantic_head.onnx" to Probe(InferenceSession.Graph.Semantic) { it.semantic(rows, 2) },
            "text_encoder.onnx" to Probe(InferenceSession.Graph.Text) { it.tokens(ids) },
        )
    }

    private companion object {
        const val REPEATS = 21
        const val TABLE_REPEATS = 7
    }
}
