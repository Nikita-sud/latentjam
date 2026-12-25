/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.ByteSink
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TagEdits
import io.github.nikitasud.latentjam.library.tags.writeEditedCopy
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.io.RandomAccessFile

/** What the video's own container says the recording is; null or blank where it says nothing. */
internal class VideoTags(val title: String? = null, val artist: String? = null, val album: String? = null)

/** The video the listener picked, as the import reads it. Nothing here needs the platform, so tests stand in for it. */
internal interface PickedVideo {
    /** The file's name as its provider shows it; null when it gives none. */
    val fileName: String?

    /** Every track of the container, in its order. Throws when the file is no media container. */
    fun tracks(): List<ContainerTrack>

    fun tags(): VideoTags

    /**
     * Writes track [index], its samples as they are, into an MPEG-4 file at [target], which exists and is empty.
     * [checkActive] is called between samples and throws when the import was cancelled. Throws
     * [UnsupportedAudioException] when the samples turn out to be nothing such a file can hold.
     */
    fun copyTrack(index: Int, target: File, checkActive: () -> Unit)
}

/**
 * One track of a container: its MIME type, and whether its samples are [bareFrames], as an MPEG-4 file holds them
 * ([framesAreBare]). Samples that are not, copied as they are, make a file no player reads.
 */
internal class ContainerTrack(val mime: String?, val bareFrames: Boolean = true)

/**
 * Whether a track's samples are bare frames, by what the platform's reader says of the track: [adts] is the format's
 * "is-adts", 1 where every frame is behind a header of its own, as a transport or program stream (`.ts`, `.mpg`)
 * carries AAC; [cryptoMode] its "crypto-mode", above 0 for protected sound, and [namesKey] whether it names the key
 * of such sound ("crypto-key"). The codec's name is the same in all these cases.
 */
internal fun framesAreBare(adts: Int?, cryptoMode: Int?, namesKey: Boolean): Boolean =
    adts != 1 && (cryptoMode ?: 0) == 0 && !namesKey

/** The track's samples are nothing an `.m4a` can hold, which only reading them showed: encrypted samples. */
internal class UnsupportedAudioException(message: String) : IOException(message)

/** Where an imported track is put: the folder the library reads. */
internal interface ImportedAudioPlace {
    /** Starts a file named [fileName], or a free name next to it, that no one sees until it is published. */
    fun begin(fileName: String): PendingAudio
}

/** A track being written. Exactly one of [publish] and [discard] ends it. */
internal interface PendingAudio {
    fun output(): OutputStream

    /** Makes the written file a track of the library. */
    fun publish()

    /** Once published, where the file is: its `content:` row, or its path. Null when the place does not say. */
    val publishedAt: String? get() = null

    /** Removes what was written. Never throws. */
    fun discard()
}

/**
 * The audio codecs an `.m4a` made here may hold: AAC in all its profiles, which is what phones, cameras and nearly
 * every `.mp4` and `.mov` carry. The platform's muxer would also write AMR; Dolby, Opus, PCM and MP3 it refuses.
 */
private val M4A_AUDIO_MIMES = setOf("audio/mp4a-latm")

/** The track of a container whose sound is taken. */
internal sealed interface VideoAudioTrack {
    data class Found(val index: Int) : VideoAudioTrack

    /** The container has no audio track at all. */
    data object None : VideoAudioTrack

    /** It has audio, none of it bare frames in a codec of [M4A_AUDIO_MIMES]. */
    data object Unsupported : VideoAudioTrack
}

/** The first audio track of [tracks] an `.m4a` can hold. */
internal fun audioTrackToCopy(tracks: List<ContainerTrack>): VideoAudioTrack {
    val audio = tracks.withIndex().filter { it.value.mime?.startsWith("audio/", ignoreCase = true) == true }
    if (audio.isEmpty()) return VideoAudioTrack.None
    val fitting = audio.firstOrNull { it.value.bareFrames && it.value.mime?.lowercase() in M4A_AUDIO_MIMES }
        ?: return VideoAudioTrack.Unsupported
    return VideoAudioTrack.Found(fitting.index)
}

/**
 * Whether a copy that ran from a sample at [firstSampleUs] to one starting at [lastSampleUs] stopped before the end
 * of a track its container declares [declaredUs] long (null where it declares none).
 *
 * The platform's reader reports the end of a track and a failure of what it reads from (a provider whose download
 * broke off, a drive that was pulled) in the same way, so the declared length is what tells them apart, where it is
 * the track's own ([declaredLengthIsTheTracks]). A whole track ends one frame before it, a quarter of a second at the
 * longest frame AAC has; [COPY_END_SLACK_US] is several times that, for containers that count an encoder's lead-in or
 * round their lengths, and far below any cut worth the name.
 *
 * A video whose start was trimmed away keeps the sound of that start, and readers count it differently: from the
 * first sample, or from the trim with the hidden samples before zero. What was copied before zero counts as copied,
 * so a whole copy is whole whichever way the reader counts and whichever length it declares.
 */
