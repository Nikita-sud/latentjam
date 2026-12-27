/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

internal class MediaBrowseSearchTest {
    @Test
    fun exactTitleBeatsEarlierAlbumAndGenreMatches() {
        val albumMatch = track("album", title = "Unrelated", album = "Midnight Drive")
        val genreMatch = track("genre", title = "Elsewhere", genre = "Midnight Drive")
        val titleMatch = track("title", title = "Midnight Drive")

        assertEquals(
            listOf("title", "album", "genre"),
            rankMediaSearch(listOf(albumMatch, genreMatch, titleMatch), "midnight drive")
                .map { it.id.value },
        )
    }

    @Test
    fun artistAndTitlePhraseBeatsPartialTitle() {
        val partial = track("partial", title = "David Bowie Heroes Collection")
        val requested = track("requested", title = "Heroes", artist = "David Bowie")

        assertEquals(
            "requested",
            rankMediaSearch(listOf(partial, requested), "David Bowie Heroes").first().id.value,
        )
    }

    @Test
    fun blankQueryReturnsNothingAndDuplicateIdsAppearOnce() {
        val first = track("same", title = "One")
        val duplicate = track("same", title = "One remaster")

        assertEquals(emptyList(), rankMediaSearch(listOf(first), "   \t"))
        assertEquals(1, rankMediaSearch(listOf(first, duplicate), "one").size)
    }

    @Test
    fun browsePagesValidateBoundsAndDoNotOverflow() {
        val items = listOf(0, 1, 2, 3, 4)
        assertEquals(listOf(2, 3), browsePage(items, page = 1, pageSize = 2))
        assertEquals(emptyList(), browsePage(items, page = Int.MAX_VALUE, pageSize = Int.MAX_VALUE))
        assertNull(browsePage(items, page = -1, pageSize = 2))
        assertNull(browsePage(items, page = 0, pageSize = 0))
    }

    @Test
    fun aRequestNamingAnAlbumOrASongWithItsArtistFindsIt() {
        val together = track("together", title = "Come Together", artist = "The Beatles", album = "Abbey Road")
        val something = track("something", title = "Something", artist = "The Beatles", album = "Abbey Road")
        val help = track("help", title = "Help!", artist = "The Beatles", album = "Help!")
        val heroes = track("heroes", title = "Heroes", artist = "David Bowie")
        val library = listOf(together, something, help, heroes)

        // The album with its artist, in either order: its tracks, in the order given.
        assertEquals(listOf("together", "something"), rankMediaSearch(library, "Abbey Road The Beatles").map { it.id.value })
        assertEquals(listOf("together", "something"), rankMediaSearch(library, "the beatles abbey road").map { it.id.value })
        // "Song by Artist", as an assistant words it.
        assertEquals(listOf("heroes"), rankMediaSearch(library, "Heroes by David Bowie").map { it.id.value })
        // Every word has to be there: a word of another artist finds nothing.
        assertEquals(emptyList(), rankMediaSearch(library, "Abbey Road David Bowie").map { it.id.value })
    }

    @Test
    fun aSpokenOrPlainlyTypedNameFindsOneWrittenWithAccentsAnotherAlphabetOrAHyphen() {
        // The in-app search folds both sides; the car and the voice assistant compared lower-cased text only, so
        // "bjork" found nothing in a library that has Björk.
        val bjork = track("1", title = "Jóga", artist = "Björk")
        val mo = track("2", title = "Final Song", artist = "MØ")
        val kino = track("3", title = "Группа крови", artist = "Кино")
        val swift = track("4", title = "Anti-Hero", artist = "Taylor Swift")
        val acdc = track("5", title = "Thunderstruck", artist = "AC/DC")
        val all = listOf(bjork, mo, kino, swift, acdc)
        assertEquals(listOf(bjork), rankMediaSearch(all, "bjork"))
        assertEquals(listOf(bjork), rankMediaSearch(all, "Björk"))
        assertEquals(listOf(bjork), rankMediaSearch(all, "joga"))
        assertEquals(listOf(mo), rankMediaSearch(all, "mo"))
        assertEquals(listOf(kino), rankMediaSearch(all, "kino"))
        assertEquals(listOf(kino), rankMediaSearch(all, "кино"))
        assertEquals(listOf(swift), rankMediaSearch(all, "anti hero"))
        assertEquals(listOf(swift), rankMediaSearch(all, "Anti-Hero"))
        assertEquals(listOf(acdc), rankMediaSearch(all, "ac dc"))
        assertEquals(listOf(acdc), rankMediaSearch(all, "AC/DC"))
        assertEquals(listOf(swift), rankMediaSearch(all, "anti hero taylor swift"))
    }

