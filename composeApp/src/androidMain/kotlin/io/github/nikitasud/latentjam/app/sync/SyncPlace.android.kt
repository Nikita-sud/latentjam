/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.system.ErrnoException
import android.system.Os
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.app.AppGraph
import io.github.nikitasud.latentjam.app.EXTERNAL_STORAGE_AUTHORITY
import io.github.nikitasud.latentjam.app.LyricsFolderStore
import io.github.nikitasud.latentjam.app.storageFolderLabel
import java.io.FileNotFoundException
import java.io.FileOutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module

internal actual fun syncPlaceModule(): Module = module {
    single<SyncPlace> { AndroidSyncPlace(context = get()) }
}

/**
 * The folder as a document tree. Only the device's own storage: another app's provider may answer slowly or over a
 * network, may not cut a file short when it is written anew, and Syncthing works on the device's storage anyway.
 */
internal class AndroidSyncPlace(private val context: Context) : SyncPlace {
    private val preferences = context.getSharedPreferences("folder-sync", Context.MODE_PRIVATE)
    private var tree: Uri? = preferences.getString(KEY_TREE, null)?.let(Uri::parse)
    private val mutableChosen = MutableStateFlow(tree?.let { storageFolderLabel(it.toString()) })
    override val chosen: StateFlow<String?> = mutableChosen.asStateFlow()

    override val deviceName: String = Build.MODEL.orEmpty().let { model ->
        val maker = Build.MANUFACTURER.orEmpty()
        if (model.startsWith(maker, ignoreCase = true)) model else "$maker $model"
    }.trim().ifEmpty { "Android" }

    fun choose(picked: Uri): Boolean {
        if (picked.authority != EXTERNAL_STORAGE_AUTHORITY) return false
        try {
            context.contentResolver.takePersistableUriPermission(picked, READ_AND_WRITE)
        } catch (_: SecurityException) {
            return false
        }
        val old = tree
        tree = picked
        preferences.edit().putString(KEY_TREE, picked.toString()).apply()
        mutableChosen.value = storageFolderLabel(picked.toString())
        if (old != null && old != picked) release(old)
        return true
    }

    override fun folder(): SyncFolder? = tree?.let { TreeFolder(context.contentResolver, it) }

    override suspend fun forget() {
        val old = tree ?: return
        tree = null
        preferences.edit().remove(KEY_TREE).apply()
        mutableChosen.value = null
        release(old)
    }

    /** The system keeps one grant for a folder whoever asked for it: the lyrics of the same folder keep their reading. */
    private fun release(old: Uri) {
        val read = old.toString() in LyricsFolderStore.get(context).trees.value
        try {
            context.contentResolver.releasePersistableUriPermission(
                old,
                if (read) Intent.FLAG_GRANT_WRITE_URI_PERMISSION else READ_AND_WRITE,
            )
        } catch (_: SecurityException) {
            // Withdrawn from outside the app already.
        }
    }

    /** The process goes on for a while after the app is left, and a file cut short is written again by the next one. */
    override suspend fun keepingAwake(work: suspend () -> Unit) = work()

    companion object {
        private const val KEY_TREE = "tree"
        private const val READ_AND_WRITE = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

        /** Whether sync reads and writes [tree], so that nobody else gives the right to it back. */
        fun uses(context: Context, tree: String): Boolean =
            context.getSharedPreferences("folder-sync", Context.MODE_PRIVATE).getString(KEY_TREE, null) == tree
    }
}

private class TreeFolder(private val resolver: ContentResolver, private val tree: Uri) : SyncFolder {
    private val root = DocumentsContract.getTreeDocumentId(tree)
    private var documents = HashMap<String, Uri>()

