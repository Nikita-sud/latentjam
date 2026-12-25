/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.TagCodecs
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.OutputStream
import kotlin.io.path.createTempDirectory
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * The import of a picked video's sound, over a video and a library folder that only exist in memory: what is
 * published, under which name, and that nothing is left behind when the import does not finish.
 */
class VideoAudioCopyTest {

    private val staging: File = createTempDirectory("video-audio-test").toFile()

    @AfterTest
    fun removeStaging() {
        staging.deleteRecursively()
    }

    private val sound = ByteArray(5000) { (it * 7).toByte() }

    private inner class FakeVideo(
        override val fileName: String? = "Evening talk.mp4",
        val mimes: List<String?> = listOf("video/avc", "audio/mp4a-latm"),
        val tracks: List<ContainerTrack> = mimes.map { ContainerTrack(it) },
        val tags: () -> VideoTags = { VideoTags() },
        val copy: (File, () -> Unit) -> Unit = { target, _ -> target.writeBytes(sound) },
    ) : PickedVideo {
        val copied = ArrayList<Int>()

        override fun tracks(): List<ContainerTrack> = tracks

        override fun tags(): VideoTags = tags.invoke()

        override fun copyTrack(index: Int, target: File, checkActive: () -> Unit) {
            copied += index
            copy(target, checkActive)
        }
    }

    private class FakePlace(
        val onWrite: () -> Unit = {},
        val onPublish: () -> Unit = {},
    ) : ImportedAudioPlace {
        val begun = ArrayList<String>()
        val published = LinkedHashMap<String, ByteArray>()
        val discarded = ArrayList<String>()

        override fun begin(fileName: String): PendingAudio {
            begun += fileName
            val bytes = ByteArrayOutputStream()
            return object : PendingAudio {
                override fun output(): OutputStream = object : OutputStream() {
                    override fun write(b: Int) {
                        onWrite()
                        bytes.write(b)
                    }

                    override fun write(b: ByteArray, off: Int, len: Int) {
                        onWrite()
                        bytes.write(b, off, len)
                    }
                }

                override fun publish() {
                    onPublish()
                    published[fileName] = bytes.toByteArray()
                }

                override val publishedAt: String? get() = fileName.takeIf { it in published }

                override fun discard() {
                    discarded += fileName
                }
            }
        }
    }

    private fun assertNothingStaged() = assertEquals(emptyList(), staging.list().orEmpty().toList())

    @Test
    fun `the place of a track is told once it is published and only then`() = runTest {
        val told = ArrayList<String>()
        importAudioOfVideo(FakeVideo(), FakePlace(onPublish = { throw IOException("the row is gone") }), staging) { told += it }
        assertEquals(emptyList(), told)
        importAudioOfVideo(FakeVideo(), FakePlace(), staging) { told += it }
        assertEquals(listOf("Evening talk.m4a"), told)
    }