    @Test
    fun theTypographicHyphenOfATaggerPartsWordsLikeTheKeyboardOne() {
        // MusicBrainz Picard writes U+2010 where a keyboard writes "-". The fold deletes it, so "Wu\u2010Tang" was
        // the one word "wutang" and a spoken "wu tang clan" found nothing.
        val cream = track("1", title = "C.R.E.A.M.", artist = "Wu\u2010Tang Clan")
        val other = track("2", title = "Hello", artist = "Adele")
        assertEquals(listOf(cream), rankMediaSearch(listOf(cream, other), "wu tang clan"))
        assertEquals(listOf(cream), rankMediaSearch(listOf(cream, other), "Wu-Tang Clan"))
    }

    @Test
    fun aSongAskedForWithItsArtistIsNotAnotherOneOfTheAlbumNamedAfterIt() {
        val beauty = track("1", title = "Beauty and the Beast", artist = "David Bowie", album = "\"Heroes\"")
        val heroes = track("2", title = "Heroes", artist = "David Bowie", album = "\"Heroes\"")
        assertEquals(listOf(heroes, beauty), rankMediaSearch(listOf(beauty, heroes), "Heroes by David Bowie"))
    }

    @Test
    fun aNameWrittenWithAnAmpersandIsFoundWhenItIsSaid() {
        val boxer = track("1", title = "The Boxer", artist = "Simon & Garfunkel")
        val spelled = track("2", title = "Hello", artist = "Florence and the Machine")
        val and = track("3", title = "And", artist = "Adele")
        val all = listOf(boxer, spelled, and)
        for (request in listOf("Simon and Garfunkel", "Simon & Garfunkel", "simon garfunkel", "The Boxer by Simon and Garfunkel")) {
            assertEquals(listOf(boxer), rankMediaSearch(all, request), request)
        }
        assertEquals(listOf(spelled), rankMediaSearch(all, "Florence & the Machine"))
        assertEquals(and, rankMediaSearch(all, "and").first())
    }

    @Test
    fun anArtistAskedForByNameIsNotAnotherOnesSongWithTheWordInIt() {
        val dancing = track("1", title = "Dancing Queen", artist = "ABBA")
        val rhapsody = track("2", title = "Bohemian Rhapsody", artist = "Queen")
        val titled = track("3", title = "Queen", artist = "Perfume Genius")
        assertEquals(listOf(titled, rhapsody, dancing), rankMediaSearch(listOf(dancing, rhapsody, titled), "Queen"))
    }

    @Test
    fun anAmpersandIsFoundInTheWordOfAnotherLanguageAndNoWordOfANameIsDropped() {
        val dupla = track("1", title = "Propaganda", artist = "Jorge & Mateus")
        val ich = track("2", title = "Stark", artist = "Ich & Ich")
        val one = track("3", title = "One", artist = "U2")
        val andOne = track("4", title = "Military Fashion Show", artist = "And One")
        val all = listOf(dupla, ich, one, andOne)
        assertEquals(listOf(dupla), rankMediaSearch(all, "Jorge e Mateus"))
        assertEquals(listOf(dupla), rankMediaSearch(all, "Propaganda Jorge e Mateus"))
        assertEquals(listOf(ich), rankMediaSearch(all, "Ich und Ich"))
        assertEquals(listOf(andOne), rankMediaSearch(all, "And One"))
        assertEquals(emptyList(), rankMediaSearch(all, "Jorge o Mateus"))
        assertEquals(listOf(dupla, ich), rankMediaSearch(all, "&"))
    }