    override suspend fun files(): List<SyncFolderFile> = guarded {
        val found = HashMap<String, Uri>()
        val result = ArrayList<SyncFolderFile>()
        val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_SIZE, Document.COLUMN_LAST_MODIFIED)
        val cursor = resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, root), columns, null, null, null)
            ?: throw FileNotFoundException("no answer for the folder")
        cursor.use {
            while (it.moveToNext()) {
                val name = it.getString(1) ?: continue
                if (SyncNames.deviceOfState(name) == null && SyncNames.deviceAndMonth(name) == null) continue
                found[name] = DocumentsContract.buildDocumentUriUsingTree(tree, it.getString(0))
                result += SyncFolderFile(name, it.getLong(2), it.getLong(3))
            }
        }
        documents = found
        result
    }

    override suspend fun read(name: String, line: (String) -> Boolean) = guarded {
        val document = documents[name] ?: throw FileNotFoundException(name)
        val lines = SyncLines(line)
        (resolver.openInputStream(document) ?: throw FileNotFoundException(name)).use { input ->
            val buffer = ByteArray(BUFFER_BYTES)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                if (!lines.accept(buffer, count)) return@guarded
            }
            lines.end()
        }
    }

    override suspend fun write(name: String, lines: Sequence<String>) = guarded {
        // Written in place: the storage provider has no replacing move, and creating the name again makes "name (1)".
        val document = documents[name] ?: create(name)
        (resolver.openFileDescriptor(document, "wt") ?: throw FileNotFoundException(name)).use { descriptor ->
            FileOutputStream(descriptor.fileDescriptor).let { stream ->
                val writer = stream.writer(Charsets.UTF_8).buffered(BUFFER_BYTES)
                lines.forEach { writer.write(it); writer.write("\n") }
                writer.flush()
                try {
                    Os.fsync(descriptor.fileDescriptor)
                } catch (_: ErrnoException) {
                    // Some cards cannot; the last line tells a file that did not get there whole.
                }
            }
        }
    }

    private fun create(name: String): Uri {
        val parent = DocumentsContract.buildDocumentUriUsingTree(tree, root)
        // A type the system knows an ending for would get that ending added.
        val made = DocumentsContract.createDocument(resolver, parent, "application/octet-stream", name)
            ?: throw FileNotFoundException("could not create $name")
        val given = resolver.query(made, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
        if (given != name) {
            DocumentsContract.deleteDocument(resolver, made)
            throw FileNotFoundException("$name was created as $given")
        }
        documents[name] = made
        return made
    }

    override suspend fun delete(name: String) {
        guarded {
            val document = documents.remove(name) ?: return@guarded
            // Android 7 says a failure here and throws none.
            if (!DocumentsContract.deleteDocument(resolver, document)) throw FileNotFoundException(name)
        }
    }

    private suspend fun <T> guarded(work: () -> T): T = withContext(Dispatchers.IO) {
        try {
            work()
        } catch (known: SyncFolderException) {
            throw known
        } catch (damaged: SyncFormatException) {
            throw damaged
        } catch (later: SyncLaterFormatException) {
            throw later
        } catch (failure: Exception) {
            throw SyncFolderException(problem(), failure)
        }
    }

    /** What is wrong with the folder itself, for the listener to put right. */
    private fun problem(): SyncProblem {
        val granted = resolver.persistedUriPermissions.any { it.uri == tree && it.isReadPermission && it.isWritePermission }
        if (!granted) return SyncProblem.NO_ACCESS
        val there = try {
            resolver.query(DocumentsContract.buildDocumentUriUsingTree(tree, root), arrayOf(Document.COLUMN_DOCUMENT_ID), null, null, null)
                ?.use { it.moveToFirst() } == true
        } catch (_: Exception) {
            false
        }
        return if (there) SyncProblem.FAILED else SyncProblem.FOLDER_MISSING
    }

    private companion object {
        const val BUFFER_BYTES = 64 * 1024
    }
}

@Composable
internal actual fun rememberSyncFolderPicker(onChosen: (usable: Boolean) -> Unit): () -> Unit {
    val current by rememberUpdatedState(onChosen)
    // One picker at a time: a double tap would open two.
    val open = remember { booleanArrayOf(false) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { picked ->
        open[0] = false
        if (picked != null) current((AppGraph.folderSync.place as AndroidSyncPlace).choose(picked))
    }
    return remember(picker) {
        {
            if (!open[0]) try {
                open[0] = true
                picker.launch(null)
            } catch (_: ActivityNotFoundException) {
                open[0] = false
                current(false)
            }
        }
    }
}
