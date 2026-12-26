/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.library.isListedAudioFile
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.ObjCObjectVar
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.alloc
import kotlinx.cinterop.memScoped
import kotlinx.cinterop.ptr
import kotlinx.cinterop.readValue
import kotlinx.cinterop.usePinned
import kotlinx.cinterop.value
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import platform.AVFoundation.AVAssetExportPresetPassthrough
import platform.AVFoundation.AVAssetExportSession
import platform.AVFoundation.AVAssetExportSessionStatusCompleted
import platform.AVFoundation.AVAssetTrack
import platform.AVFoundation.AVFileTypeAppleM4A
import platform.AVFoundation.AVMediaTypeAudio
import platform.AVFoundation.AVMetadataCommonKeyAlbumName
import platform.AVFoundation.AVMetadataCommonKeyArtist
import platform.AVFoundation.AVMetadataCommonKeyTitle
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataAlbum
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataArtist
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataSongName
import platform.AVFoundation.AVMetadataItem
import platform.AVFoundation.AVMutableMetadataItem
import platform.AVFoundation.commonKey
import platform.AVFoundation.stringValue
import platform.AVFoundation.AVMutableComposition
import platform.AVFoundation.AVURLAsset
import platform.AVFoundation.addMutableTrackWithMediaType
import platform.AVFoundation.metadata
import platform.AVFoundation.timeRange
import platform.AVFoundation.tracksWithMediaType
import platform.CoreMedia.kCMPersistentTrackID_Invalid
import platform.CoreMedia.kCMTimeZero
import platform.Foundation.NSDate
import platform.Foundation.NSDocumentDirectory
import platform.Foundation.NSError
import platform.Foundation.NSFileCreationDate
import platform.Foundation.NSFileManager
import platform.Foundation.NSFileModificationDate
import platform.Foundation.NSFileSize
import platform.Foundation.NSNumber
import platform.Foundation.NSSearchPathForDirectoriesInDomains
import platform.Foundation.NSString
import platform.Foundation.create
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUUID
import platform.Foundation.NSUserDomainMask
import platform.Foundation.timeIntervalSince1970
import platform.UIKit.UIApplication
import platform.UIKit.UIDocumentPickerDelegateProtocol
import platform.UIKit.UIDocumentPickerViewController
import platform.UniformTypeIdentifiers.UTType
import platform.UniformTypeIdentifiers.UTTypeAudio
import platform.UniformTypeIdentifiers.UTTypeMPEG4Movie
import platform.UniformTypeIdentifiers.UTTypeQuickTimeMovie
import platform.darwin.DISPATCH_TIME_NOW
import platform.darwin.NSEC_PER_SEC
import platform.darwin.NSObject
import platform.darwin.dispatch_semaphore_create
import platform.darwin.dispatch_semaphore_signal
import platform.darwin.dispatch_semaphore_wait
import platform.darwin.dispatch_time
import platform.posix.EINTR
import platform.posix.O_RDONLY
import platform.posix.errno
import platform.posix.pread
import platform.posix.close as posixClose
import platform.posix.open as posixOpen

internal actual val audioImportAvailable: Boolean = true

@OptIn(ExperimentalForeignApi::class)
@Composable
internal actual fun rememberAudioImporter(
    onResult: (AudioImportResult) -> Unit,
): () -> Unit {
    val scope = rememberCoroutineScope()
    val currentOnResult = rememberUpdatedState(onResult)
    val delegate = remember {
        AudioPickerDelegate { urls ->
            scope.launch {
                val result = withContext(Dispatchers.Default) { copyIntoDocuments(urls) }
                currentOnResult.value(AppGraph.library.showImported(result))
            }
        }
    }

    return remember(delegate) {
        {
            val picker = UIDocumentPickerViewController(
                forOpeningContentTypes = PICKED_CONTENT_TYPES,
                asCopy = true,
            ).apply {
                allowsMultipleSelection = true
                this.delegate = delegate
            }
            UIApplication.sharedApplication.keyWindow?.rootViewController
                ?.presentViewController(picker, true, null)
        }
    }
}

@OptIn(ExperimentalForeignApi::class)
private class AudioPickerDelegate(
    private val onPicked: (List<NSURL>) -> Unit,
) : NSObject(), UIDocumentPickerDelegateProtocol {

    override fun documentPicker(
        controller: UIDocumentPickerViewController,
        didPickDocumentsAtURLs: List<*>,
    ) {
        onPicked(didPickDocumentsAtURLs.mapNotNull { it as? NSURL })
    }
}

