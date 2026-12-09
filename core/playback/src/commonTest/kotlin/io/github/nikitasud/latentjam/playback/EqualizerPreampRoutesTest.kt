/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class EqualizerPreampRoutesTest {
    @Test
    fun routeKeysSeparateUnnamedUsbWiredBluetoothAndNamedDevices() {
        assertEquals("default", EqualizerPreampRoutes.keyFor(null, null))
        assertEquals("speaker", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.SPEAKER, "Poco X3 Pro"))
        assertEquals("wired", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.WIRED, null))
        assertEquals("usb", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "   "))
        assertEquals("bluetooth", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, null))
        assertEquals(
            "usb:headphone zone x ddhifi cx31993",
            EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "  Headphone Zone x   ddHiFi CX31993 "),
        )
        assertEquals(
            "bluetooth:wh-1000xm5",
            EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, "WH-1000XM5"),
        )
    }

    @Test
    fun encodeAndDecodeRoundTripUnicodeKeysClampBoundsAndKeepZeroEntries() {
        var routes = mapOf<String, Int>()
        routes = EqualizerPreampRoutes.updated(routes, "usb:ddhifi | cx31993\nhi-res", -1850)
        routes = EqualizerPreampRoutes.updated(routes, "bluetooth:наушники", -99999)
        routes = EqualizerPreampRoutes.updated(routes, "wired", 99999)
        routes = EqualizerPreampRoutes.updated(routes, "speaker", 0)

        val decoded = EqualizerPreampRoutes.decode(EqualizerPreampRoutes.encode(routes))
        assertEquals(-1850, decoded["usb:ddhifi | cx31993\nhi-res"])
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, decoded["bluetooth:наушники"])
        assertEquals(0, decoded["wired"], "a boost is never stored: the level tops out at 0 dB")
        assertEquals(0, decoded["speaker"], "a route set to 0 dB stays known")
        assertEquals(listOf("usb:ddhifi | cx31993\nhi-res", "bluetooth:наушники", "wired", "speaker"), decoded.keys.toList())
    }

    @Test
    fun longNamesAreCutOnCodePointsAndSurviveARestart() {
        val name = "🎧".repeat(40) + "耳机".repeat(60)
        val key = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, name)
        assertEquals(
            EqualizerPreampRoutes.MAX_NAME_CODE_POINTS,
            key.removePrefix("bluetooth:").let { it.length - it.count { c -> c.isLowSurrogate() } },
        )
        assertFalse(key.last().isHighSurrogate(), "never half an emoji")
        val stored = EqualizerPreampRoutes.updated(emptyMap(), key, -1200)
        assertEquals(-1200, EqualizerPreampRoutes.decode(EqualizerPreampRoutes.encode(stored))[key])
    }

    @Test
    fun noOutputOrTheSameOutputKeepsTheLevelInUse() {
        assertEquals(null, EqualizerPreampRoutes.switchTo("usb:cx31993", null, null), "no output is no device")
        assertEquals(null, EqualizerPreampRoutes.switchTo("usb:cx31993", EqualizerOutputKind.USB, " CX31993 "))
        assertEquals("speaker", EqualizerPreampRoutes.switchTo("usb:cx31993", EqualizerOutputKind.SPEAKER, null))
        assertEquals("other", EqualizerPreampRoutes.switchTo("speaker", EqualizerOutputKind.OTHER, null), "an unnamed dock is not 'unknown'")
    }

    @Test
    fun aNewDongleStartsAtTheLowestDongleLevelButNeverLouder() {
        var routes: Map<String, Int> = EqualizerPreampRoutes.updated(emptyMap(), "usb:cx31993", -1800)
        routes = EqualizerPreampRoutes.updated(routes, "bluetooth:buds", -600)
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:other dac"))
        assertEquals(-1800 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:cx31993"))
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.WIRED, "wired"), "the same IEMs on the phone's jack")
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.BLUETOOTH, "bluetooth:car"))
        routes = EqualizerPreampRoutes.updated(routes, "usb:big amp", 0)
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:third"), "an amp used in between does not make it loud")
        val onlyLoud = EqualizerPreampRoutes.updated(emptyMap(), "usb:big amp", 0)
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(onlyLoud, EqualizerOutputKind.USB, "usb:third"))
    }

    @Test
    fun theTableRecordsUseAndInheritanceAndWritesOnlyChanges() {
        var stored: String? = null
        var writes = 0
        val table = PreampRouteTable(load = { stored }, save = { stored = it; writes++ })
        assertEquals(0, table.enter(EqualizerOutputKind.USB, "usb:a"))
        assertEquals(0, writes, "a device met at 0 dB is not written")
        assertEquals(-1800, table.set("usb:a", -1800))
        assertEquals(-1800, table.set("usb:a", -1800))
        assertEquals(1, writes, "an unchanged level is not written again")
        assertEquals(0, table.enter(EqualizerOutputKind.SPEAKER, "speaker"))
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:b"), "a second dongle starts as quiet")
        assertEquals(-1800, PreampRouteTable(load = { stored }, save = {}).snapshot["usb:b"], "and keeps it after a restart")
        table.set("speaker", 0)
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:a"))
        assertEquals("usb:a", table.snapshot.keys.last(), "use moves a route to the end")
    }

    @Test
    fun aPrePlayDefaultAttenuationMovesOnceToTheFirstNonSpeakerOutput() {
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        // Listener sets -24 dB in Settings -> Sound before the OS audio session has named any route ("default").
        assertEquals(-2400, table.set(EqualizerPreampRoutes.DEFAULT_KEY, -2400))
        // Speaker never inherits the headphone attenuation; "default" stays armed for the real external route.
        assertEquals(0, table.enter(EqualizerOutputKind.SPEAKER, "speaker"))
        assertEquals(-2400, table.snapshot[EqualizerPreampRoutes.DEFAULT_KEY])
        // Pressing Play on Bluetooth or USB migrates the -24 dB once instead of snapping to 0 dB.
        assertEquals(-2400, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        assertFalse(table.snapshot.containsKey(EqualizerPreampRoutes.DEFAULT_KEY), "migrated once, then cleared")
        assertEquals(0, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:kitchen speaker"), "later Bluetooth devices start at 0 dB")
    }

    @Test
    fun theLevelAnOutputWouldPlayAtIsTheOneItThenEntersAt() {
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set(EqualizerPreampRoutes.DEFAULT_KEY, -2400)
        table.set("bluetooth:car", -600)
        val before = stored
        // Asked about before it is entered (a hold for an output that just connected): the level set before any
        // output could be named is the one this output will take, not 0 dB.
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.OTHER, "other:dock"))
        assertEquals(0, table.levelFor(EqualizerOutputKind.SPEAKER, "speaker"), "never the speaker")
        assertEquals(-600, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:car"), "nor an output with a level of its own")
        assertEquals(-2400, table.levelFor(null, EqualizerPreampRoutes.DEFAULT_KEY))
        assertEquals(before, stored, "asking records nothing")
        assertTrue(table.snapshot.containsKey(EqualizerPreampRoutes.DEFAULT_KEY), "and the level still waits for its output")
        for ((kind, key) in listOf(
            EqualizerOutputKind.SPEAKER to "speaker",
            EqualizerOutputKind.BLUETOOTH to "bluetooth:car",
            EqualizerOutputKind.BLUETOOTH to "bluetooth:airpods",
            EqualizerOutputKind.BLUETOOTH to "bluetooth:kitchen speaker",
        )) {
            val asked = table.levelFor(kind, key)
            assertEquals(asked, table.enter(kind, key), key)
        }
        // A new DAC takes the lower of what it inherits and what waited for the first output.
        var mixed: String? = null
        val both = PreampRouteTable(load = { mixed }, save = { mixed = it })
        both.set("wired", -1800)
        both.set(EqualizerPreampRoutes.DEFAULT_KEY, -900)
        assertEquals(-1800, both.levelFor(EqualizerOutputKind.USB, "usb:new"))
        assertEquals(-1800, both.enter(EqualizerOutputKind.USB, "usb:new"))
    }

    @Test
    fun evictionDropsTheLeastRecentlyUsedRouteAndRejectsCorruptLines() {
        var routes: Map<String, Int> = emptyMap()
        val cap = EqualizerPreampRoutes.MAX_STORED_ROUTES
        for (i in 0 until cap + 8) routes = EqualizerPreampRoutes.updated(routes, "usb:dongle-$i", -500 - i)
        routes = EqualizerPreampRoutes.touched(routes, "usb:dongle-8")
        routes = EqualizerPreampRoutes.updated(routes, "usb:newest", -1200)
        assertEquals(EqualizerPreampRoutes.MAX_STORED_ROUTES, routes.size)
        assertFalse(routes.containsKey("usb:dongle-9"))
        assertEquals(-508, routes["usb:dongle-8"], "used, so kept")
        assertEquals(-1200, routes["usb:newest"])

        val malformed = "garbage\nv1|zz|-500\nv1|757362|-1200\nv1|7769726564|0\n"
        val parsed = EqualizerPreampRoutes.decode(malformed)
        assertTrue(parsed.size == 2 && parsed["usb"] == -1200 && parsed["wired"] == 0)
    }

    @Test
    fun storedKeyPrefixesArePinnedForEveryOutputKind() {
        // By the constants' names on purpose: renaming or adding a kind must be a decision made here, with the
        // prefix it is stored under written out, never a silent change of every saved key.
        assertEquals(
            mapOf("SPEAKER" to "speaker", "WIRED" to "wired", "USB" to "usb", "BLUETOOTH" to "bluetooth", "OTHER" to "other"),
            EqualizerOutputKind.entries.associate { it.name to EqualizerPreampRoutes.prefixOf(it) },
        )
        assertEquals("usb:cx31993", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "CX31993"))
        assertEquals("wired:momentum", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.WIRED, "Momentum"))
        assertEquals("bluetooth:buds", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, "Buds"))
        assertEquals("other:line out", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.OTHER, "Line Out"))
        assertEquals("speaker", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.SPEAKER, null))
    }

    @Test
    fun aLineOutNeverTakesAnotherOutputsLevel() {
        var routes: Map<String, Int> = EqualizerPreampRoutes.updated(emptyMap(), "usb:cx31993", -1800)
        routes = EqualizerPreampRoutes.updated(routes, "wired", -2400)
        routes = EqualizerPreampRoutes.updated(routes, "other:hdmi tv", -300)
        // A line output is of the kind "other": its own level or 0 dB, whatever headphones or another dock were set to.
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.OTHER, "other:line out"))
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.OTHER, "other"))
        assertEquals(-300 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.OTHER, "other:hdmi tv"))
        // Nor does it hand its level on to headphones.
        val onlyLine = EqualizerPreampRoutes.updated(emptyMap(), "other:line out", -900)
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(onlyLine, EqualizerOutputKind.USB, "usb:new"))
    }

    @Test
    fun anInheritedLevelIsKeptForItsOutputButNeverHandedOn() {
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set("usb:a", -1800)
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:b"), "the second dongle starts as quiet")
        assertTrue(table.isInherited("usb:b"))
        assertFalse(table.isInherited("usb:a"))
        // The listener turns the first one up again. The second keeps what it played at; a third starts from the
        // only level ever set by hand, not from the copy the second holds.
        table.set("usb:a", -600)
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:b"), "its own level never rises by itself")
        assertEquals(-600, table.enter(EqualizerOutputKind.USB, "usb:c"), "an inherited level is not handed on")
        assertEquals(-600, table.levelFor(EqualizerOutputKind.WIRED, "wired"))

        val reopened = PreampRouteTable(load = { stored }, save = { stored = it })
        assertTrue(reopened.isInherited("usb:b"), "what was inherited is still known after a restart")
        assertEquals(-600, reopened.levelFor(EqualizerOutputKind.USB, "usb:d"))

        // Set by hand, even to the value it already has, it becomes a level of its own and counts from then on.
        assertEquals(-1800, reopened.set("usb:b", -1800))
        assertFalse(reopened.isInherited("usb:b"))
        assertEquals(-1800, reopened.levelFor(EqualizerOutputKind.USB, "usb:d"))
    }

    @Test
    fun evictionNeverLosesTheLowestHandSetLevelOfAKind() {
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set("usb:iems", -2400)
        table.set("bluetooth:sleep buds", -1500)
        // Far more outputs than the table keeps, every one used after the two above.
        for (i in 0 until EqualizerPreampRoutes.MAX_STORED_ROUTES + 20) {
            table.set("usb:amp-$i", 0)
            table.set("bluetooth:speaker-$i", -100)
        }
        assertEquals(EqualizerPreampRoutes.MAX_STORED_ROUTES, table.snapshot.size)
        assertEquals(-2400, table.snapshot["usb:iems"], "the quietest DAC outlives every louder one used since")
        assertEquals(-1500, table.snapshot["bluetooth:sleep buds"])
        assertEquals(-2400, table.enter(EqualizerOutputKind.USB, "usb:new"), "so a new DAC still starts as quiet")
        assertEquals(-2400, PreampRouteTable(load = { stored }, save = {}).levelFor(EqualizerOutputKind.WIRED, "wired"))

        // An inherited copy is not what a kind starts from: it goes like any other entry.
        var routes: Map<String, Int> = EqualizerPreampRoutes.updated(emptyMap(), "usb:copy", -2400, inherited = setOf("usb:copy"))
        for (i in 0 until EqualizerPreampRoutes.MAX_STORED_ROUTES) {
            routes = EqualizerPreampRoutes.updated(routes, "usb:amp-$i", -100 - i, inherited = setOf("usb:copy"))
        }
        assertFalse(routes.containsKey("usb:copy"))
    }

    @Test
    fun aTableThatCannotBeReadInFullFailsQuiet() {
        val good = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800, "bluetooth:buds" to -600))
        // One line written by a later version: its key cannot be read here, its level still can.
        val damaged = "$good\nv2|62746c65|-2100|x|y"
        val decoded = EqualizerPreampRoutes.decodeChecked(damaged)
        assertTrue(decoded.damaged)
        assertEquals(-2100, decoded.lowestSeen)
        assertFalse(EqualizerPreampRoutes.decodeChecked(good).damaged)
        assertFalse(EqualizerPreampRoutes.decodeChecked(null).damaged, "nothing stored is a fresh install, not damage")

        var stored: String? = damaged
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        assertEquals(-1800, table.levelFor(EqualizerOutputKind.USB, "usb:cx31993"), "what reads keeps its level")
        assertEquals(-600, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertEquals(-2100, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:the lost one"), "never 0 dB for what was lost")
        assertEquals(-2100, table.levelFor(EqualizerOutputKind.OTHER, "other:dock"))
        assertEquals(-2100, table.levelFor(null, EqualizerPreampRoutes.DEFAULT_KEY), "an output that cannot be named either")
        assertEquals(-2100, table.levelFor(EqualizerOutputKind.USB, "usb:new"), "below what a new DAC would inherit")
        assertEquals(0, table.levelFor(EqualizerOutputKind.SPEAKER, "speaker"), "the phone's own speaker is no risk")

        // The floor outlives the first write and a restart, and the output that started at it remembers it.
        assertEquals(-2100, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:the lost one"))
        assertFalse(EqualizerPreampRoutes.decodeChecked(stored).damaged, "what is written again reads in full")
        val reopened = PreampRouteTable(load = { stored }, save = { stored = it })
        assertEquals(-2100, reopened.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:another"))
        assertEquals(-2100, reopened.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:the lost one"))
        assertEquals(-300, reopened.set("bluetooth:another", -300), "by hand the listener sets whatever they want")
        assertEquals(-300, reopened.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:another"))

        // Nothing readable at all: the quietest setting, for every output but the speaker.
        val garbage = PreampRouteTable(load = { "\u0000\u0001 not a table" }, save = {})
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, garbage.levelFor(EqualizerOutputKind.USB, "usb:cx31993"))
        assertEquals(0, garbage.levelFor(EqualizerOutputKind.SPEAKER, "speaker"))
    }

    @Test
    fun aReloadThatCannotBeReadKeepsTheLastGoodTable() {
        var stored: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800))
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        stored = "v1|zz|"
        table.reload()
        assertEquals(mapOf("usb:cx31993" to -1800), table.snapshot)
        assertEquals(0, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"), "the good table is whole: no floor")
    }

    @Test
    fun aBackupCarriesOnlyHandSetLevelsAndARestoreNeverRaisesOne() {
        var stored: String? = null
        val old = PreampRouteTable(load = { stored }, save = { stored = it })
        old.set("usb:cx31993", -1800)
        old.set("bluetooth:наушники; a=b|c,d", -600)
        old.set("speaker", 0)
        old.enter(EqualizerOutputKind.WIRED, "wired")
        val backup = old.exportHandSet()!!
        assertTrue(backup.all { it in "0123456789abcdef:,-" }, "nothing that could end a field or a key list: $backup")
        assertEquals(
            mapOf("usb:cx31993" to -1800, "bluetooth:наушники; a=b|c,d" to -600, "speaker" to 0),
            EqualizerPreampRoutes.decodePortable(backup),
            "the inherited copy stays behind",
        )
        assertEquals(null, PreampRouteTable(load = { null }, save = {}).exportHandSet(), "nothing set: nothing to carry")

        var fresh: String? = null
        val table = PreampRouteTable(load = { fresh }, save = { fresh = it })
        table.set("usb:cx31993", -2400)
        table.set("speaker", -300)
        table.set("bluetooth:car", -100)
        table.mergeLowest(backup)
        assertEquals(-2400, table.snapshot["usb:cx31993"], "the stored level is lower: it stays")
        assertEquals(-300, table.snapshot["speaker"], "a restore never raises a level")
        assertEquals(-600, table.snapshot["bluetooth:наушники; a=b|c,d"], "an output only the backup knows comes in")
        assertEquals(-100, table.snapshot["bluetooth:car"])
        assertEquals("bluetooth:car", table.snapshot.keys.last(), "what was used here stays the most recent")

        // A level the backup holds lower replaces a stored one, an inherited one included, and is then hand-set.
        var third: String? = null
        val inheriting = PreampRouteTable(load = { third }, save = { third = it })
        inheriting.set("wired", -900)
        assertEquals(-900, inheriting.enter(EqualizerOutputKind.USB, "usb:cx31993"))
        assertTrue(inheriting.isInherited("usb:cx31993"))
        inheriting.mergeLowest(backup)
        assertEquals(-1800, inheriting.snapshot["usb:cx31993"])
        assertFalse(inheriting.isInherited("usb:cx31993"))
        assertEquals(-900, inheriting.snapshot["wired"])

        // The floor of a damaged table belongs to the install that lost its levels, not to a backup.
        var broken: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800)) + "\nv2|62746c65|-2100|x|y"
        val floored = PreampRouteTable(load = { broken }, save = { broken = it })
        floored.set("wired", -400)
        assertEquals(-2100, floored.snapshot[EqualizerPreampRoutes.QUIET_FLOOR_KEY])
        assertEquals(
            mapOf("usb:cx31993" to -1800, "wired" to -400),
            EqualizerPreampRoutes.decodePortable(floored.exportHandSet()),
        )

        // What does not read is skipped; what reads still counts.
        assertEquals(mapOf("usb" to -500), EqualizerPreampRoutes.decodePortable("zz:1,757362:-500,757362,:-3,7573:x"))
        table.mergeLowest("not a backup")
        assertEquals(-2400, table.snapshot["usb:cx31993"])
    }

    private fun portable(vararg levels: Pair<String, Int>): String = EqualizerPreampRoutes.encodePortable(linkedMapOf(*levels))

    @Test
    fun anOutputOnlyTheBackupKnowsComesInNoLouderThanItWouldHaveStartedHere() {
        // This phone never met the dongle: it would have started at the level set by hand for the jack.
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set("wired", -2400)
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.USB, "usb:cx31993"))
        table.mergeLowest(portable("usb:cx31993" to 0, "usb:quiet" to -2700, "bluetooth:buds" to -600))
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.USB, "usb:cx31993"), "a restore never makes an output louder")
        assertTrue(table.isInherited("usb:cx31993"), "the level is this phone's, not one set for the dongle")
        assertEquals(-2700, table.levelFor(EqualizerOutputKind.USB, "usb:quiet"), "a lower level of the backup is taken")
        assertFalse(table.isInherited("usb:quiet"))
        assertEquals(-600, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"), "nothing here said otherwise")
        assertEquals(
            mapOf("wired" to -2400, "usb:quiet" to -2700, "bluetooth:buds" to -600),
            EqualizerPreampRoutes.decodePortable(table.exportHandSet()),
            "the capped level is not passed on as hand-set",
        )

        // After a damaged table nothing but the speaker comes in above its floor.
        var broken: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800)) + "\nv2|62746c65|-2100|x|y"
        val floored = PreampRouteTable(load = { broken }, save = { broken = it })
        floored.mergeLowest(portable("bluetooth:buds" to 0, "speaker" to 0, "default" to -300, "other:dock" to -2500))
        assertEquals(-2100, floored.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertEquals(0, floored.levelFor(EqualizerOutputKind.SPEAKER, "speaker"))
        assertEquals(-2100, floored.snapshot[EqualizerPreampRoutes.DEFAULT_KEY])
        assertEquals(-2500, floored.levelFor(EqualizerOutputKind.OTHER, "other:dock"))
        assertEquals(-2100, floored.snapshot[EqualizerPreampRoutes.QUIET_FLOOR_KEY])
    }

    @Test
    fun aBackupNamesOnlyOutputsOfAKnownKindAndNeverPushesOutALevelOfThisPhone() {
        // A file anyone can write: no floor, no kind made up to be "the lowest of its kind" sixty-four times.
        val hostile = (0 until 64).map { "k$it:x" to -100 } + listOf("floor" to -3000, "usb:real" to -900, "default" to -200)
        assertEquals(
            mapOf("usb:real" to -900, "default" to -200),
            EqualizerPreampRoutes.decodePortable(portable(*hostile.toTypedArray())),
        )

        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set("bluetooth:buds", -2000)
        table.set("bluetooth:car", -3000)
        table.set("usb:dac", -1800)
        table.mergeLowest(portable(*hostile.toTypedArray()))
        assertEquals(-2000, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertEquals(null, table.snapshot[EqualizerPreampRoutes.QUIET_FLOOR_KEY])
        assertEquals(5, table.snapshot.size)

        // A full table takes only what there is room for, the backup's most recent first; its own levels all stay.
        var full: String? = null
        val crowded = PreampRouteTable(load = { full }, save = { full = it })
        for (i in 0 until 62) crowded.set("bluetooth:own-$i", -100 - i)
        val before = crowded.snapshot.toMap()
        crowded.mergeLowest(portable("bluetooth:a" to -3000, "bluetooth:b" to -2900, "bluetooth:c" to -2800, "bluetooth:own-0" to -500))
        assertEquals(64, crowded.snapshot.size)
        for ((key, level) in before) if (key != "bluetooth:own-0") assertEquals(level, crowded.snapshot[key], key)
        assertEquals(-500, crowded.snapshot["bluetooth:own-0"], "a level both know still takes the lower")
        assertEquals(null, crowded.snapshot["bluetooth:a"])
        assertEquals(-2900, crowded.snapshot["bluetooth:b"])
        assertEquals(-2800, crowded.snapshot["bluetooth:c"])
    }

    @Test
    fun aDamagedLineWithoutItsLevelHoldsEveryLostOutputAtTheQuietestSetting() {
        // The line of the DAC was cut after its key: the Bluetooth line above says nothing about what it held.
        val cut = EqualizerPreampRoutes.encode(mapOf("bluetooth:buds" to 0)) + "\nv1|7573623a646163"
        val decoded = EqualizerPreampRoutes.decodeChecked(cut)
        assertTrue(decoded.damaged)
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, decoded.lowestSeen)
        val table = PreampRouteTable(load = { cut }, save = {})
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, table.levelFor(EqualizerOutputKind.USB, "usb:dac"))
        assertEquals(0, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"), "what reads keeps its level")
    }

    @Test
    fun halfASurrogatePairInANameStillMakesAKeyThatReadsBack() {
        val key = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, "Buds \uD83C")
        val stored = EqualizerPreampRoutes.encode(mapOf(key to -700))
        assertEquals(mapOf(key to -700), EqualizerPreampRoutes.decode(stored))
    }

    @Test
    fun aRestoreNeverLiftsAnOutputAboveTheLevelWaitingForTheFirstOutputToCome() {
        // A level was set while no output could be named: whatever non-speaker output comes first takes it.
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set(EqualizerPreampRoutes.DEFAULT_KEY, -2400)
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        table.mergeLowest(portable("bluetooth:airpods" to 0, "speaker" to 0))
        assertEquals(-2400, table.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        assertEquals(-2400, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        assertEquals(0, table.levelFor(EqualizerOutputKind.SPEAKER, "speaker"), "the speaker never took that level")

        var second: String? = null
        val withJack = PreampRouteTable(load = { second }, save = { second = it })
        withJack.set("wired", -300)
        withJack.set(EqualizerPreampRoutes.DEFAULT_KEY, -2400)
        withJack.mergeLowest(portable("usb:x" to -600))
        assertEquals(-2400, withJack.levelFor(EqualizerOutputKind.USB, "usb:x"))
        assertFalse(withJack.isInherited("usb:x"), "the level set by hand for the first output to come is its own")

        // Set by hand, that level is handed on as it would have been without the restore: the first output took it
        // as its own, and a second dongle started from it.
        fun secondDongle(restore: String?): Int {
            var text: String? = null
            val third = PreampRouteTable(load = { text }, save = { text = it })
            third.set(EqualizerPreampRoutes.DEFAULT_KEY, -3000)
            restore?.let { third.mergeLowest(it) }
            assertEquals(-3000, third.enter(EqualizerOutputKind.WIRED, "wired"))
            third.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds")
            return third.enter(EqualizerOutputKind.USB, "usb:cx31993")
        }
        assertEquals(-3000, secondDongle(restore = null))
        assertEquals(-3000, secondDongle(restore = portable("wired" to -100)), "no louder with the backup than without")
    }

    private fun hexOf(bytes: ByteArray): String = bytes.joinToString("") { (it.toInt() and 0xff).toString(16).padStart(2, '0') }

    @Test
    fun aBackupKeyNoOutputCouldOwnIsNotTakenAndTheTableNeverWritesALineItWouldCallDamage() {
        val notText = hexOf("bluetooth:".encodeToByteArray() + ByteArray(180) { 0xff.toByte() })
        val tooLong = hexOf(("usb:" + "a".repeat(EqualizerPreampRoutes.MAX_NAME_CODE_POINTS + 1)).encodeToByteArray())
        val longest = "usb:" + "\uD83C\uDFA7".repeat(EqualizerPreampRoutes.MAX_NAME_CODE_POINTS)
        val crafted = listOf(
            "$notText:0",
            "$tooLong:-100",
            hexOf("usb:".encodeToByteArray()) + ":-3000",
            hexOf("speaker:x".encodeToByteArray()) + ":-3000",
            hexOf("default:x".encodeToByteArray()) + ":-3000",
            // Short enough to pass as a name, but no text: it would not read back the same.
            hexOf("bluetooth:".encodeToByteArray() + byteArrayOf(0xff.toByte(), 0xfe.toByte())) + ":0",
            // Not as keyFor writes a name: capitals, a blank in front, two in a row, a tab, one at the end of a short name.
            hexOf("usb:ABC".encodeToByteArray()) + ":-3000",
            hexOf("usb: x".encodeToByteArray()) + ":-3000",
            hexOf("usb:a  b".encodeToByteArray()) + ":-3000",
            hexOf("usb:a\tb".encodeToByteArray()) + ":-3000",
            hexOf("usb:x ".encodeToByteArray()) + ":-3000",
            // The same, one rule at a time: a capital anywhere, each other blank, a blank that is not a space at
            // either end, and a name of 65 characters that are two units each.
            hexOf("usb:xZ".encodeToByteArray()) + ":-3000",
            hexOf("usb:a\nb".encodeToByteArray()) + ":-3000",
            hexOf("usb:a\u000Bb".encodeToByteArray()) + ":-3000",
            hexOf("usb:a\u000Cb".encodeToByteArray()) + ":-3000",
            hexOf("usb:a\rb".encodeToByteArray()) + ":-3000",
            hexOf("usb:\u00A0x".encodeToByteArray()) + ":-3000",
            hexOf("usb:x\u00A0".encodeToByteArray()) + ":-3000",
            hexOf((longest + "\uD83C\uDFA7").encodeToByteArray()) + ":-3000",
            hexOf(longest.encodeToByteArray()) + ":-700",
            hexOf("usb:j".encodeToByteArray()).uppercase() + ":-200",
        ).joinToString(",")
        assertEquals(mapOf(longest to -700, "usb:j" to -200), EqualizerPreampRoutes.decodePortable(crafted))
        // What keyFor itself makes is taken, a name cut at full length after a blank included.
        val cutAfterBlank = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "a".repeat(63) + " tail")
        assertTrue(cutAfterBlank.endsWith(" "))
        val odd = listOf("Anna's AirPods  Pro", "\u041d\u0430\u0443\u0448\u043d\u0438\u043a\u0438 \uD83C\uDFA7", "dac:384k|hifi", "  JBL\tGO  ")
            .map { EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, it) } + cutAfterBlank
        val own = portable(*odd.map { it to -500 }.toTypedArray())
        assertEquals(odd.toSet(), EqualizerPreampRoutes.decodePortable(own).keys)

        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        table.set("usb:iems", -2400)
        table.set("bluetooth:car", 0)
        table.mergeLowest(crafted)
        assertFalse(EqualizerPreampRoutes.decodeChecked(stored).damaged, "what was written reads in full at the next start")
        val reopened = PreampRouteTable(load = { stored }, save = { stored = it })
        assertEquals(0, reopened.levelFor(EqualizerOutputKind.BLUETOOTH, "bluetooth:new"), "no floor came of it")
        assertEquals(-2400, reopened.levelFor(EqualizerOutputKind.USB, "usb:new"), "and no level nobody can raise")

        // Whatever a key is, a line the next start would not read is never written.
        val written = EqualizerPreampRoutes.encode(mapOf("usb:" + "a".repeat(600) to -100, "wired" to -200))
        val read = EqualizerPreampRoutes.decodeChecked(written)
        assertFalse(read.damaged)
        assertEquals(mapOf("wired" to -200), read.levels)

        // Of more pairs than the table holds, the last ones; a key named twice counts where it was named last.
        val many = (0 until 100).map { "bluetooth:d$it" to -100 - it } + ("bluetooth:d3" to -50)
        val kept = EqualizerPreampRoutes.decodePortable(many.joinToString(",") { (key, level) -> hexOf(key.encodeToByteArray()) + ":" + level })
        assertEquals(64, kept.size)
        assertEquals("bluetooth:d3", kept.keys.last())
        assertEquals(-103, kept["bluetooth:d3"], "the lower of its two levels")
        assertEquals(null, kept["bluetooth:d0"])
        assertEquals(-199, kept["bluetooth:d99"])
    }

    @Test
    fun aLevelNobodySetStaysNotItsOwnWhenItMovesToTheFirstOutput() {
        var broken: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800)) + "\nv2|62746c65|-2100|x|y"
        val table = PreampRouteTable(load = { broken }, save = { broken = it })
        assertEquals(-2100, table.enter(null, EqualizerPreampRoutes.DEFAULT_KEY), "no output could be named: the floor")
        assertEquals(-2100, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertTrue(table.isInherited("bluetooth:buds"))
        assertEquals(mapOf("usb:cx31993" to -1800), EqualizerPreampRoutes.decodePortable(table.exportHandSet()))

        // Nor does a restore make it an output's own, while it still waits for the first output or after it moved:
        // an output only the backup knows starts at that floor here.
        var again: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800)) + "\nv2|62746c65|-2100|x|y"
        val waiting = PreampRouteTable(load = { again }, save = { again = it })
        assertEquals(-2100, waiting.enter(null, EqualizerPreampRoutes.DEFAULT_KEY))
        for (restored in listOf(waiting, table)) {
            restored.mergeLowest(portable("usb:new" to -300))
            assertEquals(-2100, restored.levelFor(EqualizerOutputKind.USB, "usb:new"))
            assertTrue(restored.isInherited("usb:new"))
        }
    }

    @Test
    fun theFloorOfADamagedTableIsNobodysLevelAlsoUnderALevelSetForTheFirstOutput() {
        // A level set by hand for the first output, above the floor: the output starts at the floor, which nobody
        // set, and a backup must not carry it to another phone as this output's level.
        fun damaged(): PreampRouteTable {
            var text: String? = EqualizerPreampRoutes.encode(mapOf("usb:cx31993" to -1800)) + "\nv2|62746c65|-2100|x|y"
            return PreampRouteTable(load = { text }, save = { text = it })
        }
        val above = damaged()
        assertEquals(-2100, above.enter(null, EqualizerPreampRoutes.DEFAULT_KEY))
        above.set(EqualizerPreampRoutes.DEFAULT_KEY, -600)
        assertEquals(-2100, above.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertTrue(above.isInherited("bluetooth:buds"))
        assertEquals(mapOf("usb:cx31993" to -1800), EqualizerPreampRoutes.decodePortable(above.exportHandSet()))

        // Set below the floor, it is the listener's word and the output's own.
        val below = damaged()
        below.enter(null, EqualizerPreampRoutes.DEFAULT_KEY)
        below.set(EqualizerPreampRoutes.DEFAULT_KEY, -2700)
        assertEquals(-2700, below.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:buds"))
        assertFalse(below.isInherited("bluetooth:buds"))
        assertEquals(-2700, EqualizerPreampRoutes.decodePortable(below.exportHandSet())["bluetooth:buds"])
    }

    @Test
    fun aLevelSetByHandForTheFirstOutputIsNotLostWhereThatOutputStartsLowerStill() {
        // The level waiting for the first output is the listener's word. Taken by an output that would have started
        // lower anyway (here through a restored backup), it must still hold for the outputs after it, as it would
        // have without the restore.
        fun wiredAfterwards(restore: String?): Int {
            var text: String? = null
            val table = PreampRouteTable(load = { text }, save = { text = it })
            table.set(EqualizerPreampRoutes.DEFAULT_KEY, -1200)
            restore?.let { table.mergeLowest(it) }
            table.enter(EqualizerOutputKind.USB, "usb:b")
            assertFalse(table.isInherited("usb:b"))
            table.set("usb:a", 0)
            return table.enter(EqualizerOutputKind.WIRED, "wired")
        }
        assertEquals(-1200, wiredAfterwards(restore = null))
        assertTrue(wiredAfterwards(restore = portable("usb:a" to -2400)) <= -1200)

        // Equal to what the output would have started at, it is the output's own just the same.
        var second: String? = null
        val tie = PreampRouteTable(load = { second }, save = { second = it })
        tie.set("usb:a", -900)
        tie.set(EqualizerPreampRoutes.DEFAULT_KEY, -900)
        assertEquals(-900, tie.enter(EqualizerOutputKind.USB, "usb:b"))
        assertFalse(tie.isInherited("usb:b"))
    }

    @Test
    fun aNameIsCleanedOfTheSameBlanksOnEveryPlatform() {
        // Each of the six blanks, alone or in a run, becomes one space; nothing else does (a no-break space stays).
        assertEquals("usb:a b", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "A \t\n\u000B\u000C\rB"))
        for (blank in " \t\n\u000B\u000C\r") {
            assertEquals("usb:a b", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "a${blank}b"))
        }
        val noBreak = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "a\u00A0\u00A0b")
        assertEquals("usb:a\u00A0\u00A0b", noBreak)
        assertEquals(mapOf(noBreak to -500), EqualizerPreampRoutes.decodePortable(portable(noBreak to -500)))
    }
}
