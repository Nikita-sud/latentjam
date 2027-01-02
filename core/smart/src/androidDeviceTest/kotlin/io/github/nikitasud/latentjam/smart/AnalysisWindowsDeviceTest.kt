// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import android.net.Uri
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.coroutines.cancellation.CancellationException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Exercise the packaged Android bridge without microphone access, library permissions or test media. */
class AnalysisWindowsDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val decoder = AndroidAudioDecoder(context)

    @Test
    fun oneSourceForThreeWindowsWithTheSameBitsAsSeparateOpens() = wav { uri ->
        assumeTrue(DesktopAnalysis.bundled)
        val times = checkWindows(uri, listOf(0L, 5_013L, 14_932L))
        assertEquals(3, times.desktopWindows)
        assertEquals(1, times.sourceOpens)
    }

    @Test
    fun incompleteTailFallsBackToIndependentWindow() = wav { uri ->
        assumeTrue(DesktopAnalysis.bundled)
        val times = checkWindows(uri, listOf(1_000L, 5_013L, 23_000L))
        assertEquals(2, times.desktopWindows)
        assertEquals(2, times.sourceOpens)
    }

    @Test
    fun cancellationStopsTheBatchAndTheNextAttemptUsesAFreshReader() = wav { uri ->
        val starts = listOf(1_000L, 4_000L, 11_000L)
        var checks = 0
        assertThrows(CancellationException::class.java) {
            decoder.decodeAnalysisWindows(uri, starts, 32_000, 320_000, { ++checks >= 4 }, CodecBackoff())
        }
        checkWindows(uri, starts)
        Unit
    }

    private fun checkWindows(uri: Uri, starts: List<Long>): DecodeStageTimes {
        val stages = DecodeStageTimes()
        val batch = decoder.decodeAnalysisWindows(uri, starts, 32_000, 320_000, { false }, CodecBackoff(), stages)
        assertEquals(starts, batch.keys.toList())
        assertEquals(starts.size, stages.windows)
        for (ms in starts) {
            val expected = decoder.decodeWindowMono(uri, ms, 32_000, 320_000, isCancelled = { false })
            val actual = batch.getValue(ms)
            if (expected is AudioDecodeResult.Success && actual is AudioDecodeResult.Success) {
                assertEquals(expected.validSamples, actual.validSamples)
                assertTrue("waveform at ${ms}ms", expected.waveform.contentEquals(actual.waveform))
            } else {
                assertEquals(expected, actual)
            }
        }
        return stages
    }

    private fun wav(block: (Uri) -> Unit) {
        val file = File.createTempFile("smart-windows", ".wav", context.cacheDir)
        try {
            val rate = 16_000
            val frames = rate * 26
            val data = ByteBuffer.allocate(44 + frames * 2).order(ByteOrder.LITTLE_ENDIAN)
            data.put("RIFF".encodeToByteArray()).putInt(36 + frames * 2)
            data.put("WAVEfmt ".encodeToByteArray()).putInt(16).putShort(1).putShort(1)
            data.putInt(rate).putInt(rate * 2).putShort(2).putShort(16)
            data.put("data".encodeToByteArray()).putInt(frames * 2)
            repeat(frames) { data.putShort((it * 257).toShort()) }
            file.writeBytes(data.array())
            block(Uri.fromFile(file))
        } finally {
            file.delete()
        }
    }
}