@OptIn(ExperimentalForeignApi::class)
private fun copyIntoDocuments(urls: List<NSURL>): AudioImportResult {
    val documents = NSSearchPathForDirectoriesInDomains(
        NSDocumentDirectory,
        NSUserDomainMask,
        true,
    ).firstOrNull() as? String ?: return AudioImportResult(0, 0, urls.size)
    val manager = NSFileManager.defaultManager
    val destinationPath = "$documents/$IMPORTED_DIRECTORY"
    manager.createDirectoryAtPath(
        destinationPath,
        withIntermediateDirectories = true,
        attributes = null,
        error = null,
    )
    runCatching { sweepStaleImportPartials(destinationPath) }
    val destinationDirectory = NSURL.fileURLWithPath(destinationPath, isDirectory = true)
    var imported = 0
    var skipped = 0
    var failed = 0
    val importedIds = linkedSetOf<String>()
    val presentIds = linkedSetOf<String>()

    // With `asCopy` the picker hands over private copies in this app's temporary directory, and nothing removes them
    // for the app: kept, every imported file was on the phone twice. Only a file really in there is consumed.
    val temporary = NSURL.fileURLWithPath(NSTemporaryDirectory(), isDirectory = true).URLByResolvingSymlinksInPath?.path
    urls.forEach { source ->
        val pickersCopy = isInsideDirectory(source.URLByResolvingSymlinksInPath?.path, temporary)
        // The library's id of a file is its path under Documents.
        var id: String? = null
        val onPlace = { name: String -> id = "$IMPORTED_DIRECTORY/$name" }
        val outcome = if (isVideoFileName(source.lastPathComponent)) {
            importSoundOfVideo(manager, destinationDirectory, source, consumeSource = pickersCopy, onPlace = onPlace)
        } else {
            importOne(manager, destinationDirectory, source, consumeSource = pickersCopy, onPlace = onPlace)
        }
        when (outcome) {
            ImportOutcome.IMPORTED -> {
                imported += 1
                id?.let { importedIds += it }
            }
            ImportOutcome.ALREADY_PRESENT -> {
                skipped += 1
                id?.let { presentIds += it }
            }
            ImportOutcome.FAILED -> failed += 1
        }
    }
    // Counts only: imported file names are user content and do not belong in device logs.
    println("IOS_IMPORT: imported=$imported skipped=$skipped failed=$failed")
    return AudioImportResult(imported, skipped, failed, importedIds, presentIds)
}

/** What one picked file did, i.e. which counter of [AudioImportResult] it feeds. */
internal enum class ImportOutcome { IMPORTED, ALREADY_PRESENT, FAILED }

/**
 * Copies one picked file into `Documents/Imported`.
 *
 * A name that is already taken is no longer an automatic skip, which used to lose files two ways.
 * A file that already holds exactly this source is still reported as skipped, but one that holds
 * anything else keeps its name while this source lands under a Finder-style " (2)" name.
 * A shorter matching prefix can be a complete trimmed MP3, so it never proves an interrupted import.
 * Even empty existing files are preserved; only the unique temporary copy made by this import may
 * be removed on failure.
 *
 * With [consumeSource] the source is the picker's private copy: it is moved into place rather than
 * copied, and whatever the outcome it is gone afterwards.
 *
 * [onPlace] is told the name the song has in the folder, whether placed now or found there; a failure tells nothing.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun importOne(
    manager: NSFileManager,
    destinationDirectory: NSURL,
    source: NSURL,
    consumeSource: Boolean = false,
    onPlace: (String) -> Unit = {},
): ImportOutcome = try {
    placeOne(manager, destinationDirectory, source, consumeSource, onPlace)
} finally {
    if (consumeSource) source.path?.let { if (manager.fileExistsAtPath(it)) manager.removeItemAtPath(it, null) }
}

/**
 * Takes the sound of the picked video [source] into `Documents/Imported` as an `.m4a` named after it (issue #44).
 *
 * The audio track is exported as it is, not encoded again, into a directory of this import's own under the app's
 * temporary one, and the result is then placed like any picked audio file by [importOne]. A video with no audio
 * track, or with sound an `.m4a` cannot hold, fails and leaves nothing. With [consumeSource] the video is the
 * picker's private copy and is gone afterwards, whatever the outcome.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun importSoundOfVideo(
    manager: NSFileManager,
    destinationDirectory: NSURL,
    source: NSURL,
    consumeSource: Boolean = false,
    onPlace: (String) -> Unit = {},
): ImportOutcome = try {
    val staging = NSTemporaryDirectory().trimEnd('/') + "/latentjam-video-audio-${NSUUID().UUIDString}"
    try {
        val staged = NSURL.fileURLWithPath("$staging/${audioFileNameOfVideo(source.lastPathComponent)}")
        if (
            manager.createDirectoryAtPath(staging, withIntermediateDirectories = true, attributes = null, error = null) &&
            exportAudioTrack(source, staged)
        ) {
            importOne(manager, destinationDirectory, staged, consumeSource = true, onPlace = onPlace)
        } else {
            ImportOutcome.FAILED
        }
    } finally {
        manager.removeItemAtPath(staging, null)
    }
} finally {
    if (consumeSource) source.path?.let { if (manager.fileExistsAtPath(it)) manager.removeItemAtPath(it, null) }
}

/**
 * Writes the first audio track of the video at [source] to [target] as an `.m4a`, its samples passed through
 * unchanged; false when there is no such track or the export does not complete.
 *
 * A session over the video itself would have to put its picture into a file type that holds none, so the audio
 * track goes into a composition of its own first. Of the video's metadata the session is handed [trackTagsOf] and
 * nothing else. The call returns when the export has ended: it runs on the importer's background thread, like the
 * copies beside it.
 */