internal fun copyEndedEarly(firstSampleUs: Long, lastSampleUs: Long, declaredUs: Long?): Boolean {
    if (declaredUs == null || declaredUs <= 0) return false
    val reached = lastSampleUs - minOf(firstSampleUs, 0L)
    return declaredUs - reached > COPY_END_SLACK_US
}

private const val COPY_END_SLACK_US = 2_000_000L

/**
 * Whether the length the platform declares for a track of this file is that track's own, which is what
 * [copyEndedEarly] needs: [reader] is the name the platform gives its reader of the file (null before Android 8,
 * which names none), [head] the file's first bytes.
 *
 * The platform's MPEG-4 reader (`.mp4`, `.m4v`, `.mov`, `.3gp`) declares for each track what that track's own header
 * says. Its Matroska reader declares the length of the whole file for every track: a video whose sound ends before
 * its picture, which is an ordinary file, would be taken for a cut-short copy. So only the MPEG-4 reader is believed,
 * and any other, one a phone's maker put in its place included, is not: such a file's sound is copied as far as it
 * reads. Where the reader has no name, the file is MPEG-4 by its own first box.
 */
internal fun declaredLengthIsTheTracks(reader: String?, head: ByteArray): Boolean =
    if (reader != null) reader == MPEG4_READER else startsAsMpeg4(head)

private const val MPEG4_READER = "MPEG4Extractor"

/** The boxes an MPEG-4 or QuickTime file begins with: its type in bytes 4 to 8, after the box's size. */
private val MPEG4_FIRST_BOXES = setOf("ftyp", "moov", "mdat", "free", "skip", "wide", "pnot")

private fun startsAsMpeg4(head: ByteArray): Boolean =
    head.size >= 8 && String(head, 4, 4, Charsets.ISO_8859_1) in MPEG4_FIRST_BOXES

/**
 * Takes the sound of [video] into [place] as one `.m4a`, without decoding it.
 *
 * The track is first copied into a file of [stagingDirectory], which is private to the app: the platform's muxer
 * wants a file it can seek in, and the staged file is where the video's title, artist and album are added on the
 * way to the library's folder. Only a complete file is published; a failure or a cancellation at any point removes
 * the staged file and discards what [place] had begun, so the library never shows half a track.
 */
internal suspend fun importAudioOfVideo(
    video: PickedVideo,
    place: ImportedAudioPlace,
    stagingDirectory: File,
    /** Told where the track is ([PendingAudio.publishedAt]) once it is published. */
    onPublished: (String) -> Unit = {},
): VideoAudioImportOutcome {
    val context = currentCoroutineContext()
    val checkActive = { context.ensureActive() }
    // One import runs at a time, so a staged file that is here now is of one the process did not survive.
    stagingDirectory.listFiles { file -> file.name.startsWith(STAGED_PREFIX) && file.name.endsWith(STAGED_SUFFIX) }
        ?.forEach { it.delete() }
    val index = try {
        when (val track = audioTrackToCopy(video.tracks())) {
            VideoAudioTrack.None -> return VideoAudioImportOutcome.NO_AUDIO
            VideoAudioTrack.Unsupported -> return VideoAudioImportOutcome.UNSUPPORTED_AUDIO
            is VideoAudioTrack.Found -> track.index
        }
    } catch (failure: Exception) {
        println("VideoAudioImport: the picked file could not be read as a video: $failure")
        return VideoAudioImportOutcome.FAILED
    }
    var staged: File? = null
    var pending: PendingAudio? = null
    var published = false
    try {
        // Asked before the copy: what the system lets the app read of the picked file can end while a long copy
        // runs, and the copy alone goes on then, from the file it has open.
        val name = audioFileNameOfVideo(video.fileName)
        val edits = try {
            video.tags().asEdits()
        } catch (failure: Exception) {
            // The sound is what was asked for; without tags the track goes by the video's name.
            println("VideoAudioImport: the video's tags could not be read: $failure")
            TagEdits()
        }
        stagingDirectory.mkdirs()
        val file = File.createTempFile(STAGED_PREFIX, STAGED_SUFFIX, stagingDirectory).also { staged = it }
        video.copyTrack(index, file, checkActive)
        checkActive()
        if (file.length() <= 0L) throw IOException("the copy wrote no audio")
        val track = place.begin(name).also { pending = it }
        track.output().use { output -> writeTagged(file, edits, output, checkActive) }
        checkActive()
        track.publish()
        published = true
        track.publishedAt?.let(onPublished)
        return VideoAudioImportOutcome.IMPORTED
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: UnsupportedAudioException) {
        return VideoAudioImportOutcome.UNSUPPORTED_AUDIO
    } catch (failure: Exception) {
        // The failure's kind only: a message can carry the name of the listener's file.
        println("VideoAudioImport: failed with ${failure::class.simpleName}")
        return VideoAudioImportOutcome.FAILED
    } finally {
        // Whatever ended the import, an error that is no exception included: only a published track stays.
        if (!published) pending?.discard()
        staged?.delete()
    }
}

