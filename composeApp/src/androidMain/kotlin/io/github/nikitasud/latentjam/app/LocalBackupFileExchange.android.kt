/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FilterOutputStream
import java.io.InputStream
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal actual fun rememberLocalBackupFileExchange(
    exportMimeType: String,
    importMimeTypes: List<String>,
    allowMultipleImport: Boolean,
    importsBackup: Boolean,
    onExportResult: (LocalBackupFileResult<Unit>) -> Unit,
    onImportResult: (LocalBackupFileResult<ImportedLocalDocuments>) -> Unit,
): LocalBackupFileExchange {
    val activity = LocalActivity.current as? ComponentActivity
        ?: return LocalBackupFileExchange(
            export = { _, _ -> onExportResult(LocalBackupFileResult.Failure("Document picker unavailable")) },
            import = { onImportResult(LocalBackupFileResult.Failure("Document picker unavailable")) },
        )
    // Backup and playlist exchange can coexist. Only this small owner key enters saved state;
    // potentially large document text stays in the retained ViewModel, never in a Bundle.
    val ownerKey = rememberSaveable { "document-exchange-${UUID.randomUUID()}" }
    val model = remember(activity, ownerKey) {
        val resolver = activity.applicationContext.contentResolver
        val factory = viewModelFactory {
            initializer {
                LocalBackupExchangeModel(
                    handle = createSavedStateHandle(),
                    writeDocument = { payload, destination ->
                        writeDocument(
                            resolver,
                            Uri.parse(destination),
                            payload,
                            activity.applicationContext.cacheDir,
                        )
                    },
                    readDocument = { source, budget ->
                        if (importsBackup) readBackup(resolver, Uri.parse(source)) else readDocument(resolver, Uri.parse(source), budget)
                    },
                    documentDirectory = { destination -> createdDocumentDirectory(Uri.parse(destination)) },
                    discardEmptyDocument = { destination -> discardEmptyDocument(resolver, Uri.parse(destination)) },
                )
            }
        }
        ViewModelProvider(activity, factory)[ownerKey, LocalBackupExchangeModel::class.java]
    }
    val currentExportResult by rememberUpdatedState(onExportResult)
    val currentImportResult by rememberUpdatedState(onImportResult)
    val createDocument = rememberLauncherForActivityResult(
        remember(exportMimeType) {
            object : ActivityResultContracts.CreateDocument(exportMimeType) {
                override fun createIntent(context: Context, input: String): Intent =
                    super.createIntent(context, input).setType(
                        createdDocumentMimeType(
                            requested = exportMimeType,
                            fileName = input,
                            mimeOfExtension = MimeTypeMap.getSingleton()::getMimeTypeFromExtension,
                            extensionOfMime = MimeTypeMap.getSingleton()::getExtensionFromMimeType,
                        ),
                    )
            }
        },
    ) { uri -> model.exportDestination(uri?.toString()) }
    val openDocument = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        model.importSource(uri?.toString())
    }
    val openDocuments = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        model.importSources(uris.map(Uri::toString))
    }
    var resumed by remember(activity) {
        mutableStateOf(activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }
    DisposableEffect(activity, model) {
        val observer = LifecycleEventObserver { _, _ ->
            resumed = activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
        }
        activity.lifecycle.addObserver(observer)
        onDispose {
            activity.lifecycle.removeObserver(observer)
            // A screen dismissal releases its payload; rotation only replaces the callback.
            if (!activity.isChangingConfigurations) model.abandon()
        }
    }
    val completed by model.completed.collectAsState()
    val inProgress by model.inProgress.collectAsState()
    LaunchedEffect(completed, resumed) {
        val result = completed
        if (result != null && resumed) {
            model.acknowledge()
            when (result) {
                is LocalBackupExchangeResult.Export -> currentExportResult(result.result)
                is LocalBackupExchangeResult.Import -> currentImportResult(result.result)
            }
        }
    }
    return remember(model, createDocument, openDocument, openDocuments, importMimeTypes, allowMultipleImport, inProgress) {
        LocalBackupFileExchange(
            export = { write, suggestedName ->
                if (model.beginExport(write)) {
                    try {
                        createDocument.launch(normalizedBackupFileName(suggestedName))
                    } catch (failure: Exception) {
                        model.failedToLaunch(failure)
                    }
                }
            },
            import = {
                if (model.beginImport()) {
                    try {
                        if (allowMultipleImport) {
                            openDocuments.launch(importMimeTypes.toTypedArray())
                        } else {
                            openDocument.launch(importMimeTypes.toTypedArray())
                        }
                    } catch (failure: Exception) {
                        model.failedToLaunch(failure)
                    }
                }
            },
            inProgress = inProgress,
        )
    }
}