@OptIn(ExperimentalForeignApi::class)
private fun exportAudioTrack(source: NSURL, target: NSURL): Boolean {
    val asset = AVURLAsset(source, null)
    val audio = asset.tracksWithMediaType(AVMediaTypeAudio).firstOrNull() as? AVAssetTrack
    if (audio == null) {
        println("IOS_IMPORT: the picked video has no audio track")
        return false
    }
    val composition = AVMutableComposition()
    val track = composition.addMutableTrackWithMediaType(AVMediaTypeAudio, kCMPersistentTrackID_Invalid)
    if (track == null || !track.insertTimeRange(audio.timeRange, ofTrack = audio, atTime = kCMTimeZero.readValue(), error = null)) {
        println("IOS_IMPORT: the video's audio track could not be read")
        return false
    }
    val session = AVAssetExportSession(asset = composition, presetName = AVAssetExportPresetPassthrough)
    session.outputURL = target
    session.outputFileType = AVFileTypeAppleM4A
    session.metadata = trackTagsOf(asset)
    val done = dispatch_semaphore_create(0)
    session.exportAsynchronouslyWithCompletionHandler { dispatch_semaphore_signal(done) }
    // Copying samples is bounded by reading the file. An export that says nothing for this long is stuck, and
    // without a limit it would hold every later import behind it.
    val deadline = dispatch_time(DISPATCH_TIME_NOW, EXPORT_WAIT_SECONDS * NSEC_PER_SEC.toLong())
    if (dispatch_semaphore_wait(done, deadline) != 0L) {
        session.cancelExport()
        println("IOS_IMPORT: audio export did not end in $EXPORT_WAIT_SECONDS s")
        return false
    }
    val completed = session.status == AVAssetExportSessionStatusCompleted
    // The reason only: a path would put the listener's file name into the device log.
    if (!completed) println("IOS_IMPORT: audio export failed: ${session.error?.localizedDescription ?: "unknown error"}")
    return completed
}

/**
 * What of the video's metadata becomes the track's tags: its title, artist and album, where it has them, written the
 * way an `.m4a` holds them whatever way the video did.
 *
 * Not the video's metadata as it is. A camera also writes where, when and with what a video was recorded, and the
 * export carries all it is handed: the place of the recording ended up in the track, which, unlike the video, is a
 * thing the listener passes on as music.
 */
@OptIn(BetaInteropApi::class)
private fun trackTagsOf(asset: AVURLAsset): List<AVMetadataItem> {
    val source = asset.metadata.mapNotNull { it as? AVMetadataItem }
    return TRACK_TAGS.mapNotNull { (commonKey, identifier) ->
        val text = source.firstOrNull { it.commonKey == commonKey }?.stringValue?.trim()
        if (text.isNullOrEmpty()) return@mapNotNull null
        AVMutableMetadataItem().apply {
            setIdentifier(identifier)
            setValue(NSString.create(string = text))
        }
    }
}

/** The video's common tags a track keeps, each with the iTunes tag it is written as. */
private val TRACK_TAGS = listOf(
    AVMetadataCommonKeyTitle to AVMetadataIdentifieriTunesMetadataSongName,
    AVMetadataCommonKeyArtist to AVMetadataIdentifieriTunesMetadataArtist,
    AVMetadataCommonKeyAlbumName to AVMetadataIdentifieriTunesMetadataAlbum,
)