    @Test
    fun aSongAskedForWithItsArtistIsFoundWhereTheTagsSayMore() {
        fun bowie(id: String, title: String) = track(id, title = "$title - 2017 Remaster", artist = "David Bowie", album = "Heroes (2017 Remaster)")
        val beauty = bowie("1", "Beauty and the Beast")
        val heroes = bowie("2", "Heroes")
        val baby = track("3", title = "Baby Be Mine", artist = "Michael Jackson", album = "Thriller")
        val thriller = track("4", title = "Thriller", artist = "Michael Jackson feat. Vincent Price", album = "Thriller")
        val all = listOf(baby, beauty, heroes, thriller)
        for (request in listOf("Heroes by David Bowie", "Heroes David Bowie", "David Bowie Heroes")) {
            assertEquals(listOf(heroes, beauty), rankMediaSearch(all, request), request)
        }
        assertEquals(listOf(thriller, baby), rankMediaSearch(all, "Thriller by Michael Jackson"))
        // The artist alone puts no song forward for a word of the name.
        val help = track("5", title = "Help!", artist = "The Beatles")
        val word = track("6", title = "The Word", artist = "The Beatles")
        assertEquals(listOf(help, word), rankMediaSearch(listOf(help, word), "The Beatles"))
    }

    @Test
    fun aNameIsNotTakenForASongAndAWordOfItsArtist() {
        val love = track("1", title = "Who Do You Love", artist = "The Doors")
        val baba = track("2", title = "Baba O'Riley", artist = "The Who")
        val fine = track("3", title = "One Fine Day", artist = "Kool and the Gang")
        val military = track("4", title = "Military Fashion Show", artist = "And One")
        val wall = track("5", title = "Wall of Death", artist = "The Band")
        val brick = track("6", title = "Hey You", artist = "Pink Floyd", album = "The Wall")
        val all = listOf(love, baba, fine, military, wall, brick)
        assertEquals(baba, rankMediaSearch(all, "The Who").first())
        assertEquals(military, rankMediaSearch(all, "And One").first())
        assertEquals(brick, rankMediaSearch(all, "The Wall").first())
    }

    @Test
    fun anAmpersandOfTheRequestFindsNamesJoinedInAnotherWay() {
        val kiss = track("1", title = "One Kiss", artist = "Calvin Harris, Dua Lipa")
        val dupla = track("2", title = "Propaganda", artist = "Jorge e Mateus")
        val all = listOf(kiss, dupla)
        assertEquals(listOf(kiss), rankMediaSearch(all, "One Kiss Calvin Harris & Dua Lipa"))
        assertEquals(listOf(dupla), rankMediaSearch(all, "Jorge & Mateus"))
        assertEquals(emptyList(), rankMediaSearch(all, "Jorge & Marrone"))
    }

    @Test
    fun anAmpersandOfTheRequestIsNotFoundInsideWords() {
        val body = track("1", title = "Your Body", artist = "Christina Aguilera", genre = "Pop")
        val kiss = track("2", title = "Kiss Me", artist = "Sixpence")
        val soul = track("3", title = "Crazy", artist = "Someone", genre = "R&B")
        val all = listOf(body, kiss, soul)
        assertEquals(listOf(soul), rankMediaSearch(all, "R&B"))
        assertEquals(emptyList(), rankMediaSearch(all, "S&M"))
    }

    @Test
    fun aSongWithItsArtistIsNotTheFirstOfAnAlbumTaggedWithBoth() {
        fun queen(id: String, title: String) = track(id, title = "$title - Remastered 2011", artist = "Queen", album = "Queen - Innuendo")
        val slightly = queen("1", "I'm Going Slightly Mad")
        val innuendo = queen("2", "Innuendo")
        assertEquals(listOf(innuendo, slightly), rankMediaSearch(listOf(slightly, innuendo), "Queen Innuendo"))
    }

