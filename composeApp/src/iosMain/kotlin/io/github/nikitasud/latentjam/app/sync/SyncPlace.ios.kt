/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.app.AppGraph
import io.github.nikitasud.latentjam.history.PrivateLineFiles
import kotlin.concurrent.Volatile
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.BooleanVar
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.alloc
import kotlinx.cinterop.memScoped
import kotlinx.cinterop.ptr
import kotlinx.cinterop.usePinned
import kotlinx.cinterop.value
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.IO
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import platform.Foundation.NSData
import platform.Foundation.NSDate
import platform.Foundation.NSFileCoordinator
import platform.Foundation.NSFileCoordinatorWritingForDeleting
import platform.Foundation.NSFileManager
import platform.Foundation.NSFileModificationDate
import platform.Foundation.NSFileSize
import platform.Foundation.NSNumber
import platform.Foundation.NSURL
import platform.Foundation.NSURLBookmarkCreationMinimalBookmark
import platform.Foundation.base64EncodedStringWithOptions
import platform.Foundation.create
import platform.Foundation.timeIntervalSince1970
import platform.UIKit.UIApplication
import platform.UIKit.UIBackgroundTaskInvalid
import platform.UIKit.UIDevice
import platform.UIKit.UIDocumentPickerDelegateProtocol
import platform.UIKit.UIDocumentPickerViewController
import platform.UniformTypeIdentifiers.UTTypeFolder
import platform.darwin.NSObject
import platform.posix.fclose
import platform.posix.ferror
import platform.posix.fflush
import platform.posix.fileno
import platform.posix.fopen
import platform.posix.fread
import platform.posix.fsync
import platform.posix.fwrite
import platform.posix.remove
import platform.posix.rename

internal actual fun syncPlaceModule(): Module = module {
    single<SyncPlace> { IosSyncPlace(files = get()) }
}

/** The folder as a bookmark, which opens it again after a restart and follows it when it is moved. */
@OptIn(ExperimentalForeignApi::class)
internal class IosSyncPlace(private val files: PrivateLineFiles) : SyncPlace {
    /** The folder's name, then its bookmark. A short file, read once: whether sync is on must be known from the start. */
    @Volatile
    private var kept: List<String> = runBlocking { runCatching { files.read(FILE) }.getOrDefault(emptyList()) }.takeIf { it.size == 2 }.orEmpty()
    private val mutableChosen = MutableStateFlow(kept.firstOrNull())
    override val chosen: StateFlow<String?> = mutableChosen.asStateFlow()

    override val deviceName: String = UIDevice.currentDevice.model

    suspend fun choose(url: NSURL): Boolean {
        val opened = url.startAccessingSecurityScopedResource()
        try {
            keep(url) ?: return false
            return true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            return false
        } finally {
            if (opened) url.stopAccessingSecurityScopedResource()
        }
    }

    private suspend fun keep(url: NSURL): Unit? {
        val bookmark = url.bookmarkDataWithOptions(NSURLBookmarkCreationMinimalBookmark, null, null, null) ?: return null
        val name = url.lastPathComponent?.replace('\n', ' ') ?: "?"
        val lines = listOf(name, bookmark.base64EncodedStringWithOptions(0u))
        files.write(FILE, lines)
        kept = lines
        mutableChosen.value = name
        return Unit
    }

    /** The coordinator that may be waiting for the folder's app just now. */
    @Volatile
    var waiting: NSFileCoordinator? = null

    override fun stopWaiting() {
        waiting?.cancel()
    }

    // Its bookmark goes with it: a pass that is under way stays in its folder when another one is chosen.
    override fun folder(): SyncFolder? = kept.getOrNull(1)?.let { BookmarkedFolder(this, it) }

    override suspend fun forget() {
        kept = emptyList()
        mutableChosen.value = null
        // On a full disk it is on again after a restart; nothing is worth ending the app for.
        runCatching { files.write(FILE, emptyList()) }
    }

    /** Runs [work] with the folder of [mark] open. */
    @OptIn(BetaInteropApi::class)
    suspend fun <T> opened(mark: String, work: suspend (NSURL) -> T): T {
        val bookmark = NSData.create(base64EncodedString = mark, options = 0u)
            ?: throw SyncFolderException(SyncProblem.NO_ACCESS)
        var stale = false
        val url = memScoped {
            val isStale = alloc<BooleanVar>()
            NSURL.URLByResolvingBookmarkData(bookmark, 0u, null, isStale.ptr, null).also { stale = isStale.value }
        } ?: throw SyncFolderException(SyncProblem.FOLDER_MISSING)
        // False for a folder of the app's own too, which needs no opening: whether it can be used shows when it is.
        val opened = url.startAccessingSecurityScopedResource()
        try {
            if (stale && kept.getOrNull(1) == mark) runCatching { keep(url) }
            if (!NSFileManager.defaultManager.fileExistsAtPath(url.path.orEmpty())) {
                throw SyncFolderException(if (opened) SyncProblem.FOLDER_MISSING else SyncProblem.NO_ACCESS)
            }
            return work(url)
        } finally {
            if (opened) url.stopAccessingSecurityScopedResource()
        }
    }

