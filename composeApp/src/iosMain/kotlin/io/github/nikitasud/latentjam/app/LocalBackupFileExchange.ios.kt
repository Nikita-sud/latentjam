/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.usePinned
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import platform.Foundation.NSData
import platform.Foundation.timeIntervalSince1970
import platform.Foundation.NSFileModificationDate
import platform.Foundation.NSDate
import platform.Foundation.NSFileHandle
import platform.Foundation.NSFileManager
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.dataWithBytes
import platform.Foundation.closeFile
import platform.Foundation.fileHandleForReadingAtPath
import platform.Foundation.readDataOfLength
import platform.Foundation.seekToEndOfFile
import platform.Foundation.seekToFileOffset
import platform.UIKit.UIApplication
import platform.UIKit.UIDocumentPickerDelegateProtocol
import platform.UIKit.UIDocumentPickerViewController
import platform.UniformTypeIdentifiers.UTTypeData
import platform.darwin.NSObject
import platform.posix.fclose
import platform.posix.ferror
import platform.posix.fopen
import platform.posix.fread
import platform.posix.fwrite

private enum class PickerPurpose { IMPORT, EXPORT }

@OptIn(ExperimentalForeignApi::class)
@Composable
internal actual fun rememberLocalBackupFileExchange(
    // The document picker works by file name/extension; MIME filtering has no iOS equivalent
    // here, so both parameters are accepted for the shared contract and intentionally unused.
    exportMimeType: String,
    importMimeTypes: List<String>,
    allowMultipleImport: Boolean,
    importsBackup: Boolean,
    onExportResult: (LocalBackupFileResult<Unit>) -> Unit,
    onImportResult: (LocalBackupFileResult<ImportedLocalDocuments>) -> Unit,
): LocalBackupFileExchange {
    val scope = rememberCoroutineScope()
    val currentExportResult = rememberUpdatedState(onExportResult)
    val currentImportResult = rememberUpdatedState(onImportResult)
    val delegate = remember {
        BackupDocumentDelegate(
            onPicked = { purpose, urls ->
                when (purpose) {
                    PickerPurpose.EXPORT -> currentExportResult.value(
                        if (urls.isEmpty()) LocalBackupFileResult.Cancelled
                        else LocalBackupFileResult.Success(Unit),
                    )
                    PickerPurpose.IMPORT -> {
                        if (urls.isEmpty()) {
                            currentImportResult.value(LocalBackupFileResult.Cancelled)
                        } else {
                            scope.launch {
                                val result = withContext(Dispatchers.Default) { readDocuments(urls, importsBackup) }
                                currentImportResult.value(result)
                            }
                        }
                    }
                }
            },
            onCancelled = { purpose ->
                when (purpose) {
                    PickerPurpose.IMPORT -> currentImportResult.value(LocalBackupFileResult.Cancelled)
                    PickerPurpose.EXPORT -> currentExportResult.value(LocalBackupFileResult.Cancelled)
                }
            },
        )
    }

    return remember(delegate, allowMultipleImport) {
        LocalBackupFileExchange(
            export = { write, suggestedName ->
                if (!delegate.begin(PickerPurpose.EXPORT)) {
                    currentExportResult.value(LocalBackupFileResult.Failure("Another document picker is open"))
                } else scope.launch {
                    val prepared = withContext(Dispatchers.Default) {
                        // The export picker copies a finished file and never says where to, and
                        // tracks from the Music library have no file path to point at anyway.
                        prepareExport({ write(null, it) }, normalizedBackupFileName(suggestedName)) { ensureActive() }
                    }
                    when (prepared) {
                        is LocalBackupFileResult.Failure -> {
                            delegate.abort()
                            currentExportResult.value(prepared)
                        }
                        LocalBackupFileResult.Cancelled -> {
                            delegate.abort()
                            currentExportResult.value(LocalBackupFileResult.Cancelled)
                        }
                        is LocalBackupFileResult.Success -> {
                            val presenter = UIApplication.sharedApplication.keyWindow?.rootViewController
                            if (presenter == null) {
                                delegate.abort(prepared.value)
                                currentExportResult.value(LocalBackupFileResult.Failure("No active window"))
                            } else {
                                delegate.attachExport(prepared.value)
                                val picker = UIDocumentPickerViewController(
                                    forExportingURLs = listOf(prepared.value),
                                    asCopy = true,
                                ).apply { this.delegate = delegate }
                                presenter.presentViewController(picker, true, null)
                            }
                        }
                    }
                }
            },
            import = {
                if (!delegate.begin(PickerPurpose.IMPORT)) {
                    currentImportResult.value(LocalBackupFileResult.Failure("Another document picker is open"))
                } else {
                    val presenter = UIApplication.sharedApplication.keyWindow?.rootViewController
                    if (presenter == null) {
                        delegate.abort()
                        currentImportResult.value(LocalBackupFileResult.Failure("No active window"))
                    } else {
                        val picker = UIDocumentPickerViewController(
                            forOpeningContentTypes = listOf(UTTypeData),
                            asCopy = true,
                        ).apply {
                            allowsMultipleSelection = allowMultipleImport
                            this.delegate = delegate
                        }
                        presenter.presentViewController(picker, true, null)
                    }
                }
            },
        )
    }
}

