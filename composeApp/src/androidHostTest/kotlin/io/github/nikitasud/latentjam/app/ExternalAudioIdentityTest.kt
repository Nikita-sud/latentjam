/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

internal class ExternalAudioIdentityTest {
    private val primary = TrackDescriptor(
        id = TrackId("42"),
        audioUri = "content://media/external/audio/media/42",
        title = "A song",
        fileName = "A+B song.mp3",
        folderPath = "Music/Album",
        storageVolume = "external_primary",
    )
    private val card = primary.copy(
        id = TrackId("81"),
        audioUri = "content://media/external/audio/media/81",
        storageVolume = "1a2b-3c4d",
    )
    private val tracks = listOf(primary, card)

    @Test
    fun audioAndFilesCollectionsKeepTheCanonicalMediaStoreIdentity() {
        for (uri in listOf(
            primary.audioUri!!,
            "content://media/external_primary/audio/media/42",
            "content://media/external/file/42",
            "content://media/external_primary/file/42",
            "content://com.android.providers.media.documents/document/audio%3A42",
        )) assertEquals(primary, match(uri))
    }

    @Test
    fun aMediaIdOnAnotherVolumeNeverSelectsTheSameNumber() {
        assertNull(match("content://media/internal/audio/media/42"))
        assertNull(match("content://media/1a2b-3c4d/audio/media/42"))
        assertNull(match("content://com.android.providers.media.documents/document/video%3A42"))
        assertNull(match("content://media/external/images/media/42"))
    }

    @Test
    fun storageDocumentPathsDistinguishCopiesOnDifferentVolumesAndPreservePlusSigns() {
        assertEquals(primary, match(
            "content://com.android.externalstorage.documents/document/primary%3AMusic%2FAlbum%2FA+B%20song.mp3",
        ))
        assertEquals(card, match(
            "content://com.android.externalstorage.documents/tree/1A2B-3C4D%3AMusic/" +
                "document/1A2B-3C4D%3AMusic%2FAlbum%2FA%2BB%20song.mp3",
        ))
        assertNull(match(
            "content://com.android.externalstorage.documents/document/primary%3AMusic%2FOther%2FA+B%20song.mp3",
        ))
    }

    @Test
    fun unknownProvidersAndUnknownFilesNeverGuessFromTheirNameOrFinalId() {
        assertNull(match("content://some.file.provider/music/A+B%20song.mp3"))
        assertNull(match("content://some.file.provider/audio/media/42"))
        assertNull(match("content://com.android.providers.downloads.documents/document/42"))
        assertNull(match("content://media/external/audio/media/99"))
    }

    @Test
    fun anExactVisibleUriIsAcceptedWithoutInterpretingAnOpaqueProviderId() {
        val source = "content://custom.library/document/opaque"
        val custom = primary.copy(audioUri = source)
        assertEquals(custom, matchExternalAudio(checkNotNull(externalAudioTarget(source)), listOf(custom)))
    }

    @Test
    fun hiddenAndAmbiguousRowsDoNotResolve() {
        val target = checkNotNull(externalAudioTarget(primary.audioUri!!))
        assertNull(matchExternalAudio(target, listOf(card)))
        assertNull(matchExternalAudio(target, listOf(primary, primary.copy(id = TrackId("duplicate")))))
    }

    @Test
    fun fileUrisAndRawDownloadsRequireAnExactCanonicalLibraryPath() {
        val paths = mapOf(primary.id to "/storage/emulated/0/Music/Album/A+B song.mp3")
        assertEquals(primary, matchExternalAudio(checkNotNull(externalAudioTarget(
            "file:///storage/emulated/0/Music/Album/./A+B%20song.mp3",
        )), tracks, paths))
        assertEquals(primary, matchExternalAudio(checkNotNull(externalAudioTarget(
            "content://com.android.providers.downloads.documents/" +
                "document/raw%3A%2Fstorage%2Femulated%2F0%2FMusic%2FAlbum%2FA+B%20song.mp3",
        )), tracks, paths))
        // Another Android user's primary volume must not be confused with this user's file.
        assertNull(matchExternalAudio(checkNotNull(externalAudioTarget(
            "file:///storage/emulated/10/Music/Album/A+B%20song.mp3",
        )), tracks, paths))
    }