    override suspend fun keepingAwake(work: suspend () -> Unit) = coroutineScope {
        val application = UIApplication.sharedApplication
        val job = Job(coroutineContext[Job])
        val open = MutableStateFlow(true)
        var task = UIBackgroundTaskInvalid
        fun end() {
            if (open.getAndUpdate { false } && task != UIBackgroundTaskInvalid) application.endBackgroundTask(task)
        }
        // Out of time, the work ends where it is: a file cut short is written again by the next pass. The task ends
        // here and now, for the work may be inside a call of the system that knows nothing of being cancelled.
        task = application.beginBackgroundTaskWithName("folder-sync") {
            job.cancel()
            waiting?.cancel()
            end()
        }
        try {
            withContext(job + Dispatchers.Default) { work() }
        } finally {
            job.cancel()
            end()
        }
    }

    private companion object {
        const val FILE = "sync_folder.txt"
    }
}

/**
 * Reads and writes under file coordination: the folder may belong to another app (Syncthing, iCloud Drive), which then
 * brings a file in before it is read and does not carry one off half written.
 */
@OptIn(ExperimentalForeignApi::class)
private class BookmarkedFolder(private val place: IosSyncPlace, private val mark: String) : SyncFolder {
    override suspend fun files(): List<SyncFolderFile> = guarded { folder ->
        val manager = NSFileManager.defaultManager
        val path = folder.path.orEmpty()
        val names = manager.contentsOfDirectoryAtPath(path, null) ?: throw SyncFolderException(SyncProblem.FAILED)
        names.mapNotNull { entry ->
            val name = entry as? String ?: return@mapNotNull null
            if (name.startsWith(".") && name.endsWith(CLOUD_ENDING)) {
                // Still in iCloud only. It is asked for, and read by a later pass.
                val real = name.drop(1).removeSuffix(CLOUD_ENDING)
                if (isOurs(real)) folder.URLByAppendingPathComponent(real)?.let { manager.startDownloadingUbiquitousItemAtURL(it, null) }
                return@mapNotNull null
            }
            if (!isOurs(name)) return@mapNotNull null
            val facts = manager.attributesOfItemAtPath("$path/$name", null) ?: return@mapNotNull null
            SyncFolderFile(
                name,
                (facts[NSFileSize] as? NSNumber)?.longLongValue ?: 0,
                ((facts[NSFileModificationDate] as? NSDate)?.timeIntervalSince1970 ?: 0.0).times(1000).toLong(),
            )
        }
    }

    /** With files that are in iCloud only, and what a death left beside them half written. */
    override suspend fun deleteAll(own: (name: String) -> Boolean) {
        fun entries(folder: NSURL) = NSFileManager.defaultManager.contentsOfDirectoryAtPath(folder.path.orEmpty(), null)
            ?.mapNotNull { it as? String } ?: throw SyncFolderException(SyncProblem.FAILED)

        fun nameOf(entry: String) = if (entry.startsWith(".")) entry.drop(1).removeSuffix(CLOUD_ENDING).removeSuffix(".tmp") else entry
        for (name in guarded { folder -> entries(folder).filter { !it.endsWith(".tmp") }.map(::nameOf).filter(own).distinct() }) delete(name)
        guarded { folder ->
            val left = entries(folder).filter { own(nameOf(it)) }
            left.filter { it.endsWith(".tmp") }.forEach { remove(folder.path + "/" + it) }
            if (left.any { !it.endsWith(".tmp") }) throw SyncFolderException(SyncProblem.FAILED)
        }
    }

    private fun isOurs(name: String) = SyncNames.deviceOfState(name) != null || SyncNames.deviceAndMonth(name) != null

    override suspend fun read(name: String, line: (String) -> Boolean) = guarded { folder ->
        coordinated(folder, name, { url, inside -> coordinateReadingItemAtURL(url, 0u, null) { inside(it) } }) { path ->
            val input = fopen(path, "rb") ?: throw SyncFolderException(SyncProblem.FAILED)
            try {
                val lines = SyncLines(line)
                val buffer = ByteArray(BUFFER_BYTES)
                while (true) {
                    val count = buffer.usePinned { fread(it.addressOf(0), 1u, BUFFER_BYTES.toULong(), input) }.toInt()
                    if (count == 0) {
                        if (ferror(input) != 0) throw SyncFolderException(SyncProblem.FAILED)
                        lines.end()
                        break
                    }
                    if (!lines.accept(buffer, count)) break
                }
            } finally {
                fclose(input)
            }
        }
    }