@OptIn(ExperimentalForeignApi::class)
private class BackupDocumentDelegate(
    private val onPicked: (PickerPurpose, List<NSURL>) -> Unit,
    private val onCancelled: (PickerPurpose) -> Unit,
) : NSObject(), UIDocumentPickerDelegateProtocol {
    private var purpose: PickerPurpose = PickerPurpose.IMPORT
    private var busy: Boolean = false
    private var pendingExportUrl: NSURL? = null

    fun begin(newPurpose: PickerPurpose): Boolean {
        if (busy) return false
        busy = true
        purpose = newPurpose
        return true
    }

    fun attachExport(url: NSURL) {
        check(busy && purpose == PickerPurpose.EXPORT && pendingExportUrl == null)
        pendingExportUrl = url
    }

    fun abort(unattachedExportUrl: NSURL? = null) {
        unattachedExportUrl?.let(::discardTemporaryBackup)
        finish()
    }

    override fun documentPicker(
        controller: UIDocumentPickerViewController,
        didPickDocumentsAtURLs: List<*>,
    ) {
        val completedPurpose = purpose
        val urls = didPickDocumentsAtURLs.mapNotNull { it as? NSURL }
        finish()
        onPicked(completedPurpose, urls)
    }

    override fun documentPickerWasCancelled(controller: UIDocumentPickerViewController) {
        val cancelledPurpose = purpose
        finish()
        onCancelled(cancelledPurpose)
    }

    private fun finish() {
        pendingExportUrl?.let(::discardTemporaryBackup)
        pendingExportUrl = null
        busy = false
    }
}

