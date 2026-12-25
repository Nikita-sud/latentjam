/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.EmbeddedTagFacts
import io.github.nikitasud.latentjam.library.tags.GenreTags
import io.github.nikitasud.latentjam.library.tags.TagFacts
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class GenreEnrichmentTest {
    private val track = TrackDescriptor(
        TrackId("track|with\nseparators 🎧"),
        genre = "Rock",
        year = 2012,
        sourceRevision = "revision|1",
    )
    private val facts = EmbeddedTagFacts(
        genres = listOf("Rock", "Pop"),
        artists = listOf("First artist", "Second artist"),
        originalYear = 1987,
        language = "русский",
        albumArtist = "Various Artists",
        // MediaStore said 2012 for [track]; its year wins, so [enriched] keeps 2012.
        year = 1999,
    )
    private val enriched = track.copy(
        genre = "Rock; Pop",
        artists = facts.artists,
        originalYear = facts.originalYear,
        language = facts.language,
        albumArtist = facts.albumArtist,
    )

    @Test
    fun anMp4FileTheScannerGaveNoLengthGetsItsOwn() = runTest {
        // Apple Lossless on Android: the system cannot decode it, so its scanner reports no length.
        val alac = TrackDescriptor(id = TrackId("alac"), title = "Lossless", fileName = "song.M4A", sourceRevision = "r1")
        val settings = MemorySettings()
        var reads = 0
        val enrichment = GenreEnrichment(settings) { reads++; EmbeddedTagFacts(durationMs = 215_000) }

        assertTrue(enrichment.backfill(listOf(alac)))
        assertEquals(215_000L, enrichment.apply(listOf(alac)).single().durationMs)
        // Remembered: the next launch reads no file, and a fresh instance applies it from the cache.
        assertFalse(enrichment.backfill(listOf(alac)))
        assertEquals(1, reads)
        assertEquals(215_000L, GenreEnrichment(settings) { error("read again") }.apply(listOf(alac)).single().durationMs)
    }

    @Test
    fun aRememberedLengthStandsInWhileAChangedFileWaitsToBeReadAgain() = runTest {
        val alac = TrackDescriptor(id = TrackId("alac"), fileName = "a.m4a", sourceRevision = "r1")
        val settings = MemorySettings()
        GenreEnrichment(settings) { EmbeddedTagFacts(durationMs = 215_000, album = "Blue") }.backfill(listOf(alac))
        // A tag edit: the file's revision moves on, and the library is published before the file is read again.
        val edited = alac.copy(sourceRevision = "r2")
        val applied = GenreEnrichment(settings) { error("not read yet") }.apply(listOf(edited)).single()
        assertEquals(215_000L, applied.durationMs, "the engine keys the track's analysis by its length")
        assertEquals(edited.copy(durationMs = 215_000), applied, "nothing else of the stale line applies")
    }

    @Test
    fun aGenreNumberStoredByAnOlderAppIsReadAsItsNameWithoutReadingTheFile() = runTest {
        // 0.9.9 did not know the numbers from 126 on and stored them as they stood.
        suspend fun shown(stored: String): String? {
            val settings = MemorySettings()
            GenreEnrichment(settings) { EmbeddedTagFacts(genres = listOf("STORED"), album = "Blue") }.backfill(listOf(track))
            settings.trackGenresPayload = settings.trackGenresPayload!!.replace("STORED".hex(), stored.hex())
            val later = GenreEnrichment(settings) { error("the file is not read again") }
            assertFalse(later.backfill(listOf(track)))
            return later.apply(listOf(track)).single().genre
        }
        assertEquals("Heavy Metal", shown("137"))
        assertEquals("Rock; Heavy Metal; Black Metal", shown("Rock; 137; heavy metal; 138"))
        // No known number, a year, and names that only hold a number stay as they are.
        assertEquals("300", shown("300"))
        assertEquals("1980; 80s; Top 40; Pop/Funk", shown("1980; 80s; Top 40; Pop/Funk"))
    }

    @Test
    fun aLengthTheScannerReportedIsNeverReplaced() = runTest {
        val timed = TrackDescriptor(id = TrackId("aac"), fileName = "song.m4a", durationMs = 180_000, sourceRevision = "r1")
        val enrichment = GenreEnrichment(MemorySettings()) { EmbeddedTagFacts(durationMs = 999_000) }
        enrichment.backfill(listOf(timed))
        assertEquals(180_000L, enrichment.apply(listOf(timed)).single().durationMs)
    }

    @Test
    fun aLineWrittenBeforeLengthsWereReadIsReadAgainOnlyForAnMp4FileWithoutOne() = runTest {
        val alac = TrackDescriptor(id = TrackId("alac"), fileName = "a.m4a", sourceRevision = "r1")
        val mp3 = TrackDescriptor(id = TrackId("mp3"), fileName = "b.mp3", sourceRevision = "r1")
        val settings = MemorySettings()
        // The earlier app: it read both files and knew nothing of lengths.
        GenreEnrichment(settings) { EmbeddedTagFacts() }.backfill(listOf(alac, mp3))
        val older = settings.trackGenresPayload!!.lines().joinToString("\n") { line ->
            if (line.count { it == '|' } == 10) line.substringBeforeLast('|') else line
        }
        settings.trackGenresPayload = older
        val read = ArrayList<String>()
        val enrichment = GenreEnrichment(settings) { track -> read += track.id.value; EmbeddedTagFacts(durationMs = 60_000) }
        enrichment.backfill(listOf(alac, mp3))
        assertEquals(listOf("alac"), read, "the MP3's line still answers for it")
        assertEquals(60_000L, enrichment.apply(listOf(alac)).single().durationMs)
        // A file that gives no length is asked once, not at every launch.
        val silent = GenreEnrichment(MemorySettings()) { read += "again"; EmbeddedTagFacts() }
        silent.backfill(listOf(alac))
        silent.backfill(listOf(alac))
        assertEquals(1, read.count { it == "again" })
    }

    @Test
    fun anOggFileCachedBeforeItsWholeHeaderWasReadIsReadAgainOnceAndNoOtherFileIs() = runTest {
        fun file(name: String) = TrackDescriptor(TrackId(name), fileName = name, durationMs = 1_000, sourceRevision = "r1")
        val songs = listOf("a.opus", "b.OGG", "c.oga", "d.mp3", "e.flac", "f.m4a").map(::file)
        val settings = MemorySettings()
        // 0.9.9: the first 64 KB of an Ogg file, where a cover hid the genres behind it.
        GenreEnrichment(settings) { EmbeddedTagFacts(language = "eng") }.backfill(songs)
        settings.trackGenresPayload = settings.trackGenresPayload!!.lines().joinToString("\n") { line ->
            line.split('|').take(10).joinToString("|")
        }
        val read = ArrayList<String>()
        val upgraded = GenreEnrichment(settings) { read += it.id.value; EmbeddedTagFacts(genres = listOf("Rock", "Jazz")) }
        assertEquals("eng", upgraded.apply(songs).first().language, "what is known stays until the file is read again")
        upgraded.backfill(songs)
        assertEquals(listOf("a.opus", "b.OGG", "c.oga"), read)
        assertEquals("Rock; Jazz", upgraded.apply(songs).first().genre)
        GenreEnrichment(settings) { error("read once") }.backfill(songs)
        // An older app takes ten or eleven fields, the last a number of milliseconds or nothing it knows.
        for (line in settings.trackGenresPayload!!.lines().filter { it.isNotEmpty() }) {
            val fields = line.split('|')
            assertTrue(fields.size == 10 || fields.size == 11 && fields[10].toLongOrNull() == null, line)
        }
    }

    @Test
    fun failedCacheWriteKeepsFactsAndRetriesWithoutReadingFilesAgain() = runTest {
        val settings = MemorySettings().apply { failWrites = true }
        var reads = 0
        val enrichment = GenreEnrichment(settings) { reads++; facts }

        assertTrue(enrichment.backfill(listOf(track)))
        assertEquals(listOf(enriched), enrichment.apply(listOf(track)))
        assertNull(settings.trackGenresPayload)
        assertEquals(1, settings.writeAttempts)

        settings.failWrites = false
        assertFalse(enrichment.backfill(listOf(enriched)))
        assertEquals(1, reads)
        assertEquals(2, settings.writeAttempts)
        val restarted = GenreEnrichment(settings) { error("a persisted file must stay warm") }
        assertEquals(listOf(enriched), restarted.apply(listOf(track)))
        assertFalse(restarted.backfill(listOf(enriched)))
        assertEquals(2, settings.writeAttempts)
    }

    @Test
    fun aLargePassSavesAsItGoesAndALaterPassReadsNothing() = runTest {
        val settings = MemorySettings()
        var reads = 0
        val enrichment = GenreEnrichment(settings) { reads++; facts }
        val library = (0 until 9_000).map { TrackDescriptor(TrackId("t$it"), genre = "Rock", sourceRevision = "r$it") }

        assertTrue(enrichment.backfill(library))
        assertEquals(9_000, reads)
        // Saved in chunks along the way (nine: eight of 1,024 + the rest), every song in the end.
        assertEquals(9, settings.writeAttempts)
        val restarted = GenreEnrichment(settings) { error("every file was saved") }
        assertFalse(restarted.backfill(library))
        assertEquals(library.map { it.id }, restarted.apply(library).map { it.id })
        assertEquals("Rock; Pop", restarted.apply(library).last().genre)

        // A changed revision is read again; the rest stay warm.
        val changed = library.mapIndexed { index, track -> if (index == 4_500) track.copy(sourceRevision = "new") else track }
        val again = GenreEnrichment(settings) { reads++; facts }
        again.backfill(changed)
        assertEquals(9_001, reads)
    }

    @Test
    fun cancellationIsNeverSwallowedByCachePersistence() = runTest {
        val settings = MemorySettings().apply { cancelWrites = true }
        val enrichment = GenreEnrichment(settings) { facts }
        assertFailsWith<CancellationException> { enrichment.backfill(listOf(track)) }
        settings.cancelWrites = false
        enrichment.backfill(listOf(track))
        assertEquals(2, settings.writeAttempts)
    }

    @Test
    fun languageSurvivesRestartAndRemovedTagsDisappearAfterRevisionChange() = runTest {
        val settings = MemorySettings()
        GenreEnrichment(settings) { facts }.backfill(listOf(track))
        var reads = 0
        val restarted = GenreEnrichment(settings) { reads++; EmbeddedTagFacts() }
        assertEquals(listOf(enriched), restarted.apply(listOf(track)))
        assertFalse(restarted.backfill(listOf(enriched)))
        assertEquals(0, reads)

        val retagged = track.copy(sourceRevision = "revision|2")
        assertEquals(listOf(retagged), restarted.apply(listOf(retagged)))
        assertFalse(restarted.backfill(listOf(retagged)))
        assertEquals(1, reads)
        val afterRemoval = GenreEnrichment(settings) { error("empty facts also stay warm") }
        assertEquals(listOf(retagged), afterRemoval.apply(listOf(retagged)))
        assertFalse(afterRemoval.backfill(listOf(retagged)))
    }

    @Test
    fun v2CacheIsReadAgainOnceToLearnLanguage() = runTest {
        val settings = MemorySettings()
        GenreEnrichment(settings) { facts }.backfill(listOf(track))
        settings.trackGenresPayload = settings.trackGenresPayload!!
            .replaceFirst("v6|", "v2|").substringBeforeLast('|').substringBeforeLast('|').substringBeforeLast('|').substringBeforeLast('|')
        var reads = 0
        val upgraded = GenreEnrichment(settings) { reads++; facts }
        assertEquals(listOf(track), upgraded.apply(listOf(track)))
        assertTrue(upgraded.backfill(listOf(track)))
        assertEquals(listOf(enriched), upgraded.apply(listOf(track)))
        assertEquals(1, reads)
        val restarted = GenreEnrichment(settings) { error("upgrade already persisted") }
        assertFalse(restarted.backfill(listOf(enriched)))
    }

    @Test
    fun aV3CacheIsReadAgainOnceToLearnTheAlbumArtist() = runTest {
        val settings = MemorySettings()
        GenreEnrichment(settings) { facts }.backfill(listOf(track))
        settings.trackGenresPayload = settings.trackGenresPayload!!
            .replaceFirst("v6|", "v3|").substringBeforeLast('|').substringBeforeLast('|').substringBeforeLast('|')
        var reads = 0
        val upgraded = GenreEnrichment(settings) { reads++; facts }
        assertTrue(upgraded.backfill(listOf(track)))
        assertEquals(listOf(enriched), upgraded.apply(listOf(track)))
        assertEquals(1, reads)
    }

    @Test
    fun aSongWhoseFileNamesNoAlbumBorrowsNoAlbumCover() = runTest {
        val settings = MemorySettings()
        val inFolder = track.copy(album = "TAMIL", artworkUri = "song-cover+album")
        val enrichment = GenreEnrichment(settings, ownCover = { uri, _ -> uri.removeSuffix("+album") }) { EmbeddedTagFacts() }
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
        assertTrue(enrichment.backfill(listOf(inFolder)))
        // Only the cover changes: the scanner's folder-named album still lists the song.
        val ownCover = inFolder.copy(artworkUri = "song-cover")
        assertEquals(listOf(ownCover), enrichment.apply(listOf(inFolder)))

        val restarted = GenreEnrichment(settings, ownCover = { uri, _ -> uri.removeSuffix("+album") }) { error("a persisted file must stay warm") }
        assertEquals(listOf(ownCover), restarted.apply(listOf(inFolder)))
    }

    /** A song as Android's scanner files one whose file names no album: under its folder's name, with that "album's" cover. */
    private val inFolder = track.copy(
        album = "TAMIL",
        folderPath = "Music/TAMIL",
        artworkUri = "song-cover+album",
        albumArtworkUri = "folder-cover",
    )
    private val stripped: (String, String?) -> String = { uri, _ -> uri.removeSuffix("+album") }

    @Test
    fun aFolderNameIsNotAnAlbum() = runTest {
        // Issue #39: the file was read whole and names no album, so the folder's name is not one.
        val settings = MemorySettings()
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) { EmbeddedTagFacts() }
        // Not read yet: what the scanner said stands until the file has answered.
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
        assertTrue(enrichment.backfill(listOf(inFolder)))
        val albumless = inFolder.copy(album = null, scannerAlbum = "TAMIL", artworkUri = "song-cover")
        assertEquals(listOf(albumless), enrichment.apply(listOf(inFolder)))
        // Applied to its own result it changes nothing, and the file is not read again.
        assertEquals(listOf(albumless), enrichment.apply(listOf(albumless)))
        val restarted = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) { error("a persisted file must stay warm") }
        assertFalse(restarted.backfill(listOf(inFolder)))
        assertEquals(listOf(albumless), restarted.apply(listOf(inFolder)))
    }

    @Test
    fun aFileThatCannotTellItsAlbumKeepsWhatTheScannerSaid() = runTest {
        // A tag read in part, a tag the strict reader refuses, a container no reader judges (WAV): the scanner
        // may have read a real album that happens to be the folder's name ("Artist/Album/01.wav"), so nothing is
        // taken away. Flipped after review: such a file used to lose a folder-named album.
        val settings = MemorySettings()
        var reads = 0
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            reads++
            EmbeddedTagFacts(albumKnown = false)
        }
        val elsewhere = inFolder.copy(id = TrackId("elsewhere"), album = "Abbey Road")
        assertFalse(enrichment.backfill(listOf(inFolder, elsewhere)))
        val applied = enrichment.apply(listOf(inFolder, elsewhere))
        assertEquals(listOf(inFolder, elsewhere), applied)
        assertTrue(applied[0] === inFolder && applied[1] === elsewhere)
        // Remembered as "cannot tell", so the file is read once: a build that knows only 0 and 1 reads it as "names one".
        assertTrue(settings.trackGenresPayload!!.lines().all { it.endsWith("|2") })
        val restarted = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) { error("read once") }
        assertFalse(restarted.backfill(listOf(inFolder, elsewhere)))
        assertEquals(listOf(inFolder, elsewhere), restarted.apply(listOf(inFolder, elsewhere)))
        assertEquals(2, reads)
    }

    @Test
    fun anAlbumTheFileNamesStaysEvenWhenItsFolderHasTheSameName() = runTest {
        // "Thriller/01.mp3" tagged "Thriller": the descriptor is the scan's, field for field.
        val settings = MemorySettings()
        val tagged = inFolder.copy(album = "Thriller", folderPath = "Michael Jackson/Thriller")
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            EmbeddedTagFacts(album = "Thriller")
        }
        assertFalse(enrichment.backfill(listOf(tagged)))
        val applied = enrichment.apply(listOf(tagged))
        assertEquals(listOf(tagged), applied)
        assertTrue(applied.single() === tagged)
    }

    @Test
    fun aSavedTagDoesNotBringTheFolderBackAsTheAlbum() = runTest {
        // The title of an album-less song is edited: the scan after the save meets a line of the old revision.
        // While the scanner still says the folder's name, that line's "no album" stands, and nothing flashes.
        val settings = MemorySettings()
        var reads = 0
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) {
            reads++
            EmbeddedTagFacts()
        }
        enrichment.backfill(listOf(inFolder))
        val saved = inFolder.copy(title = "A new title", sourceRevision = "revision|2")
        val albumless = saved.copy(album = null, scannerAlbum = "TAMIL", artworkUri = "song-cover")
        assertEquals(listOf(albumless), enrichment.apply(listOf(saved)))
        // The re-read says the same: nothing is published a second time.
        assertFalse(enrichment.backfill(listOf(albumless)))
        assertEquals(2, reads)
        assertEquals(listOf(albumless), enrichment.apply(listOf(saved)))
    }

    @Test
    fun anAlbumTypedIntoAnAlbumlessSongIsShownAtOnce() = runTest {
        // The scanner's album is no longer the folder's name: it came from the file, whatever the old line said.
        val settings = MemorySettings()
        GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) { EmbeddedTagFacts() }.backfill(listOf(inFolder))
        val typed = inFolder.copy(album = "Kaadhal", sourceRevision = "revision|2")
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            EmbeddedTagFacts(album = "Kaadhal")
        }
        assertEquals(listOf(typed), enrichment.apply(listOf(typed)))
        assertFalse(enrichment.backfill(listOf(typed)))
        assertEquals(listOf(typed), enrichment.apply(listOf(typed)))
    }

    @Test
    fun anAlbumTypedThatIsTheFoldersNameComesBackWithTheReRead() = runTest {
        // The one case the scanner's text cannot settle: the old line holds until the file is read again,
        // and then the album the scan reported is given back without waiting for another scan.
        val settings = MemorySettings()
        var facts = EmbeddedTagFacts()
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) { facts }
        enrichment.backfill(listOf(inFolder))
        val typed = inFolder.copy(sourceRevision = "revision|2")
        val published = enrichment.apply(listOf(typed))
        assertEquals(listOf(typed.copy(album = null, scannerAlbum = "TAMIL", artworkUri = "song-cover")), published)
        facts = EmbeddedTagFacts(album = "TAMIL")
        assertTrue(enrichment.backfill(published))
        // The album and its identity are back; the cover keeps to the song's own until the next scan.
        assertEquals(listOf(typed.copy(artworkUri = "song-cover")), enrichment.apply(published))
        assertEquals(listOf(typed), enrichment.apply(listOf(typed)))
    }

    private val mpegAudio = byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0x64) + ByteArray(1024)

    /** An ID3v2.3 tag holding one text frame, under the header's [flags]. */
    private fun id3v23(frameName: String, value: String, flags: Int): ByteArray {
        val text = byteArrayOf(0) + value.encodeToByteArray()
        val frame = frameName.encodeToByteArray() + byteArrayOf(0, 0, 0, text.size.toByte(), 0, 0) + text
        return "ID3".encodeToByteArray() + byteArrayOf(3, 0, flags.toByte(), 0, 0, 0, frame.size.toByte()) + frame
    }

    @Test
    fun aTagTheReaderRefusesKeepsTheAlbumTheScannerReadFromIt() = runTest {
        // "Abbey Road/01.mp3" tagged "Abbey Road", in a tag with the unsynchronisation flag: the strict reader
        // refuses it, Android's scanner reads it. The album is the file's own and must stay, with its cover.
        assertEquals("Abbey Road", TagFacts.embedded(ByteArraySource(id3v23("TALB", "Abbey Road", flags = 0) + mpegAudio))?.album)
        val file = id3v23("TALB", "Abbey Road", flags = 0x80) + mpegAudio
        val tagged = inFolder.copy(album = "Abbey Road", folderPath = "The Beatles/Abbey Road")
        val settings = MemorySettings()
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            TagFacts.embedded(ByteArraySource(file))
        }
        assertFalse(enrichment.backfill(listOf(tagged)))
        val applied = enrichment.apply(listOf(tagged)).single()
        assertTrue(applied === tagged)
        assertEquals("song-cover+album", applied.artworkUri)
        // Remembered, so the file is not opened again at every publish.
        assertTrue(settings.trackGenresPayload!!.endsWith("|2"))
        assertFalse(enrichment.backfill(listOf(tagged)))
    }

    @Test
    fun onlyAFileReadWholeThatNamesNoAlbumLosesAFolderName() = runTest {
        val albumless = inFolder.copy(album = null, scannerAlbum = "TAMIL", artworkUri = "song-cover")
        val id3v1 = ByteArray(128).also { "TAG".encodeToByteArray().copyInto(it) }
        val readWhole = mapOf(
            "an untagged MP3" to mpegAudio,
            "an ID3v1 trailer without an album" to mpegAudio + id3v1,
            "an ID3v2 tag without TALB" to id3v23("TIT2", "A title", flags = 0) + mpegAudio,
        )
        for ((kind, file) in readWhole) {
            val enrichment = GenreEnrichment(MemorySettings(), ownCover = stripped, folderAlbums = true) {
                TagFacts.embedded(ByteArraySource(file))
            }
            assertTrue(enrichment.backfill(listOf(inFolder)), kind)
            assertEquals(listOf(albumless), enrichment.apply(listOf(inFolder)), kind)
        }
        // A container no reader judges: the scanner's album stands, as 0.9.5 showed it.
        val wave = "RIFF".encodeToByteArray() + ByteArray(4) + "WAVEfmt ".encodeToByteArray() + ByteArray(64)
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            TagFacts.embedded(ByteArraySource(wave))
        }
        assertFalse(enrichment.backfill(listOf(inFolder)))
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
    }

    @Test
    fun whatSmartRanksWithIsStillWhatTheScannerSaid() = runTest {
        // Owner's limit: SMART's inputs stay as in 0.9.5. The listener sees no album; SMART reads the scanner's.
        val tagged = inFolder.copy(id = TrackId("tagged"), album = "Thriller", folderPath = "Michael Jackson/Thriller")
        val unread = inFolder.copy(id = TrackId("unread"))
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = stripped, folderAlbums = true) { track ->
            when (track.id.value) {
                "tagged" -> EmbeddedTagFacts(album = "Thriller")
                "unread" -> null
                else -> EmbeddedTagFacts()
            }
        }
        enrichment.backfill(listOf(inFolder, tagged, unread))
        val (albumless, named, unjudged) = enrichment.apply(listOf(inFolder, tagged, unread))

        assertNull(albumless.album)
        assertEquals("TAMIL", albumless.scannerAlbum)
        assertEquals(inFolder.album, albumless.rankingAlbum)
        // Nothing else SMART reads moved: with the album and the cover put back it is the scan's descriptor.
        assertEquals(inFolder, albumless.copy(album = inFolder.album, scannerAlbum = null, artworkUri = inFolder.artworkUri))
        // A track nobody corrected carries nothing extra: its ranking album is its album.
        for ((scan, applied) in listOf(tagged to named, unread to unjudged)) {
            assertTrue(applied === scan)
            assertNull(applied.scannerAlbum)
            assertEquals(applied.album, applied.rankingAlbum)
        }
        assertEquals("Blue", TrackDescriptor(TrackId("plain"), album = "Blue").rankingAlbum)
        assertNull(TrackDescriptor(TrackId("plain")).rankingAlbum)
    }

    /** [inFolder]'s folder as a mark names it. */
    private val tamilFolder = AlbumFolders.keyOf(inFolder.storageVolume, inFolder.folderPath)

    @Test
    fun aFolderMarkedAsAnAlbumIsOneAgain() = runTest {
        // 0.9.7: a folder that is one album of untagged files. Its songs keep the folder's name as their album and
        // fall back to the album's cover as a song that names its album does; the mark is read at every pass, and no
        // file is read for it.
        val settings = MemorySettings()
        var marked = emptySet<String>()
        var reads = 0
        val second = inFolder.copy(id = TrackId("second"), title = "Second")
        val scan = listOf(inFolder, second)
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true, albumFolders = { marked }) {
            reads++
            EmbeddedTagFacts()
        }
        enrichment.backfill(scan)
        val unmarked = enrichment.apply(scan)
        assertEquals(listOf(null, null), unmarked.map { it.album })
        assertEquals(listOf("song-cover", "song-cover"), unmarked.map { it.artworkUri })
        assertTrue(LibraryCatalog.build(unmarked).albums.isEmpty())

        marked = setOf(tamilFolder)
        val shown = enrichment.apply(scan)
        // The scan's own descriptors: nothing about them is changed at all.
        assertEquals(scan, shown)
        assertTrue(shown.indices.all { shown[it] === scan[it] })
        val album = LibraryCatalog.build(shown).albums.single()
        assertEquals("TAMIL", album.title)
        assertEquals(2, album.tracks.size)
        assertEquals("song-cover+album", album.artworkUri)
        assertFalse(enrichment.backfill(shown))

        marked = emptySet()
        assertEquals(unmarked, enrichment.apply(scan))
        assertEquals(2, reads)
    }

    @Test
    fun aFolderMarkedAsAnAlbumMarksTrackCoversToPreferEmbeddedArtEvenBeforeBackfill() = runTest {
        val settings = MemorySettings()
        val marked = setOf(tamilFolder)
        val firstScan = inFolder.copy(artworkUri = "track:42+album:7")
        val secondScan = inFolder.copy(id = TrackId("second"), title = "Second", artworkUri = "track:43+album:7", sourceRevision = "revision|2")
        val enrichment = GenreEnrichment(
            settings = settings,
            ownCover = stripped,
            markedCover = { uri, rev -> "$uri?own=1&rev=$rev" },
            folderAlbums = true,
            albumFolders = { marked },
        ) { EmbeddedTagFacts() }

        // Even before backfill runs, a marked folder's tracks carry the own-embedded-first marker.
        val beforeBackfill = enrichment.apply(listOf(firstScan, secondScan))
        assertEquals(
            listOf("track:42+album:7?own=1&rev=revision|1", "track:43+album:7?own=1&rev=revision|2"),
            beforeBackfill.map { it.artworkUri },
        )

        enrichment.backfill(listOf(firstScan, secondScan))
        val afterBackfill = enrichment.apply(listOf(firstScan, secondScan))
        assertEquals(listOf("TAMIL", "TAMIL"), afterBackfill.map { it.album })
        assertEquals(
            listOf("track:42+album:7?own=1&rev=revision|1", "track:43+album:7?own=1&rev=revision|2"),
            afterBackfill.map { it.artworkUri },
        )
    }

    @Test
    fun aMarkIsForItsOwnFolderOnly() = runTest {
        // A mixed "Download" beside it, a folder of the same name on a card, a folder inside the marked one and
        // the folder above it all stay as 0.9.6 shows them.
        fun file(id: String, folder: String, volume: String? = null) = inFolder.copy(
            id = TrackId(id),
            album = folder.substringAfterLast('/'),
            folderPath = folder,
            storageVolume = volume,
        )
        val scan = listOf(
            file("album", "Music/Live", "external_primary"),
            file("download", "Download", "external_primary"),
            file("card", "Music/Live", "1a2b-3c4d"),
            file("inside", "Music/Live/Bonus", "external_primary"),
            file("above", "Music", "external_primary"),
        )
        val enrichment = GenreEnrichment(
            MemorySettings(),
            ownCover = stripped,
            folderAlbums = true,
            albumFolders = { setOf("external_primary:Music/Live") },
        ) { EmbeddedTagFacts() }
        enrichment.backfill(scan)
        val shown = enrichment.apply(scan)
        assertEquals(listOf("Live", null, null, null, null), shown.map { it.album })
        assertEquals(
            listOf("song-cover+album", "song-cover", "song-cover", "song-cover", "song-cover"),
            shown.map { it.artworkUri },
        )
        assertEquals(listOf("Live"), LibraryCatalog.build(shown).albums.map { it.title })
    }

    @Test
    fun aMarkLeavesFilesThatNameTheirAlbumAsTheyAre() = runTest {
        // Only a file that names no album is the mark's business: a tagged one in the same folder keeps its album.
        val tagged = inFolder.copy(id = TrackId("tagged"), album = "Kaadhal")
        val scan = listOf(inFolder, tagged)
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = stripped, folderAlbums = true, albumFolders = { setOf(tamilFolder) }) {
            if (it.id.value == "tagged") EmbeddedTagFacts(album = "Kaadhal") else EmbeddedTagFacts()
        }
        enrichment.backfill(scan)
        assertEquals(listOf("TAMIL", "Kaadhal"), enrichment.apply(scan).map { it.album })
    }

    @Test
    fun aSavedTagInAMarkedFolderKeepsTheFolderAsTheAlbum() = runTest {
        // The line is of the old revision and says "names no album": in a marked folder that takes nothing away
        // while the file waits to be read again, and nothing once it was.
        val settings = MemorySettings()
        var marked = setOf(tamilFolder)
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true, albumFolders = { marked }) { EmbeddedTagFacts() }
        enrichment.backfill(listOf(inFolder))
        val saved = inFolder.copy(title = "A new title", sourceRevision = "revision|2")
        val waiting = enrichment.apply(listOf(saved))
        assertTrue(waiting.single() === saved)
        assertFalse(enrichment.backfill(waiting))
        assertEquals(listOf(saved), enrichment.apply(listOf(saved)))
        // Unmarked, the same line holds the folder back as in 0.9.6.
        marked = emptySet()
        assertEquals(listOf(saved.copy(album = null, scannerAlbum = "TAMIL", artworkUri = "song-cover")), enrichment.apply(listOf(saved)))
    }

    @Test
    fun aMarkChangesNothingSmartRanksWith() = runTest {
        // Owner's limit: SMART's inputs stay as they are. Marked or not, the album it ranks with is the scanner's,
        // and a marked folder's song is the scan's descriptor itself.
        var marked = emptySet<String>()
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = stripped, folderAlbums = true, albumFolders = { marked }) { EmbeddedTagFacts() }
        enrichment.backfill(listOf(inFolder))
        val unmarked = enrichment.apply(listOf(inFolder)).single()
        marked = setOf(tamilFolder)
        val inAlbum = enrichment.apply(listOf(inFolder)).single()

        assertEquals("TAMIL", unmarked.rankingAlbum)
        assertEquals("TAMIL", inAlbum.rankingAlbum)
        assertNull(inAlbum.scannerAlbum)
        assertTrue(inAlbum === inFolder)
        // Nothing but the album shown and the cover differs between the two.
        assertEquals(inAlbum, unmarked.copy(album = unmarked.rankingAlbum, scannerAlbum = null, artworkUri = inFolder.artworkUri))
    }

    @Test
    fun whereTheScannerNamesNoAlbumAfterAFolderAMarkGivesNone() = runTest {
        // iOS: a folder never was an album there, so 0.9.6 took nothing away and a mark has nothing to give back.
        // Naming one after the folder would change the album SMART ranks with.
        val imported = track.copy(folderPath = "Imported/Live", artworkUri = "own-cover")
        var asked = 0
        val enrichment = GenreEnrichment(
            MemorySettings(),
            ownCover = { uri, _ -> uri },
            folderAlbums = false,
            albumFolders = { asked++; setOf(AlbumFolders.keyOf(null, "Imported/Live")) },
        ) { EmbeddedTagFacts() }
        enrichment.backfill(listOf(imported))
        val shown = enrichment.apply(listOf(imported)).single()
        assertTrue(shown === imported)
        assertNull(shown.album)
        assertNull(shown.rankingAlbum)
        // The marks are not even read there: a set restored from an Android backup has no say.
        assertEquals(0, asked)
        // Nor does a mark change which cover such a song is given: it is treated as any file that names no album.
        val stripping = GenreEnrichment(
            MemorySettings(),
            ownCover = stripped,
            folderAlbums = false,
            albumFolders = { setOf(tamilFolder) },
        ) { EmbeddedTagFacts() }
        stripping.backfill(listOf(inFolder))
        assertEquals(listOf(inFolder.copy(artworkUri = "song-cover")), stripping.apply(listOf(inFolder)))
    }

    @Test
    fun theMarksAreTheOnesTheSettingsHold() = runTest {
        // The app builds the enrichment from its settings alone, in four places: a mark stored there is the mark
        // applied, at the next pass, with nothing handed over.
        val marks = MutableStateFlow(emptySet<String>())
        val settings = object : AppSettings by MemorySettings() {
            override val albumFolders = marks
            override fun setAlbumFolders(folders: Set<String>) { marks.value = folders }
        }
        val enrichment = GenreEnrichment(settings, ownCover = stripped, folderAlbums = true) { EmbeddedTagFacts() }
        enrichment.backfill(listOf(inFolder))
        assertNull(enrichment.apply(listOf(inFolder)).single().album)
        settings.setAlbumFolders(setOf(tamilFolder))
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
        settings.setAlbumFolders(emptySet())
        assertNull(enrichment.apply(listOf(inFolder)).single().album)
    }

    @Test
    fun whereTheScannerNamesNoAlbumAfterAFolderTheAlbumIsTheFiles() = runTest {
        // iOS: an album comes from the file or the Music library, whatever the folder is called.
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = { uri, _ -> uri }, folderAlbums = false) {
            EmbeddedTagFacts(albumKnown = false)
        }
        assertFalse(enrichment.backfill(listOf(inFolder)))
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
    }

    @Test
    fun aSongOfNoAlbumIsVersionedByItsOwnRevision() = runTest {
        val seen = ArrayList<String?>()
        val enrichment = GenreEnrichment(MemorySettings(), ownCover = { uri, revision -> seen += revision; uri }, folderAlbums = true) {
            EmbeddedTagFacts()
        }
        enrichment.backfill(listOf(inFolder))
        enrichment.apply(listOf(inFolder))
        assertTrue(seen.isNotEmpty() && seen.all { it == inFolder.sourceRevision })
    }

    @Test
    fun onlyTheNameOfTheFilesOwnFolderCountsAsAFolderName() {
        assertTrue(albumIsFolderName("Rock", "Music/Rock", "external_primary"))
        assertTrue(albumIsFolderName("Rock", "Rock", null))
        assertTrue(albumIsFolderName(" Rock ", "Music/Rock/", null))
        assertFalse(albumIsFolderName("rock", "Music/Rock", null))
        assertFalse(albumIsFolderName("Music", "Music/Rock", null))
        assertFalse(albumIsFolderName(null, "Music/Rock", null))
        assertFalse(albumIsFolderName("", "", null))
        // The scanner's text was repaired, the path was not.
        assertTrue(albumIsFolderName("Grüße", "Music/GrÃ¼ÃŸe", null))
        // A file in a volume's root: the mount point's name, the user's number or the card's id.
        assertTrue(albumIsFolderName("0", null, "external_primary"))
        assertTrue(albumIsFolderName("10", null, "external_primary"))
        assertFalse(albumIsFolderName("1989", null, "external_primary"))
        assertFalse(albumIsFolderName("Blue", null, "external_primary"))
        assertTrue(albumIsFolderName("1A2B-3C4D", null, "1a2b-3c4d"))
        assertFalse(albumIsFolderName("0", null, "1a2b-3c4d"))
    }

    @Test
    fun aSongWhoseFileNamesItsAlbumKeepsTheAlbumCoverFallback() = runTest {
        val settings = MemorySettings()
        val tagged = track.copy(album = "Abbey Road", artworkUri = "song-cover+album")
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }) { EmbeddedTagFacts(album = "Abbey Road") }
        assertFalse(enrichment.backfill(listOf(tagged)))
        assertEquals(listOf(tagged), enrichment.apply(listOf(tagged)))
        val restarted = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }) { error("a persisted file must stay warm") }
        assertEquals(listOf(tagged), restarted.apply(listOf(tagged)))
    }

    @Test
    fun aTagReadInPartKeepsTheAlbumCoverFallback() = runTest {
        val settings = MemorySettings()
        val partial = track.copy(artworkUri = "song-cover+album")
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }) { EmbeddedTagFacts(albumKnown = false) }
        enrichment.backfill(listOf(partial))
        assertEquals(listOf(partial), enrichment.apply(listOf(partial)))
    }

    @Test
    fun aFileThatCouldNotBeOpenedKeepsWhatTheScannerSaid() = runTest {
        // Narrowed with issue #39: null is now only "the file did not open" (a file that opened always answers,
        // see aFileThatCannotTellItsAlbumLosesOnlyAFolderName). Nothing was learned, so nothing is taken away,
        // not even a folder's name, and the file is tried again.
        val settings = MemorySettings()
        var reads = 0
        val enrichment = GenreEnrichment(settings, ownCover = { _, _ -> error("never stripped") }, folderAlbums = true) {
            reads++
            null
        }
        assertFalse(enrichment.backfill(listOf(inFolder)))
        assertEquals(listOf(inFolder), enrichment.apply(listOf(inFolder)))
        assertFalse(enrichment.backfill(listOf(inFolder)))
        assertEquals(2, reads)
    }

    @Test
    fun aV5CacheStillAppliesWhileItsFilesAreReadAgain() = runTest {
        val settings = MemorySettings()
        val inFolder = track.copy(artworkUri = "song-cover+album")
        GenreEnrichment(settings, ownCover = { uri, _ -> uri.removeSuffix("+album") }) { facts }.backfill(listOf(inFolder))
        settings.trackGenresPayload = settings.trackGenresPayload!!
            .replaceFirst("v6|", "v5|").substringBeforeLast('|')
        var reads = 0
        val upgraded = GenreEnrichment(settings, ownCover = { uri, _ -> uri.removeSuffix("+album") }) { reads++; facts }
        // Before the re-read: the v5 facts apply, and the album fallback is kept.
        assertEquals(listOf(enriched.copy(artworkUri = "song-cover+album")), upgraded.apply(listOf(inFolder)))
        assertTrue(upgraded.backfill(listOf(inFolder)))
        assertEquals(listOf(enriched.copy(artworkUri = "song-cover")), upgraded.apply(listOf(inFolder)))
        assertEquals(1, reads)
        val restarted = GenreEnrichment(settings, ownCover = { uri, _ -> uri.removeSuffix("+album") }) { error("re-read once only") }
        assertFalse(restarted.backfill(listOf(inFolder)))
    }

    @Test
    fun aSaveKeepsTheV5LinesItDoesNotReplace() = runTest {
        val settings = MemorySettings()
        val other = track.copy(id = TrackId("other"), sourceRevision = "r2")
        GenreEnrichment(settings) { facts }.backfill(listOf(track, other))
        // Both lines become v5; then only [other] is read again and saved.
        settings.trackGenresPayload = settings.trackGenresPayload!!.lines()
            .joinToString("\n") { it.replaceFirst("v6|", "v5|").substringBeforeLast('|') }
        GenreEnrichment(settings) { facts }.backfill(listOf(other))
        val lines = settings.trackGenresPayload!!.lines()
        assertEquals(1, lines.count { it.startsWith("v5|") }, "the untouched song's v5 line stays")
        assertEquals(1, lines.count { it.startsWith("v6|") })
    }

    @Test
    fun aPassCutShortKeepsWhatItSaved() = runTest {
        val settings = MemorySettings()
        val library = List(1030) { track.copy(id = TrackId("t$it")) }
        var reads = 0
        assertFailsWith<CancellationException> {
            GenreEnrichment(settings) {
                if (reads++ == 1027) throw CancellationException("closed")
                facts
            }.backfill(library)
        }
        var rereads = 0
        GenreEnrichment(settings) { rereads++; facts }.backfill(library)
        // Saved every 1,024 files: only what came after the last save is read again.
        assertEquals(1030 - 1024, rereads)
    }

    @Test
    fun aV4CacheIsReadAgainOnceToLearnTheFilesYear() = runTest {
        val settings = MemorySettings()
        val undated = track.copy(year = null)
        GenreEnrichment(settings) { facts }.backfill(listOf(undated))
        settings.trackGenresPayload = settings.trackGenresPayload!!
            .replaceFirst("v6|", "v4|").substringBeforeLast('|').substringBeforeLast('|')
        var reads = 0
        val upgraded = GenreEnrichment(settings) { reads++; facts }
        assertEquals(listOf(undated), upgraded.apply(listOf(undated)))
        assertTrue(upgraded.backfill(listOf(undated)))
        assertEquals(listOf(enriched.copy(year = 1999)), upgraded.apply(listOf(undated)))
        assertEquals(1, reads)
        val restarted = GenreEnrichment(settings) { error("upgrade already persisted") }
        assertEquals(listOf(enriched.copy(year = 1999)), restarted.apply(listOf(undated)))
        assertFalse(restarted.backfill(listOf(enriched.copy(year = 1999))))
    }

    @Test
    fun theFilesYearFillsInWhenTheSystemScannerHasNone() = runTest {
        // Android 16's MediaStore leaves YEAR empty for every MP3, FLAC and Opus file.
        val settings = MemorySettings()
        val undated = track.copy(year = null)
        val yearOnly = EmbeddedTagFacts(year = 1997)
        val enrichment = GenreEnrichment(settings) { yearOnly }
        assertTrue(enrichment.backfill(listOf(undated)))
        assertEquals(listOf(undated.copy(year = 1997)), enrichment.apply(listOf(undated)))
        val restarted = GenreEnrichment(settings) { error("the year is remembered") }
        assertEquals(listOf(undated.copy(year = 1997)), restarted.apply(listOf(undated)))
        assertFalse(restarted.backfill(listOf(undated.copy(year = 1997))))
    }

    @Test
    fun theSystemScannersYearWinsOverTheFilesYear() = runTest {
        val settings = MemorySettings()
        val enrichment = GenreEnrichment(settings) { EmbeddedTagFacts(year = 1997) }
        // Nothing new is learned, so no reload is requested.
        assertFalse(enrichment.backfill(listOf(track)))
        assertEquals(listOf(track), enrichment.apply(listOf(track)))
        assertEquals(2012, enrichment.apply(listOf(track)).single().year)
    }

    @Test
    fun corruptLanguageFieldRetriesOnlyTheDamagedCacheEntry() = runTest {
        for (corrupt in listOf("zz", "a", "ff")) {
            val settings = MemorySettings()
            val other = track.copy(id = TrackId("other"))
            GenreEnrichment(settings) { facts }.backfill(listOf(track, other))
            val lines = settings.trackGenresPayload!!.lines()
            // Keep the second entry intact, so corruption cannot flush unrelated cached facts.
            val damagedId = lines.first().split('|')[1]
            val fields = lines.first().split('|').toMutableList()
            fields[6] = corrupt
            settings.trackGenresPayload = fields.joinToString("|") + "\n" + lines.last()
            val reads = mutableListOf<TrackDescriptor>()
            val restarted = GenreEnrichment(settings) { reads += it; facts }
            assertTrue(restarted.backfill(listOf(track, other)))
            assertEquals(1, reads.size)
            assertEquals(damagedId, reads.single().id.value.hex())
            assertEquals(listOf(enriched, enriched.copy(id = other.id)), restarted.apply(listOf(track, other)))
        }
    }

    @Test
    fun namesGarbledByTheOldTagReaderAreRepairedFromTheCacheWithoutReadingFiles() = runTest {
        // 0.6.0 decoded UTF-8 in Latin-1 ID3 frames as Latin-1 and cached what it got.
        val settings = MemorySettings()
        GenreEnrichment(settings) {
            EmbeddedTagFacts(
                genres = listOf("HÃ¶rspiel", "Rock"),
                artists = listOf("MÃ¶tley CrÃ¼e", "Plain"),
                language = "FranÃ§ais",
            )
        }.backfill(listOf(track))
        val scanned = track.copy(genre = "Hörspiel")
        val restarted = GenreEnrichment(settings) { error("the cache must be repaired, not re-read") }
        assertEquals(
            listOf(scanned.copy(genre = "Hörspiel; Rock", artists = listOf("Mötley Crüe", "Plain"), language = "Français")),
            restarted.apply(listOf(scanned)),
        )
        assertFalse(restarted.backfill(listOf(scanned)))
    }

    @Test
    fun unreadableFilesAreRetriedWhileSuccessfullyReadEmptyTagsAreCached() = runTest {
        val settings = MemorySettings()
        var result: EmbeddedTagFacts? = null
        var reads = 0
        val enrichment = GenreEnrichment(settings) { reads++; result }
        assertFalse(enrichment.backfill(listOf(track)))
        assertNull(settings.trackGenresPayload)
        result = EmbeddedTagFacts()
        assertFalse(enrichment.backfill(listOf(track)))
        assertFalse(enrichment.backfill(listOf(track)))
        assertEquals(2, reads)
        assertEquals(1, settings.writeAttempts)
    }

    private fun albumTrack(id: String, revision: String, year: Int? = null) = TrackDescriptor(
        TrackId(id),
        title = "Song $id",
        artist = "O4 Artist",
        album = "O4 Album",
        artworkUri = "art:o4",
        year = year,
        sourceRevision = revision,
    )

    /**
     * After a save the rescan holds the saved files at new revisions, so what only the files know
     * waits for the enrichment's re-read. An open album page refreshed from the rescan alone shows
     * another year than the album card; refreshed from the enrichment's republish, the same one.
     */
    @Test
    fun anAlbumPageShowsTheCardsYearOnceTheEnrichmentRepublishesAfterASave() = runTest {
        // Android 16: the year is only in the files' DATE, and the scanner reports none.
        val enrichment = GenreEnrichment(MemorySettings()) { EmbeddedTagFacts(year = 2004, originalYear = 2004) }
        val pageIds = setOf(TrackId("1"), TrackId("2"))
        enrichment.backfill(listOf(albumTrack("1", "r1"), albumTrack("2", "r1")))
        val rescanned = enrichment.apply(listOf(albumTrack("1", "r2"), albumTrack("2", "r2")))
        assertNull(albumYearLabel(refreshedAlbum(LibraryCatalog.build(rescanned), pageIds)!!.tracks))

        assertTrue(enrichment.backfill(rescanned), "anything learned is republished")
        val catalog = LibraryCatalog.build(enrichment.apply(rescanned))
        assertEquals("2004", albumYearLabel(catalog.albums.single().tracks))
        assertEquals("2004", albumYearLabel(refreshedAlbum(catalog, pageIds)!!.tracks))
    }

    @Test
    fun aRemasterPageShowsTheOriginalYearOnceTheEnrichmentRepublishesAfterASave() = runTest {
        // A 2012 remaster of a 1973 album: the scan says 2012, only the file's TDOR says 1973.
        val enrichment = GenreEnrichment(MemorySettings()) { EmbeddedTagFacts(originalYear = 1973) }
        val pageIds = setOf(TrackId("1"))
        val rescanned = enrichment.apply(listOf(albumTrack("1", "r2", year = 2012)))
        assertEquals("2012", albumYearLabel(refreshedAlbum(LibraryCatalog.build(rescanned), pageIds)!!.tracks))

        assertTrue(enrichment.backfill(rescanned))
        val catalog = LibraryCatalog.build(enrichment.apply(rescanned))
        assertEquals("1973", albumYearLabel(catalog.albums.single().tracks))
        assertEquals("1973", albumYearLabel(refreshedAlbum(catalog, pageIds)!!.tracks))
    }

    /** An ID3v2.3 tag whose frames are declared ISO-8859-1 (encoding 0) and hold [text]'s UTF-8 bytes. */
    private fun latin1DeclaredTag(vararg frames: Pair<String, String>): ByteArray {
        fun be32(value: Int) = byteArrayOf((value ushr 24).toByte(), (value ushr 16).toByte(), (value ushr 8).toByte(), value.toByte())
        val body = frames.fold(ByteArray(0)) { all, (id, text) ->
            val content = byteArrayOf(0) + text.encodeToByteArray()
            all + id.encodeToByteArray() + be32(content.size) + byteArrayOf(0, 0) + content
        }
        val size = body.size
        val syncsafe = byteArrayOf((size ushr 21 and 0x7F).toByte(), (size ushr 14 and 0x7F).toByte(), (size ushr 7 and 0x7F).toByte(), (size and 0x7F).toByte())
        return "ID3".encodeToByteArray() + byteArrayOf(3, 0, 0) + syncsafe + body + TEST_MPEG_FRAME + ByteArray(512)
    }

    private fun factsOf(file: ByteArray): EmbeddedTagFacts? = TagFacts.embedded(object : GenreTags.ByteSource {
        var at = 0
        override fun read(count: Int): ByteArray? =
            if (at + count > file.size) null else file.copyOfRange(at, at + count).also { at += count }
        override fun readUpTo(count: Int): ByteArray = file.copyOfRange(at, minOf(file.size, at + count)).also { at += it.size }
        override fun skip(count: Long): Boolean {
            if (at + count > file.size) return false
            at += count.toInt()
            return true
        }
    })

    /** A file an older tagger wrote: text already mangled once ("é" read as cp1252), then stored as UTF-8. */
    private val mangledTag = latin1DeclaredTag(
        "TPE2" to "BeyoncÃ© LumiÃ¨re",
        "TCON" to "CafÃ© Pop",
        "TPE1" to "BeyoncÃ©\u0000LumiÃ¨re",
    )

    @Test
    fun textReadFromTagsIsRepairedAsMediaStoresIsFromTheFirstRead() = runTest {
        // Where MediaStore has no album artist (below Android 11) the tag's is all there is.
        val track = TrackDescriptor(TrackId("1"), title = "Café Société", sourceRevision = "r1")
        val enrichment = GenreEnrichment(MemorySettings()) { factsOf(mangledTag) }
        assertTrue(enrichment.backfill(listOf(track)))
        val applied = enrichment.apply(listOf(track)).single()
        assertEquals("Beyoncé Lumière", applied.albumArtist)
        assertEquals("Café Pop", applied.genre)
        assertEquals(listOf("Beyoncé", "Lumière"), applied.artists)
    }

    @Test
    fun aTagValueThatIsMediaStoresOwnMangledNeverReplacesIt() = runTest {
        // Short mojibake through Windows-1250 that repair must leave alone; MediaStore read it right.
        val track = TrackDescriptor(TrackId("1"), albumArtist = "Sé", genre = "Pé", sourceRevision = "r1")
        val enrichment = GenreEnrichment(MemorySettings()) {
            factsOf(latin1DeclaredTag("TPE2" to "S\u0102\u00A9", "TCON" to "P\u0102\u00A9"))
        }
        enrichment.backfill(listOf(track))
        val applied = enrichment.apply(listOf(track)).single()
        assertEquals("Sé", applied.albumArtist)
        assertEquals("Pé", applied.genre)
    }

    @Test
    fun aTagValueThatDiffersFromMediaStoresStillWins() = runTest {
        val track = TrackDescriptor(TrackId("1"), albumArtist = "Various", sourceRevision = "r1")
        val enrichment = GenreEnrichment(MemorySettings()) { EmbeddedTagFacts(albumArtist = "Beyoncé Lumière") }
        enrichment.backfill(listOf(track))
        assertEquals("Beyoncé Lumière", enrichment.apply(listOf(track)).single().albumArtist)
    }

    @Test
    fun theCacheStaysOnStorageInsteadOfInTheHeap() = runTest {
        val settings = MemorySettings()
        val enrichment = GenreEnrichment(settings) { facts }
        enrichment.backfill(listOf(track))
        assertEquals(listOf(enriched), enrichment.apply(listOf(track)))
        // A store emptied behind its back is seen at once: nothing was kept resident.
        settings.trackGenresPayload = ""
        assertEquals(listOf(track), enrichment.apply(listOf(track)))
    }

    @Test
    fun anAlbumsSongsShareOneInstanceOfEachLearnedName() = runTest {
        val songs = (1..3).map { TrackDescriptor(TrackId("song $it"), genre = "Rock", sourceRevision = "r$it") }
        val settings = MemorySettings()
        // Each read returns fresh strings, as decoding a file does.
        GenreEnrichment(settings) { facts.copy(genres = listOf("Rock", "Pop").map { it.toCharArray().concatToString() },
            artists = facts.artists.map { it.toCharArray().concatToString() }) }.backfill(songs)
        val applied = GenreEnrichment(settings) { error("warm") }.apply(songs)
        assertEquals("Rock; Pop", applied[0].genre)
        assertTrue(applied.all { it.genre === applied[0].genre })
        assertTrue(applied.all { it.artists[1] === applied[0].artists[1] && it.albumArtist === applied[0].albumArtist })
    }

    private fun String.hex(): String = encodeToByteArray().joinToString("") {
        (it.toInt() and 0xff).toString(16).padStart(2, '0')
    }

    class MemorySettings : AppSettings {
        override val themeMode = MutableStateFlow(ThemeMode.SYSTEM)
        override fun setThemeMode(mode: ThemeMode) { themeMode.value = mode }
        override val startPage = MutableStateFlow(StartPage.TRACKS)
        override fun setStartPage(page: StartPage) { startPage.value = page }
        override val pageLayout = MutableStateFlow(PageLayout())
        override fun setPageLayout(layout: PageLayout) { pageLayout.value = layout.normalized() }
        override val trackColorMode = MutableStateFlow(TrackColorMode.DYNAMIC)
        override fun setTrackColorMode(mode: TrackColorMode) { trackColorMode.value = mode }
        override val pageHeaderStyle = MutableStateFlow(PageHeaderStyle.DOTS)
        override fun setPageHeaderStyle(style: PageHeaderStyle) { pageHeaderStyle.value = style }
        override val smartQueueLength = MutableStateFlow(DEFAULT_SMART_QUEUE_LENGTH)
        override fun setSmartQueueLength(length: Int) { smartQueueLength.value = length }
        override val artistVariety = MutableStateFlow(DEFAULT_ARTIST_VARIETY)
        override fun setArtistVariety(level: Int) { artistVariety.value = level }
        override val includeNoveltyMixes = MutableStateFlow(false)
        override fun setIncludeNoveltyMixes(enabled: Boolean) { includeNoveltyMixes.value = enabled }
        override val normalizeVolume = MutableStateFlow(true)
        override fun setNormalizeVolume(enabled: Boolean) { normalizeVolume.value = enabled }
        override val crossfadeSeconds = MutableStateFlow(0)
        override fun setCrossfadeSeconds(seconds: Int) { crossfadeSeconds.value = seconds }
        override val adaptiveCrossfade = MutableStateFlow(DEFAULT_ADAPTIVE_CROSSFADE)
        override fun setAdaptiveCrossfade(enabled: Boolean) { adaptiveCrossfade.value = enabled }
        override val relativePlaylistPaths = MutableStateFlow(false)
        override fun setRelativePlaylistPaths(enabled: Boolean) { relativePlaylistPaths.value = enabled }
        override val songSort = MutableStateFlow(DEFAULT_SONG_SORT)
        override fun setSongSort(choice: SortChoice<SongSort>) { songSort.value = choice }
        override val albumSort = MutableStateFlow(DEFAULT_ALBUM_SORT)
        override fun setAlbumSort(choice: SortChoice<AlbumSort>) { albumSort.value = choice }
        override val artistAlbumSort = MutableStateFlow(DEFAULT_ARTIST_ALBUM_SORT)
        override val groupSortOrders = MutableStateFlow(GroupSortOrders())
        override fun setGroupSortOrders(orders: GroupSortOrders) { groupSortOrders.value = orders }
        override fun setArtistAlbumSort(choice: SortChoice<AlbumSort>) { artistAlbumSort.value = choice }
        override val playlistSortOrders = MutableStateFlow(PlaylistSortOrders())
        override fun setPlaylistSortOrders(orders: PlaylistSortOrders) { playlistSortOrders.value = orders }
        override fun readTrackLoudnessPayload(): String? = null
        override fun writeTrackLoudnessPayload(payload: String) = Unit

        var trackGenresPayload: String? = null
        var writeAttempts = 0
        var failWrites = false
        var cancelWrites = false
        override fun readTrackGenresPayload(): String? = trackGenresPayload
        override fun writeTrackGenresPayload(payload: String) {
            writeAttempts++
            if (cancelWrites) throw CancellationException("cancelled")
            check(!failWrites) { "disk unavailable" }
            trackGenresPayload = payload
        }
        override fun readAudioCarryOversPayload(): String? = null
        override fun writeAudioCarryOversPayload(payload: String) = Unit
        private var duplicateDismissalsPayload: String? = null
        override fun readDuplicateDismissalsPayload(): String? = duplicateDismissalsPayload
        override fun writeDuplicateDismissalsPayload(payload: String) {
            duplicateDismissalsPayload = payload
        }
        override val saveListeningHistory = MutableStateFlow(true)
        override suspend fun setSaveListeningHistory(enabled: Boolean): Result<Unit> =
            Result.success(Unit)
        override val rememberSearches = MutableStateFlow(true)
        override suspend fun setRememberSearches(enabled: Boolean): Result<Unit> =
            Result.success(Unit)
        override val resumePlayback = MutableStateFlow<ResumePlayback?>(null)
        override fun setResumePlayback(state: ResumePlayback?) { resumePlayback.value = state }
    }

}