@OptIn(ExperimentalForeignApi::class)
private fun placeOne(
    manager: NSFileManager,
    destinationDirectory: NSURL,
    source: NSURL,
    moveSource: Boolean,
    onPlace: (String) -> Unit,
): ImportOutcome {
    val sourcePath = source.path
    val name = source.lastPathComponent
    val sourceSize = sourcePath?.let { fileSize(manager, it) }
    if (sourcePath == null || name == null || sourceSize == null || sourceSize <= 0L) {
        println("IOS_IMPORT: picked item is not a readable, non-empty file")
        return ImportOutcome.FAILED
    }
    // The picker offers every kind of audio file. One the library does not list would take its space unseen.
    if (!isListedAudioFile(name)) {
        println("IOS_IMPORT: picked item is of a kind the library does not list")
        return ImportOutcome.FAILED
    }

    var destinationPath: String? = null
    var destinationName: String = name
    for (attempt in 1..MAX_NAME_ATTEMPTS) {
        destinationName = nameOfAttempt(name, attempt)
        val candidate = destinationDirectory
            .URLByAppendingPathComponent(destinationName)
            ?.path
        if (candidate == null) break
        if (!manager.fileExistsAtPath(candidate)) {
            destinationPath = candidate
            break
        }
        val existingSize = fileSize(manager, candidate)
        when {
            // The complete file is already here: the import is a no-op, as it always was.
            existingSize == sourceSize && hasEqualPrefix(candidate, sourcePath, sourceSize) -> {
                onPlace(destinationName)
                return ImportOutcome.ALREADY_PRESENT
            }

            // A different file owns this name. Leave it alone and try " (2)", " (3)", ...
            else -> Unit
        }
    }

    val target = destinationPath
    if (target == null) {
        println("IOS_IMPORT: no free name for a picked file after $MAX_NAME_ATTEMPTS attempts")
        return ImportOutcome.FAILED
    }
    return copyAtomically(manager, source, target, moveSource)
        .also { if (it == ImportOutcome.IMPORTED) onPlace(destinationName) }
}

/**
 * Stages a complete copy beside the destination and moves it without replacing an existing file.
 * A unique temporary name keeps concurrent imports and remnants of earlier imports independent.
 * If another writer takes the destination after the name check, the move fails and preserves it.
 * With [moveSource] the source itself is staged (a rename inside the container), so the file is never
 * on disk twice; when that is refused it is copied as before.
 */
@OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)
private fun copyAtomically(
    manager: NSFileManager,
    source: NSURL,
    destinationPath: String,
    moveSource: Boolean,
): ImportOutcome {
    val parentDir = destinationPath.substringBeforeLast('/')
    val partialPath = "$parentDir/.${NSUUID().UUIDString}$PARTIAL_SUFFIX"
    var failure: String? = null
    val moved = moveSource && manager.moveItemAtURL(source, NSURL.fileURLWithPath(partialPath), null)
    // A move that gave up half way may have left a piece under the staging name.
    if (moveSource && !moved) manager.removeItemAtPath(partialPath, null)
    val copied = moved || memScoped {
        val error = alloc<ObjCObjectVar<NSError?>>()
        error.value = null
        val ok = manager.copyItemAtURL(source, NSURL.fileURLWithPath(partialPath), error.ptr)
        if (!ok) failure = error.value?.localizedDescription
        ok
    }
    if (!copied) {
        manager.removeItemAtPath(partialPath, null)
        println("IOS_IMPORT: copy failed: ${failure ?: "unknown error"}")
        return ImportOutcome.FAILED
    }
    // The library shows this date as the day the song was added; a copy, and a move, keep the source's own. When it
    // cannot be set the song is imported all the same.
    manager.setAttributes(mapOf<Any?, Any?>(NSFileCreationDate to NSDate()), partialPath, null)
    if (!manager.moveItemAtPath(partialPath, destinationPath, null)) {
        manager.removeItemAtPath(partialPath, null)
        println("IOS_IMPORT: could not move the copy into place")
        return ImportOutcome.FAILED
    }
    return ImportOutcome.IMPORTED
}

/**
 * The [attempt]-th candidate name: the source name first, then Finder-style " (2)", " (3)"
 * insertions before the extension, which the library scanner keeps recognizing as audio.
 */
private fun nameOfAttempt(name: String, attempt: Int): String {
    if (attempt <= 1) return name
    val dot = name.lastIndexOf('.')
    return if (dot > 0) {
        name.substring(0, dot) + " ($attempt)" + name.substring(dot)
    } else {
        "$name ($attempt)"
    }
}