/**
 * Deletes the staged backups an earlier process left in [directory]. A staged file is removed when its share sheet
 * closes; an app killed with the sheet up left the whole backup there in plain text, the listening history in it,
 * until iOS purged the folder, and each export has a name of its own, so the next one did not replace it. Only files
 * old enough that no sheet still open can be waiting on them.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun sweepStaleBackupScratch(directory: String, nowSeconds: Double = NSDate().timeIntervalSince1970) {
    val manager = NSFileManager.defaultManager
    for (name in manager.contentsOfDirectoryAtPath(directory, null).orEmpty().filterIsInstance<String>()) {
        if (!name.startsWith(STAGED_BACKUP_PREFIX)) continue
        val path = "$directory/$name"
        val modified = (manager.attributesOfItemAtPath(path, null)?.get(NSFileModificationDate) as? NSDate)
            ?.timeIntervalSince1970 ?: continue
        if (nowSeconds - modified > STALE_STAGED_SECONDS) manager.removeItemAtPath(path, null)
    }
}

private const val STAGED_BACKUP_PREFIX = "latentjam-backup"
private const val STALE_STAGED_SECONDS = 3600.0

@OptIn(ExperimentalForeignApi::class)
private fun prepareExport(
    payload: (Appendable) -> Unit,
    fileName: String,
    checkActive: () -> Unit,
): LocalBackupFileResult<NSURL> {
    val path = NSTemporaryDirectory().trimEnd('/') + "/" + fileName
    runCatching { sweepStaleBackupScratch(NSTemporaryDirectory().trimEnd('/')) }
    return runCatching {
        stageDocument(path, payload, checkActive)
        NSURL.fileURLWithPath(path)
    }.fold(
        onSuccess = { LocalBackupFileResult.Success(it) },
        onFailure = {
            discardTemporaryBackup(path)
            LocalBackupFileResult.Failure(it.message ?: "Could not export backup")
        },
    )
}

/**
 * Writes the payload to a private file at [path] as it is made. A failure, or [checkActive] throwing before a piece is
 * written, leaves a part of it there for the caller to remove.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun stageDocument(path: String, payload: (Appendable) -> Unit, checkActive: () -> Unit = {}) {
    val file = fopen(path, "wb") ?: error("Could not prepare backup document")
    var open = true
    try {
        val writer = StagedWriter { bytes ->
            checkActive()
            val written = bytes.usePinned { fwrite(it.addressOf(0), 1uL, bytes.size.toULong(), file) }
            check(written == bytes.size.toULong()) { "Could not prepare backup document" }
        }
        payload(writer)
        writer.flush()
        open = false
        // Closing writes what is still buffered, so a full disk can show only here.
        check(fclose(file) == 0) { "Could not prepare backup document" }
    } finally {
        if (open) fclose(file)
    }
}

/** Gathers what is appended and hands it on as UTF-8 in pieces. A text appended whole is never cut inside a character. */
private class StagedWriter(private val write: (ByteArray) -> Unit) : Appendable {
    private val pending = StringBuilder()

    override fun append(value: Char): Appendable = apply {
        pending.append(value)
        flushWhenLong()
    }

    override fun append(value: CharSequence?): Appendable = apply {
        pending.append(value)
        flushWhenLong()
    }

    override fun append(value: CharSequence?, startIndex: Int, endIndex: Int): Appendable = apply {
        pending.append(value, startIndex, endIndex)
        flushWhenLong()
    }

    private fun flushWhenLong() {
        if (pending.length >= 16 * 1024) flush()
    }

    fun flush() {
        if (pending.isEmpty()) return
        write(pending.toString().encodeToByteArray())
        pending.clear()
    }
}

@OptIn(ExperimentalForeignApi::class)
private fun discardTemporaryBackup(url: NSURL) {
    url.path?.let(::discardTemporaryBackup)
}

@OptIn(ExperimentalForeignApi::class)
private fun discardTemporaryBackup(path: String) {
    val manager = NSFileManager.defaultManager
    if (manager.fileExistsAtPath(path)) manager.removeItemAtPath(path, null)
}

/**
 * Reads [urls] in the order picked. One that cannot be read is left out rather than costing the
 * others, and counted; the import fails only when none could be read. Several urls share one bound
 * and must be text (see [ImportReadBudget]).
 */
private fun readDocuments(urls: List<NSURL>, asBackup: Boolean): LocalBackupFileResult<ImportedLocalDocuments> {
    val budget = ImportReadBudget(textOnly = urls.size > 1)
    val results = urls.map { url ->
        try { if (asBackup) readBackup(url) else readDocument(url, budget) } finally { discardPickersCopy(url) }
    }
    val documents = results.mapNotNull { (it as? LocalBackupFileResult.Success)?.value }
    return if (documents.isNotEmpty()) {
        LocalBackupFileResult.Success(ImportedLocalDocuments(documents, unreadableCount = urls.size - documents.size))
    } else {
        results.firstNotNullOfOrNull { it as? LocalBackupFileResult.Failure }
            ?: LocalBackupFileResult.Failure("Could not import backup")
    }
}

