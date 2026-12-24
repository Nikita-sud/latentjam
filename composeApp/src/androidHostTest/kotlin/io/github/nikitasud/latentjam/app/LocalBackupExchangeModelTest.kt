/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.lifecycle.SavedStateHandle
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
internal class LocalBackupExchangeModelTest {
    private val models = mutableListOf<LocalBackupExchangeModel>()

    @BeforeTest
    fun setUp() = Dispatchers.setMain(StandardTestDispatcher())

    @AfterTest
    fun tearDown() {
        models.forEach(LocalBackupExchangeModel::abandon)
        Dispatchers.resetMain()
    }

    @Test
    fun exportKeepsTheExactPayloadWhileOnlySmallMetadataIsSaved() = runTest {
        val handle = SavedStateHandle()
        val text = "large backup ".repeat(100_000)
        var written: String? = null
        val exchange = model(
            handle,
            write = { payload, destination ->
                assertEquals("chosen-document", destination)
                written = buildString(payload)
            },
            // A backup reads the same wherever it lands, even where the folder is known.
            directory = { "/storage/emulated/0/Download" },
        )

        assertTrue(exchange.beginExport(text))
        assertFalse(exchange.beginExport("must not replace the retained payload"))
        assertFalse(exchange.beginImport())
        assertEquals(setOf("operation"), handle.keys())
        assertEquals("export", handle.get<String>("operation"))

        // A replacement UI only supplies the returned destination to this retained model.
        exchange.exportDestination("chosen-document")
        runCurrent()
        assertEquals(text, written)
        assertEquals(
            LocalBackupExchangeResult.Export(LocalBackupFileResult.Success(Unit)),
            exchange.completed.value,
        )
        assertTrue(exchange.inProgress.value)
        exchange.acknowledge()
        assertFalse(exchange.inProgress.value)
        assertTrue(handle.keys().isEmpty())
    }

    @Test
    fun documentIOAndItsResultOutliveAReplacedScreenCallback() = runTest {
        val ready = CompletableDeferred<ImportedLocalDocument>()
        val exchange = model(read = { ready.await() })
        assertTrue(exchange.beginImport())
        exchange.importSource("chosen-document")
        runCurrent()
        assertTrue(exchange.inProgress.value)
        assertFalse(exchange.beginImport())
        assertNull(exchange.completed.value)

        val document = ImportedLocalDocument("retained imported contents", "Road trip.m3u8")
        ready.complete(document)
        runCurrent()
        assertEquals(
            LocalBackupExchangeResult.Import(LocalBackupFileResult.Success(ImportedLocalDocuments(listOf(document)))),
            exchange.completed.value,
        )
        // A fresh callback can consume the result once, even if no UI was present at completion.
        exchange.acknowledge()
        assertNull(exchange.completed.value)
        assertFalse(exchange.inProgress.value)
    }

    @Test
    fun aDocumentWithoutAFileNameStillImportsItsExactContents() = runTest {
        val text = "#EXTM3U\nMusic/song.mp3\n"
        val exchange = model(read = { ImportedLocalDocument(text) })

        assertTrue(exchange.beginImport())
        exchange.importSource("content://provider/opaque-document-id")
        runCurrent()

        val completed = assertIs<LocalBackupExchangeResult.Import>(exchange.completed.value)
        val document = assertIs<LocalBackupFileResult.Success<ImportedLocalDocuments>>(completed.result)
            .value.documents.single()
        assertEquals(text, document.text)
        assertNull(document.displayName)
    }

    @Test
    fun severalPickedDocumentsArriveInPickedOrderWithoutTheUnreadableOne() = runTest {
        val exchange = model(
            read = { source ->
                if (source == "broken") error("The selected document cannot be opened")
                ImportedLocalDocument("#EXTM3U\n", "$source.m3u")
            },
        )

        assertTrue(exchange.beginImport())
        exchange.importSources(listOf("2000s rock", "broken", "2000 Fun"))
        runCurrent()

        val completed = assertIs<LocalBackupExchangeResult.Import>(exchange.completed.value)
        val imported = assertIs<LocalBackupFileResult.Success<ImportedLocalDocuments>>(completed.result).value
        assertEquals(listOf("2000s rock.m3u", "2000 Fun.m3u"), imported.documents.map { it.displayName })
        assertEquals(1, imported.unreadableCount)
    }