internal sealed interface LocalBackupExchangeResult {
    data class Export(val result: LocalBackupFileResult<Unit>) : LocalBackupExchangeResult
    data class Import(val result: LocalBackupFileResult<ImportedLocalDocuments>) : LocalBackupExchangeResult
}

/** Retains picker input, IO and undelivered results across configuration changes. */
internal class LocalBackupExchangeModel(
    private val handle: SavedStateHandle,
    /** Has the payload append itself, off the main thread, then writes it to the destination. */
    private val writeDocument: suspend (payload: (Appendable) -> Unit, destination: String) -> Unit,
    /** Reads one picked document within what [ImportReadBudget] still allows the selection. */
    private val readDocument: suspend (source: String, budget: ImportReadBudget) -> ImportedLocalDocument,
    /** The folder a created destination sits in, as an absolute path; null when unknown. */
    private val documentDirectory: (destination: String) -> String? = { null },
    /**
     * Removes the destination if it still holds nothing. The picker creates the document before the app
     * writes a byte, so an export that never reaches it would leave an empty file that looks like a backup.
     */
    private val discardEmptyDocument: suspend (destination: String) -> Unit = {},
) : ViewModel() {
    private var operation: String? = handle["operation"]

    /**
     * An export whose payload ended with the activity or the process while the picker was open. The picker's
     * answer can still arrive, before or after the screen was told of the cancellation.
     */
    private var exportLost = operation == "export"
    private var picking = false
    private var pendingExport: ((destinationDirectory: String?, out: Appendable) -> Unit)? = null
    private var work: Job? = null
    private var generation = 0L
    // Process death cannot retain the payload or a running IO job. Cancel once and allow retry;
    // a late picker result must never write a missing payload or resurrect an abandoned request.
    val completed = MutableStateFlow<LocalBackupExchangeResult?>(
        when (operation) {
            "export" -> LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled)
            "import" -> LocalBackupExchangeResult.Import(LocalBackupFileResult.Cancelled)
            else -> null
        },
    )
    val inProgress = MutableStateFlow(operation != null)

    fun beginExport(encoded: String): Boolean = beginExport { _, out -> out.append(encoded) }

    /** [write] waits for the destination: what it writes can depend on where that is. */
    fun beginExport(write: (destinationDirectory: String?, out: Appendable) -> Unit): Boolean {
        if (!begin("export")) return false
        pendingExport = write
        return true
    }

    fun beginImport(): Boolean = begin("import")

    private fun begin(kind: String): Boolean {
        if (inProgress.value) return false
        exportLost = false
        generation++
        operation = kind
        handle["operation"] = kind
        picking = true
        inProgress.value = true
        return true
    }

    fun failedToLaunch(failure: Exception) {
        if (!picking) return
        val result = LocalBackupFileResult.Failure(failure.message ?: "Could not open document picker")
        complete(
            when (operation) {
                "export" -> LocalBackupExchangeResult.Export(result)
                "import" -> LocalBackupExchangeResult.Import(result)
                else -> return
            },
        )
    }

    fun exportDestination(destination: String?) {
        if (!picking && exportLost && destination != null) {
            lostExportDestination(destination)
            return
        }
        if (!picking || operation != "export") return
        picking = false
        val write = pendingExport
        pendingExport = null
        if (destination == null || write == null) {
            complete(LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled))
            return
        }
        val request = generation
        work = viewModelScope.launch {
            val result = try {
                // Encoding happens inside the write's IO pass, so a throwing encoder is one more
                // failed export and the destination is never opened for it.
                writeDocument({ out -> write(documentDirectory(destination), out) }, destination)
                LocalBackupFileResult.Success(Unit)
            } catch (cancelled: CancellationException) {
                // The screen left before the document was filled: an untouched one is not left behind.
                withContext(NonCancellable) { discardQuietly(destination) }
                throw cancelled
            } catch (failure: Exception) {
                discardQuietly(destination)
                LocalBackupFileResult.Failure(failure.message ?: "Could not export backup")
            } catch (_: OutOfMemoryError) {
                discardQuietly(destination)
                LocalBackupFileResult.Failure("Backup exceeds available memory")
            }
            if (request == generation) complete(LocalBackupExchangeResult.Export(result))
        }
    }

    /**
     * The picker answered an export this model no longer has the payload for. The document it created is
     * empty and nothing will fill it: the export failed, and the screen says so instead of staying silent
     * beside a file that looks like a backup. Said once, whether or not the cancellation was already shown.
     */
    private fun lostExportDestination(destination: String) {
        exportLost = false
        operation = "export"
        handle["operation"] = "export"
        inProgress.value = true
        completed.value = LocalBackupExchangeResult.Export(
            LocalBackupFileResult.Failure("The backup was not written: the app was restarted while the picker was open"),
        )
        viewModelScope.launch { discardQuietly(destination) }
    }

    private suspend fun discardQuietly(destination: String) {
        try {
            discardEmptyDocument(destination)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            // Best effort: the failure itself is still reported.
        }
    }

    fun importSource(source: String?) = importSources(listOfNotNull(source))

    /**
     * Reads [sources] in the order picked. One that cannot be read is left out rather than
     * costing the others, and counted; the import fails only when none could be read. Several
     * sources share one bound and must be text (see [ImportReadBudget]).
     */
    fun importSources(sources: List<String>) {
        if (!picking || operation != "import") return
        picking = false
        if (sources.isEmpty()) {
            complete(LocalBackupExchangeResult.Import(LocalBackupFileResult.Cancelled))
            return
        }
        val request = generation
        work = viewModelScope.launch {
            val documents = ArrayList<ImportedLocalDocument>(sources.size)
            val budget = ImportReadBudget(textOnly = sources.size > 1)
            var firstFailure: String? = null
            for (source in sources) {
                try {
                    documents += readDocument(source, budget)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    firstFailure = firstFailure ?: (failure.message ?: "Could not import backup")
                } catch (_: OutOfMemoryError) {
                    firstFailure = firstFailure ?: "Backup exceeds available memory"
                }
            }
            val result = if (documents.isEmpty()) {
                LocalBackupFileResult.Failure(firstFailure ?: "Could not import backup")
            } else {
                LocalBackupFileResult.Success(
                    ImportedLocalDocuments(documents.toList(), unreadableCount = sources.size - documents.size),
                )
            }
            if (request == generation) complete(LocalBackupExchangeResult.Import(result))
        }
    }

    private fun complete(result: LocalBackupExchangeResult) {
        picking = false
        pendingExport = null
        work = null
        completed.value = result
    }

    fun acknowledge() {
        completed.value = null
        operation = null
        handle.remove<String>("operation")
        inProgress.value = false
    }

    fun abandon() {
        generation++
        picking = false
        pendingExport = null
        work?.cancel()
        work = null
        acknowledge()
    }
}

