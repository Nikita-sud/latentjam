/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals

internal class LibraryCatalogAlbumOrderTest {

    private fun track(
        id: String,
        title: String,
        album: String?,
        trackNumber: Int? = null,
        discNumber: Int? = null,
        folderPath: String? = null,
        year: Int? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        artist = "Artist",
        album = album,
        trackNumber = trackNumber,
        discNumber = discNumber,
        folderPath = folderPath,
        year = year,
    )

    private fun LibraryCatalog.albumTitles(): List<List<String?>> = albums.map { album -> album.tracks.map { it.title } }

    @Test
    fun twoReleasesWithOneTitleAndArtistStayTwoAlbums() {
        // Weezer's Blue and Green albums are both called "Weezer" and both start at track one.
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "My Name Is Jonas", album = "Weezer", trackNumber = 1, folderPath = "Music/Weezer/Blue"),
                track("2", "Don't Let Go", album = "Weezer", trackNumber = 1, folderPath = "Music/Weezer/Green"),
                track("3", "No One Else", album = "Weezer", trackNumber = 2, folderPath = "Music/Weezer/Blue"),
                track("4", "Photograph", album = "Weezer", trackNumber = 2, folderPath = "Music/Weezer/Green"),
            ),
        )
        assertEquals(
            setOf(listOf("My Name Is Jonas", "No One Else"), listOf("Don't Let Go", "Photograph")),
            catalog.albumTitles().toSet(),
        )
        assertEquals(2, catalog.albums.map { it.key }.toSet().size)
    }

    @Test
    fun releasesSharingAFolderSeparateByYear() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "My Name Is Jonas", album = "Weezer", trackNumber = 1, folderPath = "Music", year = 1994),
                track("2", "Don't Let Go", album = "Weezer", trackNumber = 1, folderPath = "Music", year = 2001),
                track("3", "No One Else", album = "Weezer", trackNumber = 2, folderPath = "Music", year = 1994),
                track("4", "Photograph", album = "Weezer", trackNumber = 2, folderPath = "Music", year = 2001),
            ),
        )
        assertEquals(
            setOf(listOf("My Name Is Jonas", "No One Else"), listOf("Don't Let Go", "Photograph")),
            catalog.albumTitles().toSet(),
        )
    }

    @Test
    fun aTwoDiscSetStoredPerDiscStaysOneAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Disc two opener", album = "Set", trackNumber = 1, discNumber = 2, folderPath = "Set/CD2"),
                track("2", "Disc one opener", album = "Set", trackNumber = 1, discNumber = 1, folderPath = "Set/CD1"),
                track("3", "Disc one closer", album = "Set", trackNumber = 2, discNumber = 1, folderPath = "Set/CD1"),
            ),
        )
        assertEquals(
            listOf(listOf("Disc one opener", "Disc one closer", "Disc two opener")),
            catalog.albumTitles(),
        )
    }

    /** Two tracks of each of [discs], in a folder per disc below [parent]. */
    private fun box(parent: String, discs: IntRange = 1..3) = discs.flatMap { disc ->
        (1..2).map { number ->
            track("$parent/$disc/$number", "Song $disc $number", "Box", number, disc, folderPath = "$parent/CD$disc")
        }
    }

    private fun albumIds(tracks: List<TrackDescriptor>): Set<List<String>> =
        LibraryCatalog.build(tracks).albums.map { album -> album.tracks.map { it.id.value } }.toSet()

    @Test
    fun aLooseCopyOfOneSongLeavesTheDiscsOfItsSetTogether() {
        // The copy takes a place of the box twice, and every disc folder became an album of its own.
        val box = box("Music/Box")
        val copy = track("copy", "Song 3 1", "Box", trackNumber = 1, discNumber = 3, folderPath = "Download")
        val whole = box.map { it.id.value }
        assertEquals(setOf(whole, listOf("copy")), albumIds(box + copy))
        assertEquals(setOf(whole, listOf("copy")), albumIds(listOf(copy) + box.reversed()))
        // A copy in no folder at all, as a file at the root of a volume is.
        assertEquals(setOf(whole, listOf("copy")), albumIds(box + copy.copy(folderPath = null)))
    }

    @Test
    fun aKeySavedForOneDiscFolderOpensTheWholeSet() {
        val copy = track("copy", "Song 3 1", "Box", trackNumber = 1, discNumber = 3, folderPath = "Download")
        val catalog = LibraryCatalog.build(box("Music/Box") + copy)
        fun saved(folder: String): String {
            val release = "folder:${folder.length}:$folder"
            return "album:v2:3:box:artist:6:artist:release:${release.length}:$release"
        }
        val set = catalog.albums.first { it.tracks.size == 6 }
        assertEquals(set, catalog.albumByKey(set.key))
        assertEquals(set, catalog.albumByKey(saved("Music/Box/CD2")))
        // The key of a release that stays split by its folder is the one it had.
        assertEquals(saved("Download"), catalog.albums.first { it.tracks.size == 1 }.key)
        assertEquals(null, catalog.albumByKey(saved("Music/Other")))
    }

    @Test
    fun aSetKeptInTwoFormatsIsTwoAlbumsNotOnePerDisc() {
        val lossless = box("Music/FLAC/Box")
        val lossy = box("Music/MP3/Box")
        assertEquals(setOf(lossless.map { it.id.value }, lossy.map { it.id.value }), albumIds(lossless + lossy))
        // Discs that lie at the top of the storage, and a set one of whose discs is missing.
        val top = box("", 1..1).map { it.copy(folderPath = "CD1") } + box("", 3..3).map { it.copy(folderPath = "CD3") }
        assertEquals(setOf(top.map { it.id.value }, lossy.map { it.id.value }), albumIds(top + lossy))
    }

    /** One track of each of [folders], which all lie in "Music", as the disc given with it; its id is the folder. */
    private fun discFolders(vararg folders: Pair<String, Int>) = folders.map { (folder, disc) ->
        track(folder, "Song $disc", "Box", trackNumber = 1, discNumber = disc, folderPath = "Music/$folder")
    }

    @Test
    fun editionsSideBySideAreTwoWholeAlbums() {
        val editions = discFolders("Box CD1" to 1, "Box CD2" to 2, "Box Deluxe CD1" to 1, "Box Deluxe CD2" to 2)
        assertEquals(setOf(listOf("Box CD1", "Box CD2"), listOf("Box Deluxe CD1", "Box Deluxe CD2")), albumIds(editions))
        val volumes = discFolders("Box 1 CD1" to 1, "Box 1 CD2" to 2, "Box 2 CD1" to 1, "Box 2 CD2" to 2)
        assertEquals(setOf(listOf("Box 1 CD1", "Box 1 CD2"), listOf("Box 2 CD1", "Box 2 CD2")), albumIds(volumes))
    }

    @Test
    fun editionsOfOneDiscEachStayApart() {
        val editions = discFolders("Weezer" to 1, "Weezer 1" to 1, "Weezer 2001" to 1)
        assertEquals(editions.map { listOf(it.id.value) }.toSet(), albumIds(editions))
    }

    @Test
    fun discFoldersThatLieAmongOtherMusicAreOneAlbum() {
        val plain = discFolders("Box CD1" to 1, "Box CD2" to 2, "Box CD3" to 3, "Favourites" to 3)
        assertEquals(setOf(listOf("Box CD1", "Box CD2", "Box CD3"), listOf("Favourites")), albumIds(plain))
        val counted = discFolders("Box (Disc 1 of 2)" to 1, "Box (Disc 2 of 2)" to 2, "Favourites" to 2)
        assertEquals(setOf(listOf("Box (Disc 1 of 2)", "Box (Disc 2 of 2)"), listOf("Favourites")), albumIds(counted))
        // Discs with names of their own go by what stands before the disc.
        val named = discFolders("CD1 - The Beginning" to 1, "CD2 - The End" to 2, "Favourites" to 2)
        assertEquals(setOf(listOf("CD1 - The Beginning", "CD2 - The End"), listOf("Favourites")), albumIds(named))
    }

    @Test
    fun aFolderWhoseTracksNameNoDiscIsNotTakenForADisc() {
        val deluxe = (1..2).map { disc -> track("deluxe $disc", "Song", "Box", 1, disc, folderPath = "Music/Deluxe CD$disc") }
        val plain = track("plain", "Song", "Box", 1, folderPath = "Music/Box")
        assertEquals(setOf(listOf("deluxe 1", "deluxe 2"), listOf("plain")), albumIds(deluxe + plain))
        // Nobody numbered the discs: the tags alone cannot tell them from two releases.
        val unnumbered = (1..2).map { disc -> track("disc $disc", "Song $disc", "Box", 1, folderPath = "Music/Box/CD$disc") }
        assertEquals(setOf(listOf("disc 1"), listOf("disc 2")), albumIds(unnumbered))
    }

    @Test
    fun anArtistPageSeparatesTheReleasesTheAlbumListSeparates() {
        val weezer = listOf(
            track("1", "My Name Is Jonas", album = "Weezer", trackNumber = 1, folderPath = "Blue"),
            track("2", "Don't Let Go", album = "Weezer", trackNumber = 1, folderPath = "Green"),
        )
        assertEquals(2, LibraryCatalog.separateReleases(weezer).size)
        val oneRecord = listOf(track("1", "A", album = "Record", trackNumber = 1), track("2", "B", album = "Record", trackNumber = 2))
        assertEquals(listOf(oneRecord), LibraryCatalog.separateReleases(oneRecord))
    }

    @Test
    fun copiesThatNothingTellsApartStayOneAlbum() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Song", album = "Record", trackNumber = 1, folderPath = "Music", year = 2001),
                track("2", "Song", album = "Record", trackNumber = 1, folderPath = "Music", year = 2001),
            ),
        )
        assertEquals(1, catalog.albums.size)
    }

    @Test
    fun albumTracksFollowTheirTrackNumbersNotTheirTitles() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Zapata", album = "Record", trackNumber = 1),
                track("2", "Bulls on Parade", album = "Record", trackNumber = 3),
                track("3", "Mic Check", album = "Record", trackNumber = 2),
            ),
        )
        assertContentEquals(
            listOf("Zapata", "Mic Check", "Bulls on Parade"),
            catalog.albums.single().tracks.map { it.title },
        )
    }

    @Test
    fun discsPlayInOrderAndAnUntaggedDiscCountsAsTheFirst() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Second disc opener", album = "Set", trackNumber = 1, discNumber = 2),
                track("2", "First disc closer", album = "Set", trackNumber = 9, discNumber = 1),
                track("3", "Half-tagged opener", album = "Set", trackNumber = 1),
            ),
        )
        assertContentEquals(
            listOf("Half-tagged opener", "First disc closer", "Second disc opener"),
            catalog.albums.single().tracks.map { it.title },
        )
    }

    @Test
    fun unnumberedTracksFollowTheNumberedOnesByTitle() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "Bonus B", album = "Record"),
                track("2", "Bonus A", album = "Record"),
                track("3", "Last", album = "Record", trackNumber = 2),
                track("4", "First", album = "Record", trackNumber = 1),
            ),
        )
        assertContentEquals(
            listOf("First", "Last", "Bonus A", "Bonus B"),
            catalog.albums.single().tracks.map { it.title },
        )
    }

    @Test
    fun unnumberedAlbumTracksCountTheNumbersInTheirTitles() {
        // No track numbers in the tags, the numbers in the titles: "Chapter 10" came before "Chapter 2".
        val tracks = listOf(10, 2, 1, 11).map { track("$it", "Chapter $it", album = "Book") }
        val expected = listOf("Chapter 1", "Chapter 2", "Chapter 10", "Chapter 11")
        assertContentEquals(expected, LibraryCatalog.build(tracks).albums.single().tracks.map { it.title })
        assertContentEquals(expected, LibraryCatalog.inAlbumOrder(tracks).map { it.title })
    }

    @Test
    fun unnumberedAlbumTracksUseTheSameTitleOrderAsTheAlphabetRail() {
        val tracks = listOf(
            track("1", "The Beginning", album = "Record"),
            track("2", "End", album = "Record"),
            track("3", "A Middle", album = "Record"),
            track("4", "(Opening)", album = "Record"),
        )
        val expected = listOf("The Beginning", "End", "A Middle", "(Opening)")
        assertContentEquals(expected, LibraryCatalog.build(tracks).albums.single().tracks.map { it.title })
        assertContentEquals(expected, LibraryCatalog.inAlbumOrder(tracks).map { it.title })
    }

    @Test
    fun albumsShelveLeadingArticlesUnderTheNextWord() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "One", album = "The Battle of Los Angeles"),
                track("2", "Two", album = "The Battle of Los Angeles"),
                track("3", "Three", album = "Evil Empire"),
                track("4", "Four", album = "Evil Empire"),
                track("5", "Five", album = "Abbey Road"),
                track("6", "Six", album = "Abbey Road"),
            ),
        )
        assertContentEquals(
            listOf("Abbey Road", "The Battle of Los Angeles", "Evil Empire"),
            catalog.albums.map { it.title },
        )
    }

    @Test
    fun realAlbumsComeBeforeSingleTrackAlbums() {
        val catalog = LibraryCatalog.build(
            listOf(
                track("1", "One", album = "Aardvark Single"),
                track("2", "Two", album = "Zebra Album"),
                track("3", "Three", album = "Zebra Album"),
                track("4", "Four", album = "Beta Album"),
                track("5", "Five", album = "Beta Album"),
                track("6", "Six", album = "Middle Single"),
            ),
        )
        // Multi-track albums first, alphabetical inside each block.
        assertContentEquals(
            listOf("Beta Album", "Zebra Album", "Aardvark Single", "Middle Single"),
            catalog.albums.map { it.title },
        )
    }
}