    @Test
    fun severalPickedDocumentsShareOneBoundAndMustBeText() = runTest {
        val playlist = "#EXTM3U\nMusic/song.mp3\n".encodeToByteArray()
        val audio = byteArrayOf('I'.code.toByte(), 'D'.code.toByte(), '3'.code.toByte(), 4, 0, 0) + ByteArray(2048)
        var budgetSeen: ImportReadBudget? = null
        val exchange = LocalBackupExchangeModel(
            SavedStateHandle(),
            { _, _ -> },
            { source, budget ->
                assertTrue(budgetSeen == null || budgetSeen === budget, "one budget for the whole selection")
                budgetSeen = budget
                val bytes = if (source.endsWith(".mp3")) audio else playlist
                budget.accept(bytes)
                ImportedLocalDocument(bytes.decodeToString(), source)
            },
        ).also(models::add)

        assertTrue(exchange.beginImport())
        exchange.importSources(listOf("a.m3u", "song.mp3", "b.m3u"))
        runCurrent()

        val completed = assertIs<LocalBackupExchangeResult.Import>(exchange.completed.value)
        val imported = assertIs<LocalBackupFileResult.Success<ImportedLocalDocuments>>(completed.result).value
        assertEquals(listOf("a.m3u", "b.m3u"), imported.documents.map { it.displayName })
        assertEquals(1, imported.unreadableCount)
        assertEquals(MAX_LOCAL_BACKUP_DOCUMENT_CHARS - 2 * playlist.size, budgetSeen?.remaining)
    }

    @Test
    fun severalPickedDocumentsFailOnlyWhenNoneCanBeRead() = runTest {
        val exchange = model(read = { error("Unreadable $it") })

        assertTrue(exchange.beginImport())
        exchange.importSources(listOf("first", "second"))
        runCurrent()

        val completed = assertIs<LocalBackupExchangeResult.Import>(exchange.completed.value)
        assertEquals(LocalBackupFileResult.Failure("Unreadable first"), completed.result)
    }

    @Test
    fun anEmptyMultiplePickIsACancellation() = runTest {
        val exchange = model()

        assertTrue(exchange.beginImport())
        exchange.importSources(emptyList())

        assertEquals(
            LocalBackupExchangeResult.Import(LocalBackupFileResult.Cancelled),
            exchange.completed.value,
        )
    }