/**
 * With `asCopy` the picker hands over a private copy in this app's temporary directory, and nothing removes it for
 * the app: a backup that was read stayed there, the whole listening history in it, until iOS purged the folder. Only
 * a file really in there goes.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun discardPickersCopy(url: NSURL) {
    val temporary = NSURL.fileURLWithPath(NSTemporaryDirectory(), isDirectory = true).URLByResolvingSymlinksInPath?.path
    val path = url.URLByResolvingSymlinksInPath?.path ?: return
    if (isInsideDirectory(path, temporary)) NSFileManager.defaultManager.removeItemAtPath(path, null)
}

/** Reads a picked backup piece by piece; see [readLocalBackup]. */
@OptIn(ExperimentalForeignApi::class)
internal fun readBackup(url: NSURL): LocalBackupFileResult<ImportedLocalDocument> = runCatching {
    val file = url.path?.let { fopen(it, "rb") } ?: error("The selected document cannot be opened")
    try {
        val backup = readLocalBackup { bytes, offset, count ->
            val read = bytes.usePinned { fread(it.addressOf(offset), 1uL, count.toULong(), file) }.toInt()
            check(read > 0 || ferror(file) == 0) { "The selected document cannot be read" }
            if (read > 0) read else -1
        }
        ImportedLocalDocument(text = "", displayName = url.lastPathComponent, backup = backup)
    } finally {
        fclose(file)
    }
}.fold(
    onSuccess = { LocalBackupFileResult.Success(it) },
    onFailure = { LocalBackupFileResult.Failure(it.message ?: "Could not import backup") },
)

@OptIn(ExperimentalForeignApi::class)
private fun readDocument(url: NSURL, budget: ImportReadBudget): LocalBackupFileResult<ImportedLocalDocument> = runCatching {
    val path = url.path ?: error("The selected document cannot be opened")
    val handle = NSFileHandle.fileHandleForReadingAtPath(path)
        ?: error("The selected document cannot be opened")
    val data = try {
        // `NSData.dataWithContentsOfURL` reads the entire selection before its length is known. A
        // malicious or accidental multi-gigabyte file could therefore exhaust memory before the
        // 64 MiB policy check ran. Preflight the opened file and still read at most limit+1 bytes,
        // so a replacement/growth race cannot bypass the bound between the two operations.
        val limit = budget.nextLimit
        check(handle.seekToEndOfFile() <= limit.toULong()) {
            "Backup exceeds the supported size"
        }
        // An audio file picked with playlists is judged by its first bytes, not read whole.
        handle.seekToFileOffset(0uL)
        budget.checkStart(handle.readDataOfLength(ImportReadBudget.SNIFF_BYTES.toULong()).toByteArray())
        handle.seekToFileOffset(0uL)
        handle.readDataOfLength(limit.toULong() + 1uL)
    } finally {
        handle.closeFile()
    }
    check(data.length <= budget.nextLimit.toULong()) {
        "Backup exceeds the supported size"
    }
    val bytes = data.toByteArray()
    budget.accept(bytes)
    val text = readImportedText(bytes)
    ImportedLocalDocument(
        text = text.text,
        displayName = url.lastPathComponent,
        ansi = text.ansi,
    )
}.fold(
    onSuccess = { LocalBackupFileResult.Success(it) },
    onFailure = { LocalBackupFileResult.Failure(it.message ?: "Could not import backup") },
)

@OptIn(ExperimentalForeignApi::class)
internal fun ByteArray.toNSData(): NSData {
    if (isEmpty()) return NSData()
    return usePinned { pinned -> NSData.dataWithBytes(pinned.addressOf(0), size.toULong()) }
}