/** Size of [path] in bytes, or null when the item is absent or its attributes cannot be read. */
@OptIn(ExperimentalForeignApi::class)
private fun fileSize(manager: NSFileManager, path: String): Long? {
    val attributes = manager.attributesOfItemAtPath(path, null) ?: return null
    return (attributes.get(NSFileSize) as? NSNumber)?.longLongValue
}

/**
 * True when the first [byteCount] bytes of both files are equal. Both sides are read in bounded
 * chunks: an interrupted copy can be tens of megabytes, and so can a track whose name collides
 * with it. A file that cannot be read compares as different, which keeps the caller on the safe
 * "keep the existing file, import under another name" path.
 */
@OptIn(ExperimentalForeignApi::class)
private fun hasEqualPrefix(firstPath: String, secondPath: String, byteCount: Long): Boolean {
    if (byteCount <= 0L) return true
    val first = posixOpen(firstPath, O_RDONLY)
    if (first < 0) return false
    val second = posixOpen(secondPath, O_RDONLY)
    if (second < 0) {
        posixClose(first)
        return false
    }
    try {
        val firstChunk = ByteArray(COMPARE_CHUNK_BYTES)
        val secondChunk = ByteArray(COMPARE_CHUNK_BYTES)
        var offset = 0L
        while (offset < byteCount) {
            val length = minOf(COMPARE_CHUNK_BYTES.toLong(), byteCount - offset).toInt()
            if (!readExactly(first, firstChunk, length, offset)) return false
            if (!readExactly(second, secondChunk, length, offset)) return false
            for (index in 0 until length) {
                if (firstChunk[index] != secondChunk[index]) return false
            }
            offset += length
        }
        return true
    } finally {
        posixClose(first)
        posixClose(second)
    }
}

/** Reads [count] bytes at [offset], retrying [EINTR]; false on any short read. */
@OptIn(ExperimentalForeignApi::class)
private fun readExactly(fd: Int, buffer: ByteArray, count: Int, offset: Long): Boolean {
    buffer.usePinned { pinned ->
        var done = 0
        while (done < count) {
            val read = pread(fd, pinned.addressOf(done), (count - done).toULong(), offset + done)
            when {
                read > 0 -> done += read.toInt()
                read < 0 && errno == EINTR -> continue
                else -> return false
            }
        }
    }
    return true
}

private const val IMPORTED_DIRECTORY = "Imported"

/** How long one video's audio export may take before it is given up. */
private const val EXPORT_WAIT_SECONDS = 600L

/**
 * What the picker offers: audio files, and the video containers whose sound an import can keep ([isVideoFileName]).
 * Not every movie type: one the export cannot read would only be copied into the library's folder as it is.
 */
private val PICKED_CONTENT_TYPES: List<UTType> = listOfNotNull(
    UTTypeAudio,
    UTTypeMPEG4Movie,
    UTTypeQuickTimeMovie,
    UTType.typeWithFilenameExtension("m4v"),
)

/** Suffix of the in-flight copy: no audio extension matches it, so the scanner ignores it. */
private const val PARTIAL_SUFFIX = ".partial"
private const val STALE_PARTIAL_SECONDS = 3600.0

/**
 * Deletes staging `.partial` files left in [directory] by an import interrupted when the process was killed. Only
 * dot-prefixed `.partial` files older than [STALE_PARTIAL_SECONDS] are removed, so an active import is untouched.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun sweepStaleImportPartials(directory: String, nowSeconds: Double = NSDate().timeIntervalSince1970) {
    val manager = NSFileManager.defaultManager
    for (name in manager.contentsOfDirectoryAtPath(directory, null).orEmpty().filterIsInstance<String>()) {
        if (!name.startsWith(".") || !name.endsWith(PARTIAL_SUFFIX)) continue
        val path = "$directory/$name"
        val modified = (manager.attributesOfItemAtPath(path, null)?.get(NSFileModificationDate) as? NSDate)
            ?.timeIntervalSince1970 ?: continue
        if (nowSeconds - modified > STALE_PARTIAL_SECONDS) manager.removeItemAtPath(path, null)
    }
}

/** Names tried before a picked file is reported as failed instead of looping forever. */
private const val MAX_NAME_ATTEMPTS = 100

/** Bytes compared per read; bounds what a large collision or remnant costs in memory. */
private const val COMPARE_CHUNK_BYTES = 64 * 1024