    @Test
    fun processDeathCancelsLostWorkAndALateDestinationIsAFailedExport() = runTest {
        for (kind in listOf("export", "import")) {
            val discarded = mutableListOf<String>()
            val exchange = model(
                handle = SavedStateHandle(mapOf("operation" to kind)),
                write = { _, _ -> error("A lost export must not write an empty document") },
                read = { error("An abandoned request must not restart") },
                discard = { discarded += it },
            )
            val cancelled = if (kind == "export") {
                LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled)
            } else {
                LocalBackupExchangeResult.Import(LocalBackupFileResult.Cancelled)
            }
            assertEquals(cancelled, exchange.completed.value)
            exchange.importSource("late-source")
            // The picker closed without a document: nothing was created, so nothing is said.
            exchange.exportDestination(null)
            runCurrent()
            assertEquals(cancelled, exchange.completed.value)
            exchange.exportDestination("late-destination")
            runCurrent()
            if (kind == "export") {
                // The picker did create the document, and it stays empty: that is a failed export, said as one.
                val late = assertIs<LocalBackupExchangeResult.Export>(exchange.completed.value)
                assertIs<LocalBackupFileResult.Failure>(late.result)
                assertTrue(exchange.inProgress.value)
                assertEquals(listOf("late-destination"), discarded)
            } else {
                assertEquals(cancelled, exchange.completed.value)
                assertTrue(discarded.isEmpty())
            }
            exchange.acknowledge()
            assertFalse(exchange.inProgress.value)
            assertTrue(exchange.beginImport())
            exchange.abandon()
        }
    }

    @Test
    fun aLateDestinationAfterTheCancellationWasShownIsStillAFailedExport() = runTest {
        val exchange = model(handle = SavedStateHandle(mapOf("operation" to "export")))
        // The screen showed the cancelled export before the picker's result reached it.
        exchange.acknowledge()
        assertNull(exchange.completed.value)

        exchange.exportDestination("late-destination")
        runCurrent()

        val late = assertIs<LocalBackupExchangeResult.Export>(exchange.completed.value)
        assertIs<LocalBackupFileResult.Failure>(late.result)
        // Said once: the same destination again, or after a new request began, changes nothing.
        exchange.acknowledge()
        exchange.exportDestination("late-destination")
        assertNull(exchange.completed.value)
        assertFalse(exchange.inProgress.value)
    }

    @Test
    fun cancellationAndLaunchFailureBothReleaseTheBusyStateAfterDelivery() = runTest {
        val exchange = model()
        assertTrue(exchange.beginExport("payload"))
        exchange.exportDestination(null)
        assertEquals(
            LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled),
            exchange.completed.value,
        )
        exchange.acknowledge()
        assertTrue(exchange.beginImport())
        exchange.failedToLaunch(IllegalStateException("No document provider"))
        val failure = assertIs<LocalBackupExchangeResult.Import>(exchange.completed.value)
        assertIs<LocalBackupFileResult.Failure>(failure.result)
        exchange.acknowledge()
        assertFalse(exchange.inProgress.value)
    }

    @Test
    fun leavingTheScreenCannotDeliverAnOldResultIntoANewRequest() = runTest {
        val releaseOldRead = CompletableDeferred<Unit>()
        val exchange = model(read = {
            // Some document providers cannot interrupt their current blocking read immediately.
            withContext(NonCancellable) { releaseOldRead.await() }
            ImportedLocalDocument("old document", "Old playlist.m3u")
        })
        assertTrue(exchange.beginImport())
        exchange.importSource("old-source")
        runCurrent()
        exchange.abandon()
        assertTrue(exchange.beginExport("new document"))
        releaseOldRead.complete(Unit)
        runCurrent()
        assertNull(exchange.completed.value)
        assertTrue(exchange.inProgress.value)
        exchange.exportDestination(null)
        assertEquals(
            LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled),
            exchange.completed.value,
        )
    }

    @Test
    fun aDestinationAwarePayloadIsEncodedForTheFolderItLandsIn() = runTest {
        val folders = mutableListOf<String?>()
        var written: String? = null
        val exchange = model(
            write = { payload, _ -> written = buildString(payload) },
            directory = { destination ->
                assertEquals("content://chosen-document", destination)
                "/storage/emulated/0/Music/Playlists"
            },
        )

        assertTrue(exchange.beginExport { folder, out -> folders += folder; out.append("encoded for $folder") })
        assertEquals(emptyList(), folders, "Nothing is encoded before a destination is chosen")
        exchange.exportDestination("content://chosen-document")
        runCurrent()

        assertEquals(listOf<String?>("/storage/emulated/0/Music/Playlists"), folders)
        assertEquals("encoded for /storage/emulated/0/Music/Playlists", written)
        assertEquals(
            LocalBackupExchangeResult.Export(LocalBackupFileResult.Success(Unit)),
            exchange.completed.value,
        )
    }

    @Test
    fun aDestinationWithoutAKnownFolderIsEncodedWithNone() = runTest {
        val folders = mutableListOf<String?>()
        val exchange = model(write = { payload, _ -> buildString(payload) })

        assertTrue(exchange.beginExport { folder, out -> folders += folder; out.append("payload") })
        exchange.exportDestination("content://cloud-document")
        runCurrent()

        assertEquals(listOf<String?>(null), folders)
    }

    @Test
    fun aCancelledPickNeverRunsTheEncoder() = runTest {
        val exchange = model(write = { payload, _ -> buildString(payload) })

        assertTrue(exchange.beginExport { _, _ -> error("A cancelled export must not encode") })
        exchange.exportDestination(null)
        runCurrent()

        assertEquals(
            LocalBackupExchangeResult.Export(LocalBackupFileResult.Cancelled),
            exchange.completed.value,
        )
    }

    @Test
    fun aFailingEncoderIsReportedAsAFailedExport() = runTest {
        var reachedDestination = false
        val exchange = model(write = { payload, _ ->
            buildString(payload)
            reachedDestination = true
        })

        assertTrue(exchange.beginExport { _, _ -> error("Could not encode the playlist") })
        exchange.exportDestination("content://chosen-document")
        runCurrent()

        val failure = assertIs<LocalBackupExchangeResult.Export>(exchange.completed.value)
        assertEquals(LocalBackupFileResult.Failure("Could not encode the playlist"), failure.result)
        assertFalse(reachedDestination)
        exchange.acknowledge()
        assertFalse(exchange.inProgress.value)
    }

    @Test
    fun anExportThatFailsOrIsLeftBeforeItWritesDoesNotLeaveTheEmptyDocument() = runTest {
        val discarded = mutableListOf<String>()
        val failing = model(write = { _, _ -> error("The provider refused the write") }, discard = { discarded += it })
        assertTrue(failing.beginExport("payload"))
        failing.exportDestination("refused-document")
        runCurrent()
        assertIs<LocalBackupFileResult.Failure>(
            assertIs<LocalBackupExchangeResult.Export>(failing.completed.value).result,
        )
        assertEquals(listOf("refused-document"), discarded)

        val neverWritten = CompletableDeferred<Unit>()
        val left = model(write = { _, _ -> neverWritten.await() }, discard = { discarded += it })
        assertTrue(left.beginExport("payload"))
        left.exportDestination("left-document")
        runCurrent()
        left.abandon()
        runCurrent()
        assertEquals(listOf("refused-document", "left-document"), discarded)
        assertNull(left.completed.value)

        // A document that was filled is asked about too; the platform side removes only an empty one.
        val written = model(discard = { discarded += it })
        assertTrue(written.beginExport("payload"))
        written.exportDestination("written-document")
        runCurrent()
        assertEquals(listOf("refused-document", "left-document"), discarded)
    }

    private fun model(
        handle: SavedStateHandle = SavedStateHandle(),
        write: suspend ((Appendable) -> Unit, String) -> Unit = { _, _ -> },
        read: suspend (String) -> ImportedLocalDocument = { ImportedLocalDocument("document") },
        directory: (String) -> String? = { null },
        discard: suspend (String) -> Unit = {},
    ) = LocalBackupExchangeModel(handle, write, { source, _ -> read(source) }, directory, discard).also(models::add)
}