/**
 * Fills the picked document from a complete copy of the payload, never while it is still
 * arriving. The payload is staged as it is encoded, on the IO dispatcher.
 *
 * This job is cancelled when the Backup screen leaves (see [LocalBackupExchangeModel.abandon]),
 * and the format carries neither a trailer nor a checksum, so a half-written `.ljbackup` still
 * decodes and a later REPLACE restore silently drops the sections that never landed. The picked
 * document is therefore opened only once the whole payload sits in a private scratch file, and
 * only after the last cancellation point; iOS prepares the same complete temporary document in
 * `prepareExport` before the system exports it.
 */
private suspend fun writeDocument(
    resolver: ContentResolver,
    uri: Uri,
    payload: (Appendable) -> Unit,
    scratchDir: File,
) = withContext(Dispatchers.IO) {
    val staged = stageDocument(payload, scratchDir)
    try {
        // An abandoned export stops here: the destination is still untouched, so there is
        // nothing truncated to clean up and nothing misleading in the user's folder.
        currentCoroutineContext().ensureActive()
        // From here on the copy is one uninterrupted pass. Leaving the screen during it hands
        // over a complete backup rather than a partial one; the result is discarded anyway.
        withContext(NonCancellable) { copyToDocument(resolver, uri, staged) }
    } finally {
        staged.delete()
    }
}