    @Test
    fun anAlbumAskedForWithItsArtistIsNotASongThatOnlyBeginsWithItsName() {
        val wire = track("1", title = "Live Wire", artist = "AC/DC", album = "High Voltage")
        val thunder = track("2", title = "Thunderstruck", artist = "AC/DC", album = "AC/DC Live")
        val back = track("3", title = "Back in Black", artist = "AC/DC", album = "Live")
        assertEquals(thunder, rankMediaSearch(listOf(wire, thunder), "AC/DC Live").first())
        assertEquals(back, rankMediaSearch(listOf(wire, back), "Live by AC/DC").first())
        val doo = track("4", title = "Love Me Do", artist = "The Beatles", album = "Please Please Me")
        val because = track("5", title = "Because", artist = "The Beatles", album = "Love")
        assertEquals(because, rankMediaSearch(listOf(doo, because), "Love by The Beatles").first())
        assertEquals(because, rankMediaSearch(listOf(doo, because), "The Beatles Love").first())
        val edition = track("6", title = "Because", artist = "The Beatles", album = "Love (Remastered)")
        assertEquals(edition, rankMediaSearch(listOf(doo, edition), "Love by The Beatles").first())
    }

    @Test
    fun aSongWithAGuestIsNamedBeforeTheEditionsAlbum() {
        val remix = track("1", title = "Intro", artist = "Rihanna", album = "Umbrella (Remixes)")
        val song = track("2", title = "Umbrella feat. Jay-Z", artist = "Rihanna", album = "Good Girl Gone Bad")
        assertEquals(song, rankMediaSearch(listOf(remix, song), "Umbrella by Rihanna").first())
    }

    @Test
    fun aPlusAndAnNBetweenTwoWordsAreSaidAnd() {
        val florence = track("1", title = "Dog Days Are Over", artist = "Florence + The Machine")
        val guns = track("2", title = "Patience", artist = "Guns N' Roses")
        val salt = track("3", title = "Push It", artist = "Salt-N-Pepa")
        val all = listOf(florence, guns, salt)
        assertEquals(listOf(florence), rankMediaSearch(all, "Florence and the Machine"))
        assertEquals(listOf(florence), rankMediaSearch(all, "Florence + The Machine"))
        assertEquals(listOf(florence), rankMediaSearch(all, "Florence the Machine"))
        assertEquals(listOf(florence), rankMediaSearch(all, "Dog Days Are Over by Florence and the Machine"))
        for (said in listOf("Guns and Roses", "Guns n Roses", "guns n' roses", "Guns & Roses", "Patience Guns N\u2019 Roses")) {
            assertEquals(listOf(guns), rankMediaSearch(all, said), said)
        }
        // Sent while it is still being typed.
        assertEquals(listOf(guns), rankMediaSearch(all, "guns n"))
        assertEquals(listOf(salt), rankMediaSearch(all, "Salt and Pepa"))
        assertEquals(listOf(salt), rankMediaSearch(all, "Salt-N-Pepa"))
    }

    @Test
    fun aNameMadeOnlyOfSignsIsStillFoundByTypingIt() {
        val band = track("1", title = "Myth Takes", artist = "!!!")
        val plus = track("2", title = "Perfect", artist = "Ed Sheeran", album = "+")
        val other = track("3", title = "Hello", artist = "Adele")
        val all = listOf(band, plus, other)
        assertEquals(listOf(band), rankMediaSearch(all, "!!!"))
        assertEquals(listOf(plus), rankMediaSearch(all, "+"))
        assertEquals(emptyList(), rankMediaSearch(all, "   "))
    }

    private fun track(
        id: String,
        title: String,
        artist: String? = null,
        album: String? = null,
        genre: String? = null,
    ) = TrackDescriptor(
        id = TrackId(id),
        title = title,
        artist = artist,
        album = album,
        genre = genre,
        audioUri = "content://$id",
    )
}
