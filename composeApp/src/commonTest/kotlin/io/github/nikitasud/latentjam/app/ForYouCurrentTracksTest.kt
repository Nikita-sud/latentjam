/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotSame
import kotlin.test.assertSame

class ForYouCurrentTracksTest {

    private fun track(id: String, cover: String = "old", title: String = "Song $id") =
        TrackDescriptor(TrackId(id), title = title, artist = "Band", artworkUri = "$cover/$id")

    private val old = listOf("1", "2", "3", "4").map { track(it) }

    private val page = ForYouPage(
        hero = ForYouHero(old[0], ForYouKicker.Resume, resumeAtMs = 5),
        sections = listOf(
            ForYouSection(ForYouSectionKind.NEVER_PLAYED, listOf(ForYouCard(old[1]), ForYouCard(old[2], resumeAtMs = 7))),
            ForYouSection(
                ForYouSectionKind.WORLDS,
                listOf(ForYouCard(old[3], collection = ForYouCollection("Mix", listOf(old[3], old[1], old[0]), key = "mix:4"))),
            ),
        ),
    )

    @Test fun `hero and cards and mixes show and play the edited tracks in the same places`() {
        val edited = old.map { track(it.id.value, cover = "new", title = "Renamed") }

        val shown = page.withCurrentTracks(edited.associateById())

        assertEquals(ForYouHero(edited[0], ForYouKicker.Resume, resumeAtMs = 5), shown.hero)
        assertEquals(listOf(ForYouCard(edited[1]), ForYouCard(edited[2], resumeAtMs = 7)), shown.sections[0].cards)
        val mix = shown.sections[1].cards.single()
        assertEquals("new/4", mix.track.artworkUri)
        assertEquals(listOf(edited[3], edited[1], edited[0]), mix.collection?.tracks)
        assertEquals("mix:4", mix.impressionKey)
    }

    @Test fun `a track the library no longer has stays on the page as it was`() {
        val shown = page.withCurrentTracks(listOf(track("1", cover = "new")).associateById())
        assertEquals("new/1", shown.hero?.track?.artworkUri)
        assertEquals(page.sections[0], shown.sections[0])
        assertEquals(page, page.withCurrentTracks(emptyMap()))
    }

    @Test fun `a mix opened for its actions leaves out the songs that are gone and is closed when none is left`() {
        val card = page.sections[1].cards.single()
        val left = card.withoutMissing(listOf(old[3], old[0]).associateById())
        assertEquals(listOf(old[3], old[0]), left?.collection?.tracks)
        assertEquals("mix:4", left?.impressionKey)
        assertEquals(old[3], left?.track)
        val withoutCover = card.withoutMissing(listOf(old[0], old[1]).associateById())
        assertEquals(old[1], withoutCover?.track)
        assertEquals(listOf(old[1], old[0]), withoutCover?.collection?.tracks)
        assertEquals(null, card.withoutMissing(emptyMap()))
        assertEquals(page.sections[0].cards[0], page.sections[0].cards[0].withoutMissing(emptyMap()))
    }

    @Test fun `a region opens with the current cover of its central track`() {
        val region = LibraryWorld("Rock", old)
        assertEquals("new/1", region.currentCover(listOf(track("1", cover = "new")).associateById()))
        assertEquals("old/1", region.currentCover(emptyMap()))
    }

    @Test fun `the page is resolved again only for another page or another library`() {
        val current = ForYouCurrentTracks()
        val library = old.associateById()
        val shown = current.of(page, library)
        assertSame(shown, current.of(page, library))
        assertNotSame(shown, current.of(page, old.associateById()))
    }
}