    @Test
    fun `a video with sound becomes one track named after it`() = runTest {
        val video = FakeVideo()
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, place, staging))

        assertEquals(listOf("Evening talk.m4a"), place.published.keys.toList())
        assertContentEquals(sound, place.published.getValue("Evening talk.m4a"))
        assertEquals(listOf(1), video.copied)
        assertEquals(emptyList(), place.discarded)
        assertNothingStaged()
    }

    @Test
    fun `a video without an audio track imports nothing`() = runTest {
        val video = FakeVideo(mimes = listOf("video/avc", null, "text/3gpp-tt"))
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.NO_AUDIO, importAudioOfVideo(video, place, staging))

        assertEquals(emptyList(), video.copied)
        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `sound in a codec an m4a cannot hold imports nothing`() = runTest {
        for (codec in listOf("audio/ac3", "audio/eac3", "audio/opus", "audio/raw", "audio/mpeg", "audio/3gpp")) {
            val video = FakeVideo(mimes = listOf("video/hevc", codec))
            val place = FakePlace()

            assertEquals(VideoAudioImportOutcome.UNSUPPORTED_AUDIO, importAudioOfVideo(video, place, staging), codec)

            assertEquals(emptyList(), video.copied)
            assertEquals(emptyList(), place.begun)
        }
        assertNothingStaged()
    }

    @Test
    fun `sound framed for a broadcast stream imports nothing`() = runTest {
        // AAC as a transport stream carries it: every frame behind a header of its own, which an m4a does not hold.
        val video = FakeVideo(tracks = listOf(ContainerTrack("video/avc"), ContainerTrack("audio/mp4a-latm", bareFrames = false)))
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.UNSUPPORTED_AUDIO, importAudioOfVideo(video, place, staging))

        assertEquals(emptyList(), video.copied)
        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `a track's format says whether its frames can be copied as they are`() {
        // What an ordinary MP4 or MOV says of its sound: nothing of either kind.
        assertTrue(framesAreBare(adts = null, cryptoMode = null, namesKey = false))
        assertTrue(framesAreBare(adts = 0, cryptoMode = 0, namesKey = false))
        // A transport stream: every frame behind a header.
        assertFalse(framesAreBare(adts = 1, cryptoMode = null, namesKey = false))
        // Protected sound, as Android 17 reports a file encrypted with ffmpeg: a mode and a key in the format, and
        // nothing on the samples themselves.
        assertFalse(framesAreBare(adts = null, cryptoMode = 1, namesKey = true))
        assertFalse(framesAreBare(adts = null, cryptoMode = 2, namesKey = false))
        assertFalse(framesAreBare(adts = null, cryptoMode = null, namesKey = true))
    }

    @Test
    fun `a track of bare frames is taken past one that is not`() = runTest {
        val video = FakeVideo(
            tracks = listOf(ContainerTrack("audio/mp4a-latm", bareFrames = false), ContainerTrack("audio/mp4a-latm")),
        )

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, FakePlace(), staging))

        assertEquals(listOf(1), video.copied)
    }

    @Test
    fun `sound the copy finds it cannot keep imports nothing and says which kind of nothing`() = runTest {
        // Protected sound is only known by its samples, once the copy reads them.
        val video = FakeVideo(copy = { target, _ ->
            target.writeBytes(sound.copyOf(100))
            throw UnsupportedAudioException("the samples are encrypted")
        })
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.UNSUPPORTED_AUDIO, importAudioOfVideo(video, place, staging))

        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `a copy that stopped well before the track's declared end did not reach it`() {
        val minute = 60_000_000L
        // The last sample starts one frame before the end: a few hundredths of a second, a quarter at the most.
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 40 * minute - 23_220, declaredUs = 40 * minute))
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 40 * minute - 256_000, declaredUs = 40 * minute))
        // A reader that stopped ten minutes in, as it does when what it reads from fails under it.
        assertTrue(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 10 * minute, declaredUs = 40 * minute))
        assertTrue(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 40 * minute - 3_000_000, declaredUs = 40 * minute))
        // Samples that run past what the container declared are a whole track.
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 41 * minute, declaredUs = 40 * minute))
        // A container that declares no length, or none that means anything, is taken at its word.
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 10 * minute, declaredUs = null))
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 10 * minute, declaredUs = 0))
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 10 * minute, declaredUs = -1))
    }

    @Test
    fun `a video whose start was trimmed away is a whole track however its times are counted`() {
        // 40 s of sound of which a trim hides the first 12, as three Android versions were measured to report it:
        // Android 7 counts from the first sample and declares all 40 s;
        assertFalse(copyEndedEarly(firstSampleUs = 0, lastSampleUs = 40_007_981, declaredUs = 40_023_219))
        // Android 10 and 17 count from the trim, the hidden part before zero, and declare the 28 s left.
        assertFalse(copyEndedEarly(firstSampleUs = -12_023_219, lastSampleUs = 27_984_761, declaredUs = 28_000_000))
        // A reader that counted from the trim and still declared all 40 s must not make a whole copy look 12 s short:
        // what was copied before zero is sound too.
        assertFalse(copyEndedEarly(firstSampleUs = -12_023_219, lastSampleUs = 27_984_761, declaredUs = 40_023_219))
        // Sound that begins late and is declared with its delay is whole when it reaches the declared end.
        assertFalse(copyEndedEarly(firstSampleUs = 5_000_000, lastSampleUs = 39_984_761, declaredUs = 40_000_000))
        // A copy of the trimmed file that broke off early is still one that broke off.
        assertTrue(copyEndedEarly(firstSampleUs = -12_023_219, lastSampleUs = 2_000_000, declaredUs = 28_000_000))
    }

    @Test
    fun `only an MPEG-4 file's declared length is taken for the length of its sound`() {
        fun head(type: String) = byteArrayOf(0, 0, 0, 32) + type.encodeToByteArray() + ByteArray(8)
        val matroska = byteArrayOf(0x1A, 0x45, 0xDF.toByte(), 0xA3.toByte()) + ByteArray(12)

        // The platform says which of its readers has the file, from Android 8 on: its MPEG-4 one gives every track
        // its own length. Its Matroska one gives every track the length of the whole file, so a video whose sound
        // ends before its picture would look cut short there (measured on Android 17: 40 s declared, 10 s of sound).
        assertTrue(declaredLengthIsTheTracks(reader = "MPEG4Extractor", head = head("ftyp")))
        assertFalse(declaredLengthIsTheTracks(reader = "MatroskaExtractor", head = matroska))
        // A reader this was not measured with is not trusted, whatever the file is.
        assertFalse(declaredLengthIsTheTracks(reader = "VendorParser", head = head("ftyp")))
        // Before Android 8 nothing names the reader, and the file's own first bytes have to say what it is.
        for (type in listOf("ftyp", "moov", "mdat", "free", "skip", "wide", "pnot")) {
            assertTrue(declaredLengthIsTheTracks(reader = null, head = head(type)), type)
        }
        assertFalse(declaredLengthIsTheTracks(reader = null, head = matroska))
        assertFalse(declaredLengthIsTheTracks(reader = null, head = byteArrayOf(0x47, 0x40, 0x11, 0x10, 0, 0, 0, 0)))
        assertFalse(declaredLengthIsTheTracks(reader = null, head = head("ftyp").copyOf(7)))
        assertFalse(declaredLengthIsTheTracks(reader = null, head = ByteArray(0)))
    }

    @Test
    fun `the first audio track that fits is the one taken`() = runTest {
        val video = FakeVideo(mimes = listOf("video/hevc", "audio/eac3", "AUDIO/MP4A-LATM", "audio/mp4a-latm"))

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, FakePlace(), staging))

        assertEquals(listOf(2), video.copied)
    }

    @Test
    fun `a file that cannot be read as a video fails and leaves nothing`() = runTest {
        val video = object : PickedVideo {
            override val fileName: String? = "notes.mp4"
            override fun tracks(): List<ContainerTrack> = throw IOException("not a media file")
            override fun tags(): VideoTags = VideoTags()
            override fun copyTrack(index: Int, target: File, checkActive: () -> Unit) = error("never copied")
        }
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(video, place, staging))

        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `a copy that breaks leaves no track and no staged file`() = runTest {
        val video = FakeVideo(copy = { target, _ ->
            target.writeBytes(sound.copyOf(100))
            throw IllegalStateException("muxer stopped")
        })
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(video, place, staging))

        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `a copy that wrote nothing is no track`() = runTest {
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(FakeVideo(copy = { _, _ -> }), place, staging))

        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `a track that cannot be written is discarded`() = runTest {
        val place = FakePlace(onWrite = { throw IOException("No space left on device") })

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(FakeVideo(), place, staging))

        assertEquals(listOf("Evening talk.m4a"), place.discarded)
        assertEquals(emptyMap(), place.published)
        assertNothingStaged()
    }

    @Test
    fun `a track that cannot be published is discarded`() = runTest {
        val place = FakePlace(onPublish = { throw IOException("the row is gone") })

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(FakeVideo(), place, staging))

        assertEquals(listOf("Evening talk.m4a"), place.discarded)
        assertEquals(emptyMap(), place.published)
    }

    @Test
    fun `an error that is no exception still leaves no track behind`() = runTest {
        val place = FakePlace(onWrite = { throw OutOfMemoryError("no room for the track's index") })

        assertFailsWith<OutOfMemoryError> { importAudioOfVideo(FakeVideo(), place, staging) }

        assertEquals(listOf("Evening talk.m4a"), place.discarded)
        assertEquals(emptyMap(), place.published)
        assertNothingStaged()
    }

    @Test
    fun `what an import the app did not survive left staged is removed by the next one`() = runTest {
        staging.mkdirs()
        val leftover = File(staging, "video-audio-4711.m4a").apply { writeBytes(sound) }
        val unrelated = File(staging, "cover-thumbs.bin").apply { writeBytes(sound) }

        // Before anything else: a video that cannot be imported clears it as well.
        assertEquals(VideoAudioImportOutcome.NO_AUDIO, importAudioOfVideo(FakeVideo(mimes = emptyList()), FakePlace(), staging))

        assertEquals(false, leftover.exists())
        assertEquals(true, unrelated.exists())
    }

    @Test
    fun `a library folder that cannot take a file fails the import`() = runTest {
        val place = object : ImportedAudioPlace {
            override fun begin(fileName: String): PendingAudio = throw IOException("no shared storage")
        }

        assertEquals(VideoAudioImportOutcome.FAILED, importAudioOfVideo(FakeVideo(), place, staging))

        assertNothingStaged()
    }

    @Test
    fun `cancelling during the copy stops it and leaves nothing`() = runTest {
        lateinit var job: Job
        val video = FakeVideo(copy = { target, checkActive ->
            target.writeBytes(sound.copyOf(100))
            job.cancel()
            checkActive()
            error("the copy went on after it was cancelled")
        })
        val place = FakePlace()
        var outcome: VideoAudioImportOutcome? = null

        job = launch(start = CoroutineStart.LAZY) { outcome = importAudioOfVideo(video, place, staging) }
        job.join()

        assertTrue(job.isCancelled)
        assertEquals(null, outcome)
        assertEquals(emptyList(), place.begun)
        assertNothingStaged()
    }

    @Test
    fun `cancelling while the track is written discards it`() = runTest {
        lateinit var job: Job
        val place = FakePlace(onWrite = { job.cancel() })
        var outcome: VideoAudioImportOutcome? = null

        job = launch(start = CoroutineStart.LAZY) { outcome = importAudioOfVideo(FakeVideo(), place, staging) }
        job.join()

        assertTrue(job.isCancelled)
        assertEquals(null, outcome)
        assertEquals(listOf("Evening talk.m4a"), place.discarded)
        assertEquals(emptyMap(), place.published)
        assertNothingStaged()
    }

    @Test
    fun `a cancel that comes as the track is published is too late`() = runTest {
        lateinit var job: Job
        val place = FakePlace(onPublish = { job.cancel() })
        var outcome: VideoAudioImportOutcome? = null

        job = launch(start = CoroutineStart.LAZY) { outcome = importAudioOfVideo(FakeVideo(), place, staging) }
        job.join()

        // The track is in the library, and the import says so: it is not one more thing the listener has to find.
        assertEquals(VideoAudioImportOutcome.IMPORTED, outcome)
        assertEquals(listOf("Evening talk.m4a"), place.published.keys.toList())
        assertEquals(emptyList(), place.discarded)
    }

    @Test
    fun `the title artist and album of the video go into the track`() = runTest {
        val staged = TinyMp4.file()
        val video = FakeVideo(
            tags = { VideoTags(title = " An evening talk ", artist = "The speaker", album = "") },
            copy = { target, _ -> target.writeBytes(staged) },
        )
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, place, staging))

        val track = place.published.getValue("Evening talk.m4a")
        val tags = assertNotNull(TagCodecs.read(ByteArraySource(track)))
        assertEquals("An evening talk", tags.title)
        assertEquals("The speaker", tags.artist)
        assertEquals(null, tags.album)
        // The audio itself is the staged file's, byte for byte.
        assertEquals(TinyMp4.audioOf(staged), TinyMp4.audioOf(track))
    }

    @Test
    fun `a video without tags leaves the copied track as it is`() = runTest {
        val staged = TinyMp4.file()
        val video = FakeVideo(
            tags = { VideoTags(title = "  ", artist = null, album = null) },
            copy = { target, _ -> target.writeBytes(staged) },
        )
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, place, staging))

        assertContentEquals(staged, place.published.getValue("Evening talk.m4a"))
    }

    @Test
    fun `tags that cannot be read do not stop the import`() = runTest {
        val video = FakeVideo(tags = { throw IllegalArgumentException("no metadata") })
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, place, staging))

        assertContentEquals(sound, place.published.getValue("Evening talk.m4a"))
    }

    @Test
    fun `the name and the tags are asked for while the video still answers`() = runTest {
        // What the system lets the app read of a picked file can end while a long copy runs. The copy itself goes on
        // from the file it has open; the name and the tags are other questions to the same provider.
        var copying = false
        val staged = TinyMp4.file()
        val video = object : PickedVideo {
            override val fileName: String?
                get() = if (copying) null else "Evening talk.mp4"

            override fun tracks(): List<ContainerTrack> = listOf(ContainerTrack("audio/mp4a-latm"))

            override fun tags(): VideoTags =
                if (copying) throw SecurityException("no access to the video any more") else VideoTags(title = "An evening talk")

            override fun copyTrack(index: Int, target: File, checkActive: () -> Unit) {
                copying = true
                target.writeBytes(staged)
            }
        }
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(video, place, staging))

        val track = place.published.getValue("Evening talk.m4a")
        assertEquals("An evening talk", assertNotNull(TagCodecs.read(ByteArraySource(track))).title)
    }

    @Test
    fun `a video with no name of its own still becomes a track`() = runTest {
        val place = FakePlace()

        assertEquals(VideoAudioImportOutcome.IMPORTED, importAudioOfVideo(FakeVideo(fileName = null), place, staging))

        assertEquals(listOf("Video.m4a"), place.published.keys.toList())
    }
}

