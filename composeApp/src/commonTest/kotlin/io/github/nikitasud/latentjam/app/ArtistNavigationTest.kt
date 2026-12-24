/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class ArtistNavigationTest {
    @Test
    fun structuredCreditsResolveBothArtistsAndTheirWholeCollections() {
        val collaboration = track("duet", "Alpha feat. Beta", listOf("Alpha", "Beta"))
        val alphaSolo = track("alpha-solo", "Alpha")
        val betaSolo = track("beta-solo", "Beta")
        val catalog = LibraryCatalog.build(listOf(collaboration, alphaSolo, betaSolo))
        val choices = artistDestinations(collaboration.id, catalog)

        assertEquals(listOf("Alpha", "Beta"), choices.map { it.name })
        assertEquals(setOf(collaboration.id, alphaSolo.id), choices[0].tracks.map { it.id }.toSet())
        assertEquals(setOf(collaboration.id, betaSolo.id), choices[1].tracks.map { it.id }.toSet())
    }

    @Test
    fun semicolonDisplayCreditsUseTheSameGroupsAsTheArtistsTab() {
        val collaboration = track("duet", "Alpha; Beta")
        val choices = artistDestinations(collaboration.id, LibraryCatalog.build(listOf(collaboration)))
        assertEquals(listOf("Alpha", "Beta"), choices.map { it.name })
    }

    @Test
    fun aSoloArtistWithDifferentCasingStillHasOneDestination() {
        val first = track("first", "ALPHA")
        val playing = track("playing", "alpha")
        val choices = artistDestinations(playing.id, LibraryCatalog.build(listOf(first, playing)))
        assertEquals(listOf("ALPHA"), choices.map { it.name })
    }

    @Test
    fun queuedMetadataFromBeforeTagEnrichmentUsesTheCurrentCatalogue() {
        val queued = track("duet", "Alpha feat. Beta")
        val enriched = queued.copy(artists = listOf("Alpha", "Beta"))
        val choices = artistDestinations(queued.id, LibraryCatalog.build(listOf(enriched)))
        assertEquals(listOf("Alpha", "Beta"), choices.map { it.name })
    }

    @Test
    fun aBandNameContainingPunctuationIsNotSplitIntoInventedArtists() {
        val band = track("band", "Earth, Wind & Fire")
        val choices = artistDestinations(band.id, LibraryCatalog.build(listOf(band)))
        assertEquals(listOf("Earth, Wind & Fire"), choices.map { it.name })
    }

    @Test
    fun aMissingTrackDoesNotNavigateToAnUnrelatedGroupWithMatchingDisplayText() {
        val removed = track("removed", "Alpha")
        val present = track("present", "Alpha")
        assertTrue(artistDestinations(removed.id, LibraryCatalog.build(listOf(present))).isEmpty())
        assertTrue(artistDestinations(removed.id, null).isEmpty())
    }

    @Test
    fun aSongAnImportStandsInForLeadsWhereItsListedCopyDoes() {
        val import = track("import", "Alpha").copy(album = "Album")
        val music = track("ios-media:1", "Alpha").copy(album = "Album")
        val request = AutomaticIndexingRequest(
            listOf(import),
            librarySnapshotAuthoritative = true,
            notShown = setOf(music.id),
            shadowed = listOf(music),
            listedCopies = mapOf(music.id to import.id),
        )
        // The screens resolve both: a playlist may name either.
        val byId = mapOf(import.id to import, music.id to music)
        val catalog = LibraryCatalog.build(listOf(import))
        val row = libraryRow(music.id, byId, request)
        assertEquals(import.id, row)
        assertEquals("Album", albumDestination(row, catalog)?.title)
        assertEquals(listOf("Alpha"), artistDestinations(row, catalog).map { it.name })
        assertEquals(import.id, libraryRow(import.id, byId, request))
        // Its copy was hidden too: nothing of it is listed.
        assertNull(libraryRow(music.id, mapOf(music.id to music), request.copy(notShown = setOf(music.id, import.id))))
    }

    @Test
    fun aSongTheLibraryDoesNotListLeadsNowhere() {
        val shown = track("shown", "Alpha")
        val request = AutomaticIndexingRequest(listOf(shown), true, notShown = setOf(TrackId("hidden")))
        val byId = mapOf(shown.id to shown)
        assertEquals(shown.id, libraryRow(shown.id, byId, request))
        assertNull(libraryRow(TrackId("hidden"), byId, request))
        assertNull(libraryRow(TrackId("opened"), byId, request))
        // Before the first scan is shown there is nothing to go to.
        assertNull(libraryRow(shown.id, emptyMap(), null))
        assertNull(albumDestination(null, LibraryCatalog.build(listOf(shown))))
        assertTrue(artistDestinations(null, LibraryCatalog.build(listOf(shown))).isEmpty())
    }

    private fun track(id: String, artist: String, artists: List<String> = emptyList()) =
        TrackDescriptor(id = TrackId(id), title = id, artist = artist, artists = artists)
}