/**
 * Deletes the staged backups an earlier process left in [scratchDir]. A staged file is deleted by the export that
 * made it, in the same coroutine: a process that died in between left the whole backup there in plain text, the
 * listening history in it, until the system trimmed its caches. Only files old enough ([STALE_SCRATCH_MS]) that no
 * export still running can be writing them.
 */
internal fun sweepStaleBackupScratch(scratchDir: File, nowMs: Long = System.currentTimeMillis()) {
    scratchDir.listFiles { file ->
        file.name.startsWith(SCRATCH_PREFIX) && file.name.endsWith(SCRATCH_SUFFIX) &&
            nowMs - file.lastModified() > STALE_SCRATCH_MS
    }?.forEach { it.delete() }
}

private const val SCRATCH_PREFIX = "latentjam-backup"
private const val SCRATCH_SUFFIX = ".tmp"
private const val STALE_SCRATCH_MS = 60L * 60 * 1000

/**
 * Writes the payload to a private scratch document on the caller's IO dispatcher, as it is made. A failure, or a
 * cancellation, which stops it at the next piece written, leaves no document.
 */
internal suspend fun stageDocument(payload: (Appendable) -> Unit, scratchDir: File): File {
    runCatching { sweepStaleBackupScratch(scratchDir) }
    val context = currentCoroutineContext()
    val staged = File.createTempFile(SCRATCH_PREFIX, SCRATCH_SUFFIX, scratchDir)
    try {
        staged.outputStream().use { file ->
            val whileActive = object : FilterOutputStream(file) {
                override fun write(bytes: ByteArray, offset: Int, count: Int) {
                    context.ensureActive()
                    file.write(bytes, offset, count)
                }
            }
            whileActive.bufferedWriter(Charsets.UTF_8).use(payload)
        }
    } catch (failure: Throwable) {
        staged.delete()
        throw failure
    }
    return staged
}

/**
 * Deletes the document at [uri] when it holds no byte. Only then: the picker also returns a document that
 * was there before (the listener chose to overwrite an older backup), and that one must stay as it is.
 */
private suspend fun discardEmptyDocument(resolver: ContentResolver, uri: Uri) = withContext(Dispatchers.IO) {
    val empty = resolver.openInputStream(uri)?.use { it.read() < 0 } ?: return@withContext
    if (empty) DocumentsContract.deleteDocument(resolver, uri)
}

private fun copyToDocument(resolver: ContentResolver, uri: Uri, staged: File) {
    val output = resolver.openOutputStream(uri, "wt")
        ?: error("The selected document cannot be opened")
    try {
        staged.inputStream().use { input -> output.use { input.copyTo(it) } }
    } catch (failure: Throwable) {
        // Opened for writing, the document has already lost what it held, and what a copy that broke off
        // (the destination full, a card pulled) left in it is the first part of a backup under the name the
        // listener chose: it reads as one, and restores as a smaller one. It is deleted; the staged copy
        // stays, and the export is reported as failed.
        runCatching { DocumentsContract.deleteDocument(resolver, uri) }
        throw failure
    }
}

