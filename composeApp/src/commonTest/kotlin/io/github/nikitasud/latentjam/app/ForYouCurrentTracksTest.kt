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
                listOf(ForYouCard(old[3], ForYouCaption.TrackCount(3), collection = ForYouCollection("Mix", listOf(old[3], old[1], old[0]), key = "mix:4"))),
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

    @Test fun `a song that left the library leaves the page and what is left stays in its order`() {
        fun shown(vararg left: Int) = page.withCurrentTracks(left.map { old[it] }.associateById())

        // The hero's song is gone: the page has no hero. The mix goes on without it.
        val withoutHero = shown(1, 2, 3)
        assertEquals(null, withoutHero.hero)
        assertEquals(page.sections[0], withoutHero.sections[0])
        assertEquals(listOf(old[3], old[1]), withoutHero.sections[1].cards.single().collection?.tracks)
        // The song of the first card is gone, and so is its card.
        assertEquals(listOf(page.sections[0].cards[1]), shown(0, 2, 3).sections[0].cards)
        // The cover of the mix is gone: the first song left stands for it, and starts SMART.
        val mix = shown(0, 1, 2).sections[1].cards.single()
        assertEquals(old[1], mix.track)
        assertEquals(listOf(old[1], old[0]), mix.collection?.tracks)
        assertEquals("mix:4", mix.impressionKey)
        assertEquals(ForYouCaption.TrackCount(2), mix.caption)
        // A row with nothing left is gone; without any library the page stays as it was built.
        assertEquals(listOf(ForYouSectionKind.NEVER_PLAYED), shown(2).sections.map { it.kind })
        assertEquals(page, page.withCurrentTracks(emptyMap()))
    }

    @Test fun `the songs of today are the library's too`() {
        val today = page.copy(today = listOf(old[2], old[0]))
        val edited = track("3", cover = "new", title = "Renamed")

        assertEquals(listOf(edited), today.withCurrentTracks(listOf(edited).associateById()).today)
        assertEquals(listOf(old[2], old[0]), today.withCurrentTracks(emptyMap()).today)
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
