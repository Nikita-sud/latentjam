/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

/**
 * The sound of one video the listener picked, kept as a track.
 *
 * LatentJam does not look for videos on the device and asks for no access to them: the listener picks a file in the
 * system's picker, and its audio track is copied, as it is, into an `.m4a` that is an ordinary track from then on.
 */

/** What taking the sound of one picked video came to. */
internal enum class VideoAudioImportOutcome {
    /** The track is in the library's folder. */
    IMPORTED,

    /** The file has no audio track. */
    NO_AUDIO,

    /** It has one, in a codec an `.m4a` cannot hold. */
    UNSUPPORTED_AUDIO,

    /** The file could not be read as a video, or the track could not be written. */
    FAILED,
}

/** Longest name, without its extension, a track made from a video gets. */
internal const val VIDEO_AUDIO_NAME_LENGTH: Int = 100

/**
 * And the most bytes of UTF-8 that name may take. A file name holds 255 bytes on the file systems of a phone, whatever
 * the script: of those the extension takes 4, a number for a taken name (" (100)") 6, and what MediaStore puts
 * before the name of a file still being written 20. 200 leaves room beside that, and is the whole
 * [VIDEO_AUDIO_NAME_LENGTH] for every script of one or two bytes a character.
 */
internal const val VIDEO_AUDIO_NAME_BYTES: Int = 200

private const val VIDEO_AUDIO_FALLBACK_NAME = "Video"
private const val VIDEO_AUDIO_EXTENSION = ".m4a"
private const val MAX_EXTENSION_LENGTH = 5

/**
 * The containers whose sound an import takes, MPEG-4 and QuickTime, under every name the system knows them by;
 * anything else is copied as the audio file it is. The iOS picker offers files by type, so a name of those types
 * that is missing here would be a movie moved into the library's folder whole, and never listed.
 */
private val VIDEO_EXTENSIONS = setOf("mp4", "mpg4", "m4v", "mov", "qt")

/** Whether [fileName] is named as a video ([VIDEO_EXTENSIONS]). */
internal fun isVideoFileName(fileName: String?): Boolean {
    val dot = fileName?.lastIndexOf('.') ?: return false
    return dot > 0 && fileName.substring(dot + 1).lowercase() in VIDEO_EXTENSIONS
}

/**
 * The file name of the track made from the video [videoName]: the video's own name with `.m4a` for its extension,
 * so that a track without a title tag is listed under the name the listener knows the video by.
 *
 * The name comes from another app's provider, so nothing is assumed of it: a path keeps its last part, characters a
 * file name cannot hold become `_`, dots and spaces at either end go (a leading dot would hide the file from the
 * media scanner), and what is left is cut to [VIDEO_AUDIO_NAME_LENGTH] characters and [VIDEO_AUDIO_NAME_BYTES]
 * bytes. A name with nothing left is "Video".
 */
internal fun audioFileNameOfVideo(videoName: String?): String {
    val last = videoName.orEmpty().substringAfterLast('/')
    val dot = last.lastIndexOf('.')
    val extension = if (dot >= 0) last.substring(dot + 1) else ""
    val isExtension = extension.length in 1..MAX_EXTENSION_LENGTH &&
        extension.all(Char::isLetterOrDigit) && extension.any(Char::isLetter)
    val stem = if (isExtension) last.substring(0, dot) else last
    val clean = buildString(stem.length) {
        for (char in stem) append(if (char < ' ' || char == '\u007F' || char in FORBIDDEN_NAME_CHARACTERS) '_' else char)
    }.trim { it == '.' || it.isWhitespace() }
    var cut = clean.take(VIDEO_AUDIO_NAME_LENGTH)
    if (cut.isNotEmpty() && cut.last().isHighSurrogate()) cut = cut.dropLast(1)
    cut = cut.substring(0, lengthWithinUtf8Bytes(cut, VIDEO_AUDIO_NAME_BYTES)).trimEnd { it == '.' || it.isWhitespace() }
    return cut.ifEmpty { VIDEO_AUDIO_FALLBACK_NAME } + VIDEO_AUDIO_EXTENSION
}

/** How much of [text], in whole characters from its start, takes no more than [limit] bytes as UTF-8. */
private fun lengthWithinUtf8Bytes(text: String, limit: Int): Int {
    var bytes = 0
    var index = 0
    while (index < text.length) {
        val char = text[index]
        val pair = char.isHighSurrogate() && index + 1 < text.length && text[index + 1].isLowSurrogate()
        val size = when {
            pair -> 4
            char.code < 0x80 -> 1
            char.code < 0x800 -> 2
            else -> 3
        }
        if (bytes + size > limit) break
        bytes += size
        index += if (pair) 2 else 1
    }
    return index
}

/** What FAT, and with it Android's shared storage, refuses in a file name. */
private const val FORBIDDEN_NAME_CHARACTERS = "\\/:*?\"<>|"

/**
 * Whether Settings offers "Import audio from a video". Android does. iOS has no row of its own: its "Import music"
 * picker takes videos too and keeps their sound.
 */
internal expect val videoAudioImportAvailable: Boolean

/** The import as the row that starts it holds it: [pick] opens the system's picker, [cancel] stops a copy that is [busy]. */
internal class VideoAudioImporter(
    val busy: Boolean,
    val pick: () -> Unit,
    val cancel: () -> Unit,
)

/** The import of one picked video's sound, for the row that starts it. How it ends is told to [VideoAudioImportOutcomes]. */
@androidx.compose.runtime.Composable
internal expect fun rememberVideoAudioImporter(): VideoAudioImporter

/**
 * Tells [onOutcome] how each import ended, except one the listener cancelled.
 *
 * It is apart from the row that starts an import because a copy goes on after the listener has left that row: its
 * end is heard wherever this is composed, and an import that ended while nothing composed it is told to the next
 * that does.
 */
@androidx.compose.runtime.Composable
internal expect fun VideoAudioImportOutcomes(onOutcome: (VideoAudioImportOutcome) -> Unit)