/**
 * Reads one playlist file another app handed over, with the in-app importer's bound and its text
 * check: a file named `.m3u` that is really audio is refused after its first bytes.
 */
internal suspend fun readExternalPlaylist(resolver: ContentResolver, source: String): ImportedLocalDocument {
    val uri = Uri.parse(source)
    val document = readDocument(resolver, uri, ImportReadBudget(textOnly = true))
    // A file:// sender has no provider to name it; its path does.
    if (document.displayName != null || uri.scheme != "file") return document
    return document.copy(displayName = uri.lastPathSegment)
}

/** Reads a picked backup as it arrives; see [readLocalBackup]. */
private suspend fun readBackup(resolver: ContentResolver, uri: Uri): ImportedLocalDocument = withContext(Dispatchers.IO) {
    val context = currentCoroutineContext()
    val input = resolver.openInputStream(uri) ?: error("The selected document cannot be opened")
    val backup = input.use {
        readLocalBackup { bytes, offset, count ->
            context.ensureActive()
            it.read(bytes, offset, count)
        }
    }
    ImportedLocalDocument(text = "", backup = backup)
}

private suspend fun readDocument(
    resolver: ContentResolver,
    uri: Uri,
    budget: ImportReadBudget,
): ImportedLocalDocument =
    withContext(Dispatchers.IO) {
        val input = resolver.openInputStream(uri) ?: error("The selected document cannot be opened")
        val bytes = input.use { it.readBounded(budget) }
        budget.accept(bytes)
        val text = readImportedText(bytes)
        // Document IDs and URI path segments need not be file names. Ask the provider for its
        // display name; missing metadata must never prevent importing readable contents.
        val displayName = try {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                val column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (column >= 0 && cursor.moveToFirst()) cursor.getString(column) else null
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
        ImportedLocalDocument(text.text, displayName, text.ansi)
    }

/**
 * Reads at most [budget]'s next limit, judging the first [ImportReadBudget.SNIFF_BYTES] before the
 * rest is read: an audio file picked with playlists costs one buffer, not its whole length.
 */
private suspend fun InputStream.readBounded(budget: ImportReadBudget): ByteArray {
    val limit = budget.nextLimit
    val result = ByteArrayOutputStream()
    val buffer = ByteArray(8 * 1024)
    var judged = false
    while (true) {
        currentCoroutineContext().ensureActive()
        val count = read(buffer)
        if (count < 0) break
        check(result.size() <= limit - count) {
            "Backup exceeds the supported size"
        }
        result.write(buffer, 0, count)
        if (!judged && result.size() >= ImportReadBudget.SNIFF_BYTES) {
            judged = true
            budget.checkStart(result.toByteArray().copyOf(ImportReadBudget.SNIFF_BYTES))
        }
    }
    return result.toByteArray()
}

/**
 * The type a new document is asked for under, so that it keeps the name it was given.
 *
 * The system's storage providers compare the type with the one they file the name's extension under,
 * and where the two differ they add the type's own extension: asked for `audio/x-mpegurl`, Android 7
 * saved `Mix.m3u8` as `Mix.m3u8.m3u`, a name players read as the older format with no fixed text
 * encoding. Which extensions a device knows, and under which types, changes between Android versions,
 * so the device is asked:
 * - the extension is filed under a type: that type, and the two agree;
 * - the extension is unknown, which the providers take for plain bytes, and [requested] has an
 *   extension of its own that would be added: plain bytes;
 * - neither is known (the backup): [requested], which leaves the name alone.
 */
internal fun createdDocumentMimeType(
    requested: String,
    fileName: String,
    mimeOfExtension: (String) -> String?,
    extensionOfMime: (String) -> String?,
): String {
    val extension = fileName.substringAfterLast('.', "").lowercase()
    if (extension.isEmpty()) return requested
    mimeOfExtension(extension)?.let { return it }
    val added = extensionOfMime(requested)
    return if (added != null && added != extension) "application/octet-stream" else requested
}