/** The smallest MP4 the tag codec reads: the audio first and the index after it, as a muxer writes them. */
private object TinyMp4 {
    private val samples = ByteArray(600) { (it * 3 + 1).toByte() }

    private fun be32(value: Int) =
        byteArrayOf((value ushr 24).toByte(), (value ushr 16).toByte(), (value ushr 8).toByte(), value.toByte())

    private fun leaf(type: String, payload: ByteArray) = be32(8 + payload.size) + type.encodeToByteArray() + payload

    private fun box(type: String, vararg children: ByteArray) = leaf(type, children.fold(ByteArray(0)) { all, child -> all + child })

    fun file(): ByteArray {
        val ftyp = leaf("ftyp", "M4A ".encodeToByteArray() + ByteArray(4) + "M4A mp42isom".encodeToByteArray())
        val mdat = leaf("mdat", samples)
        val stbl = box(
            "stbl",
            leaf("stsd", ByteArray(4) + be32(1) + leaf("mp4a", ByteArray(28))),
            leaf("stts", ByteArray(8)),
            leaf("stsz", ByteArray(12)),
            leaf("stco", ByteArray(4) + be32(1) + be32(ftyp.size + 8)),
        )
        val trak = box("trak", leaf("tkhd", ByteArray(84)), box("mdia", leaf("mdhd", ByteArray(24)), box("minf", stbl)))
        return ftyp + mdat + box("moov", leaf("mvhd", ByteArray(100)), trak)
    }

    /** The bytes of the `mdat` box of [file], found by walking its top-level boxes. */
    fun audioOf(file: ByteArray): List<Byte> {
        var offset = 0
        while (offset + 8 <= file.size) {
            val size = ((file[offset].toInt() and 0xFF) shl 24) or ((file[offset + 1].toInt() and 0xFF) shl 16) or
                ((file[offset + 2].toInt() and 0xFF) shl 8) or (file[offset + 3].toInt() and 0xFF)
            val type = String(file, offset + 4, 4, Charsets.ISO_8859_1)
            if (type == "mdat") return file.slice(offset + 8 until offset + size)
            offset += size
        }
        error("no mdat")
    }
}