private fun VideoTags.asEdits(): TagEdits = TagEdits(
    title = title?.trim()?.ifEmpty { null },
    artist = artist?.trim()?.ifEmpty { null },
    album = album?.trim()?.ifEmpty { null },
)

/** [staged] with [edits] written into it, or as it is when it has none or its container takes none. */
private fun writeTagged(staged: File, edits: TagEdits, output: OutputStream, checkActive: () -> Unit) {
    RandomAccessFile(staged, "r").use { file ->
        val source = FileSource(file)
        val sink = object : ByteSink {
            override fun write(bytes: ByteArray, offset: Int, count: Int) {
                checkActive()
                output.write(bytes, offset, count)
            }
        }
        if (edits.isEmpty || !writeEditedCopy(source, edits, sink)) {
            var position = 0L
            while (position < source.length) {
                val count = minOf(COPY_CHUNK_BYTES.toLong(), source.length - position).toInt()
                val chunk = source.read(position, count) ?: throw IOException("the staged file ended early")
                sink.write(chunk)
                position += count
            }
        }
    }
    output.flush()
}

private class FileSource(private val file: RandomAccessFile) : RandomAccessSource {
    override val length: Long = file.length()

    override fun read(offset: Long, count: Int): ByteArray? {
        if (offset < 0 || count < 0 || offset + count > length) return null
        val bytes = ByteArray(count)
        file.seek(offset)
        file.readFully(bytes)
        return bytes
    }
}

private const val COPY_CHUNK_BYTES = 256 * 1024
private const val STAGED_PREFIX = "video-audio-"
private const val STAGED_SUFFIX = ".m4a"

/**
 * The library's folder before Android 10, where an app writes its files itself: [folder] is a directory of the app's
 * own on shared storage, which needs no permission and which the system's media scanner reads like any other.
 * (From Android 10 the track goes through MediaStore into `Music/LatentJam` instead.)
 *
 * The track is written under a name no scanner takes for audio and renamed when it is complete. A name that is
 * taken, at the start or by the time the track is written, is left to the file that has it: this one becomes
 * "name (2)", "name (3)" and so on. [index] is told the finished file, and returns when the media scanner has it or
 * has taken too long; it never throws.
 */
internal class AppMediaFolderPlace(
    private val folder: File?,
    private val index: (File) -> Unit,
) : ImportedAudioPlace {
    override fun begin(fileName: String): PendingAudio {
        val directory = folder ?: throw IOException("no shared storage")
        if (!directory.isDirectory && !directory.mkdirs() && !directory.isDirectory) {
            throw IOException("the folder for imported tracks could not be made")
        }
        // An unfinished track not written to for this long is of an import the process did not survive. A newer one
        // may be another writer's: a video's sound and a file added to the library can be on their way at once.
        val stale = System.currentTimeMillis() - STALE_PARTIAL_MS
        directory.listFiles { file -> file.name.endsWith(PARTIAL_SUFFIX) && file.lastModified() < stale }?.forEach { it.delete() }
        // Not named after the track: a name as long as a file name may be would leave no room for the suffix.
        val partial = File(directory, "${java.util.UUID.randomUUID()}$PARTIAL_SUFFIX")
        return object : PendingAudio {
            override fun output(): OutputStream = java.io.FileOutputStream(partial)

            override var publishedAt: String? = null
                private set

            override fun publish() {
                for (attempt in 1..MAX_NAME_ATTEMPTS) {
                    val target = File(directory, numberedName(fileName, attempt))
                    // Creating the file is what claims the name: two writers cannot both be told it was free.
                    if (!target.createNewFile()) continue
                    if (!partial.renameTo(target)) {
                        target.delete()
                        throw IOException("the track could not be moved into place")
                    }
                    publishedAt = target.path
                    index(target)
                    return
                }
                throw IOException("no free name for the track")
            }

            override fun discard() {
                partial.delete()
            }
        }
    }
}

/** [name] itself, then " (2)", " (3)" before its extension. */
private fun numberedName(name: String, attempt: Int): String {
    if (attempt <= 1) return name
    val dot = name.lastIndexOf('.')
    return if (dot > 0) name.substring(0, dot) + " ($attempt)" + name.substring(dot) else "$name ($attempt)"
}

private const val PARTIAL_SUFFIX = ".partial"
private const val STALE_PARTIAL_MS = 10 * 60_000L
private const val MAX_NAME_ATTEMPTS = 100