    @Test
    fun aProviderQualifiedWithThisAndroidUserIsThePlainProvider() {
        // Some file managers send "0@media": the provider with the Android user it belongs to. For this user that
        // is the row the library already shows; for another user it stays a provider nobody here knows.
        val plain = externalAudioTarget("content://media/external/audio/media/42")
        assertEquals(plain?.media, externalAudioTarget("content://0@media/external/audio/media/42")?.media)
        assertEquals(plain?.media, externalAudioTarget("content://10@media/external/audio/media/42", userId = 10)?.media)
        assertEquals(null, externalAudioTarget("content://10@media/external/audio/media/42")?.media)
        assertEquals(
            match("content://media/external/audio/media/42"),
            match("content://0@media/external/audio/media/42"),
        )
        assertEquals(null, match("content://10@media/external/audio/media/42"))
    }

    @Test
    fun networkAndMalformedPathsAreNeverLocalAudioTargets() {
        for (uri in listOf(
            "https://example.com/song.mp3", "http://example.com/song.mp3",
            "file://remote/Music/song.mp3", "file:relative.mp3", "broken uri %",
        )) assertNull(externalAudioTarget(uri))
        assertNull(match(
            "content://com.android.externalstorage.documents/document/primary%3AMusic%2F..%2FAlbum%2FA+B%20song.mp3",
        ))
    }

    @Test
    fun aFileManagerPathInTheUriIsOnlyAHint() {
        assertEquals(
            "/storage/emulated/0/Music/Songs/song.mp3",
            foreignPathHint("content://ru.zdevs.zarchiver.external/storage/emulated/0/Music/Songs/song.mp3"),
        )
        assertEquals(
            "/storage/emulated/0/Music/A+B song.mp3",
            foreignPathHint("content://some.files/root/storage/emulated/0/Music/A+B%20song.mp3"),
        )
        assertNull(foreignPathHint("content://some.files/storage/emulated/0/Music/../../data/x.mp3"))
        assertNull(foreignPathHint("content://some.file.provider/music/song.mp3"))
        assertNull(foreignPathHint("file:///storage/emulated/0/Music/song.mp3"))
    }

    @Test
    fun anUnknownProvidersFileIsTheLibraryTrackWithItsNameAndSize() = runBlocking {
        // Issue #45: ZArchiver shares a library file under its own provider.
        val facts = ForeignAudioFacts("A+B song.mp3", 4_000_000L, null)
        val sizes = mapOf(primary.id to 4_000_000L, card.id to 3_999_999L)
        assertEquals(primary, matchForeignAudio(facts, tracks, { emptyMap() }) { sizes[it.id] })
        // Same name, other bytes: not this file.
        assertNull(matchForeignAudio(facts.copy(size = 123L), tracks, { emptyMap() }) { sizes[it.id] })
        // Another name with the right size, no size at all, or no name at all: nothing is guessed.
        assertNull(matchForeignAudio(facts.copy(displayName = "other.mp3"), tracks, { emptyMap() }) { sizes[it.id] })
        assertNull(matchForeignAudio(facts.copy(size = null), tracks, { emptyMap() }) { sizes[it.id] })
        assertNull(matchForeignAudio(ForeignAudioFacts(null, 4_000_000L, null), tracks, { emptyMap() }) { sizes[it.id] })
    }

    @Test
    fun identicalCopiesNeedTheSendersPathToPickOne() = runBlocking {
        val sizeOf: suspend (TrackDescriptor) -> Long? = { 4_000_000L }
        val paths = mapOf(
            primary.id to "/storage/emulated/0/Music/Album/A+B song.mp3",
            card.id to "/storage/1A2B-3C4D/Music/Album/A+B song.mp3",
        )
        val noHint = ForeignAudioFacts("A+B song.mp3", 4_000_000L, null)
        assertNull(matchForeignAudio(noHint, tracks, { paths }, sizeOf))
        val onCard = noHint.copy(pathHint = "/storage/1A2B-3C4D/Music/Album/A+B song.mp3")
        assertEquals(card, matchForeignAudio(onCard, tracks, { paths }, sizeOf))
        // The name may come from the hint when the provider reports none.
        assertEquals(card, matchForeignAudio(onCard.copy(displayName = null), tracks, { paths }, sizeOf))
        val elsewhere = noHint.copy(pathHint = "/storage/emulated/0/Download/A+B song.mp3")
        assertNull(matchForeignAudio(elsewhere, tracks, { paths }, sizeOf))
    }

    private fun match(uri: String): TrackDescriptor? = matchExternalAudio(checkNotNull(externalAudioTarget(uri)), tracks)
}