    override suspend fun write(name: String, lines: Sequence<String>) = guarded { folder ->
        coordinated(folder, name, { url, inside ->
            coordinateWritingItemAtURL(url, 0u, null) { inside(it) }
        }) { path ->
            // Beside it under a hidden name, then in its place at once: it is never seen cut short.
            val temporary = path.substringBeforeLast('/') + "/.$name.tmp"
            var replaced = false
            try {
                writeLines(temporary, lines)
                replaced = rename(temporary, path) == 0
                if (!replaced) throw SyncFolderException(SyncProblem.FAILED)
            } finally {
                if (!replaced) remove(temporary)
            }
        }
    }

    private fun writeLines(path: String, lines: Sequence<String>) {
        val output = fopen(path, "wb") ?: throw SyncFolderException(SyncProblem.FAILED)
        var whole = false
        try {
            val pending = StringBuilder()
            fun flush(): Boolean {
                if (pending.isEmpty()) return true
                val bytes = pending.toString().encodeToByteArray()
                pending.clear()
                return bytes.usePinned { fwrite(it.addressOf(0), 1u, bytes.size.toULong(), output) } == bytes.size.toULong()
            }
            whole = lines.all { line ->
                pending.append(line).append('\n')
                pending.length < BUFFER_BYTES || flush()
            } && flush() && fflush(output) == 0 && fsync(fileno(output)) == 0
        } finally {
            if (fclose(output) != 0) whole = false
        }
        if (!whole) throw SyncFolderException(SyncProblem.FAILED)
    }

    override suspend fun delete(name: String) = guarded { folder ->
        coordinated(folder, name, { url, inside ->
            coordinateWritingItemAtURL(url, NSFileCoordinatorWritingForDeleting, null) { inside(it) }
        }) { path ->
            // One that is in iCloud only may have nothing but its stand-in here, and goes with that.
            val standIn = path.substringBeforeLast('/') + "/.$name" + CLOUD_ENDING
            if (remove(path) != 0 && remove(standIn) != 0) throw SyncFolderException(SyncProblem.FAILED)
        }
    }

    /**
     * Runs [work] with the path [coordinate] grants. A provider that does not answer is given up after a while; once
     * [work] has begun, giving up has no effect on it. What [work] throws must not pass through the system's frames.
     */
    private suspend fun coordinated(
        folder: NSURL,
        name: String,
        coordinate: NSFileCoordinator.(NSURL, (NSURL?) -> Unit) -> Unit,
        work: (path: String) -> Unit,
    ) = coroutineScope {
        val url = folder.URLByAppendingPathComponent(name) ?: throw SyncFolderException(SyncProblem.FAILED)
        val coordinator = NSFileCoordinator(filePresenter = null)
        val watch = launch(Dispatchers.Default) {
            delay(PATIENCE_MS)
            coordinator.cancel()
        }
        place.waiting = coordinator
        var outcome: Result<Unit>? = null
        try {
            coordinator.coordinate(url) { granted -> outcome = runCatching { work(granted?.path ?: url.path.orEmpty()) } }
        } finally {
            place.waiting = null
            watch.cancel()
        }
        (outcome ?: throw SyncFolderException(SyncProblem.FAILED)).getOrThrow()
    }

    private suspend fun <T> guarded(work: suspend (NSURL) -> T): T = withContext(Dispatchers.IO) { place.opened(mark, work) }

    private companion object {
        const val BUFFER_BYTES = 64 * 1024
        const val PATIENCE_MS = 20_000L
        const val CLOUD_ENDING = ".icloud"
    }
}

@Composable
internal actual fun rememberSyncFolderPicker(onChosen: (usable: Boolean) -> Unit): () -> Unit {
    val current by rememberUpdatedState(onChosen)
    // UIDocumentPickerViewController holds its delegate weakly; the composition keeps it alive.
    val delegate = remember {
        FolderPickerDelegate { url ->
            AppGraph.appScope.launch(Dispatchers.Main) {
                current(withContext(Dispatchers.Default) { (AppGraph.folderSync.place as IosSyncPlace).choose(url) })
            }
        }
    }
    return remember(delegate) {
        {
            val presenter = UIApplication.sharedApplication.keyWindow?.rootViewController
            if (presenter == null) {
                current(false)
            } else {
                val picker = UIDocumentPickerViewController(forOpeningContentTypes = listOf(UTTypeFolder), asCopy = false)
                picker.allowsMultipleSelection = false
                picker.delegate = delegate
                presenter.presentViewController(picker, true, null)
            }
        }
    }
}

private class FolderPickerDelegate(private val onPicked: (NSURL) -> Unit) : NSObject(), UIDocumentPickerDelegateProtocol {
    override fun documentPicker(controller: UIDocumentPickerViewController, didPickDocumentsAtURLs: List<*>) {
        didPickDocumentsAtURLs.firstNotNullOfOrNull { it as? NSURL }?.let(onPicked)
    }
}
