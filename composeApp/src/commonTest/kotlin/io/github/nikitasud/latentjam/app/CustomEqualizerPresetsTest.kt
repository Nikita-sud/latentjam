/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.EqualizerBand
import io.github.nikitasud.latentjam.playback.EqualizerState
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class CustomEqualizerPresetsTest {

    private val curve = listOf(-300, -200, 0, 0, 100, 200, 300, 0, -100, -1500)

    private fun state(levels: List<Int>, bass: Int = 0, enabled: Boolean = true, active: Int? = null) = EqualizerState(
        available = true,
        enabled = enabled,
        bands = levels.mapIndexed { index, level -> EqualizerBand(index, 31 shl index, level) },
        activePreset = active,
        bassBoostStrength = bass,
    )

    @Test
    fun savingANewNameAddsItAndTheSameNameInAnyCaseReplacesItInPlace() {
        val one = assertNotNullList(CustomEqualizerPresets.saved(emptyList(), "  IEM   one ", curve, 200))
        assertEquals(listOf(CustomEqualizerPreset("IEM one", curve, 200)), one)
        val two = assertNotNullList(CustomEqualizerPresets.saved(one, "Buds", List(10) { 0 }, 0))
        val replaced = assertNotNullList(CustomEqualizerPresets.saved(two, "iem ONE", List(10) { 50 }, 0))
        assertEquals(listOf("iem ONE", "Buds"), replaced.map { it.name }, "the preset keeps its place and takes the new name's spelling")
        assertEquals(List(10) { 50 }, replaced[0].levels)
    }

    @Test
    fun aNameWithNothingVisibleIsRefused() {
        for (name in listOf("", "   ", "​‍", "\n\t")) {
            assertNull(CustomEqualizerPresets.saved(emptyList(), name, curve, 0), "name ${name.map { it.code }}")
        }
    }

    @Test
    fun aFullListTakesNoNewNameButStillReplacesAnExistingOne() {
        var list = emptyList<CustomEqualizerPreset>()
        repeat(CustomEqualizerPresets.MAX_PRESETS) { list = assertNotNullList(CustomEqualizerPresets.saved(list, "P$it", curve, 0)) }
        assertNull(CustomEqualizerPresets.saved(list, "One more", curve, 0))
        val replaced = assertNotNullList(CustomEqualizerPresets.saved(list, "p3", List(10) { 0 }, 0))
        assertEquals(CustomEqualizerPresets.MAX_PRESETS, replaced.size)
    }

    @Test
    fun valuesAreClampedAndALongNameIsCutWithoutSplittingACharacter() {
        val wild = assertNotNullList(CustomEqualizerPresets.saved(emptyList(), "x", listOf(9999, -9999), 5000))
        assertEquals(listOf(1500, -1500) + List(8) { 0 }, wild[0].levels)
        assertEquals(1000, wild[0].bass)
        val emoji = "a".repeat(CustomEqualizerPresets.MAX_NAME_CHARS - 1) + "🎧"
        val cut = CustomEqualizerPresets.cleanName(emoji)
        assertEquals("a".repeat(CustomEqualizerPresets.MAX_NAME_CHARS - 1), cut)
    }

    @Test
    fun renamingRefusesANameAnotherPresetHasButAllowsChangingCase() {
        val list = listOf(CustomEqualizerPreset("A", curve, 0), CustomEqualizerPreset("B", curve, 0))
        assertNull(CustomEqualizerPresets.renamed(list, 0, "b"))
        assertNull(CustomEqualizerPresets.renamed(list, 0, " "))
        assertEquals(listOf("a", "B"), CustomEqualizerPresets.renamed(list, 0, "a")?.map { it.name })
        assertEquals(listOf("B"), CustomEqualizerPresets.removed(list, 0).map { it.name })
        assertEquals(list, CustomEqualizerPresets.removed(list, 7))
    }

    @Test
    fun aSavedPresetPlaysOnlyWhileTheCurveIsExactlyItsOwn() {
        val list = listOf(CustomEqualizerPreset("A", List(10) { 0 }, 0), CustomEqualizerPreset("B", curve, 300))
        assertEquals(1, CustomEqualizerPresets.playing(list, state(curve, bass = 300)))
        assertEquals(-1, CustomEqualizerPresets.playing(list, state(curve, bass = 0)), "the bass is part of it")
        assertEquals(-1, CustomEqualizerPresets.playing(list, state(curve, bass = 300, enabled = false)))
        assertEquals(-1, CustomEqualizerPresets.playing(list, state(List(10) { 0 }, active = 0)), "a built-in preset is shown as itself")
        assertEquals(0, CustomEqualizerPresets.playing(list, state(List(10) { 0 })))
    }

    @Test
    fun ofTwoPresetsWithOneCurveTheOneChosenLastIsShownAsPlaying() {
        val list = listOf(CustomEqualizerPreset("Headphones", curve, 0), CustomEqualizerPreset("Car", curve, 0))
        assertEquals(0, CustomEqualizerPresets.playing(list, state(curve)))
        assertEquals(1, CustomEqualizerPresets.playing(list, state(curve), preferred = "car"))
        assertEquals(0, CustomEqualizerPresets.playing(list, state(curve), preferred = "Gone"))
    }

    @Test
    fun theStoredTextRoundTripsAndADamagedEntryIsLeftOutAlone() {
        val list = listOf(
            CustomEqualizerPreset("IEM; \"x\" = 1, : .", curve, 250),
            CustomEqualizerPreset("Наушники 🎧", List(10) { -1500 }, 1000),
        )
        val text = CustomEqualizerPresets.encode(list)
        assertTrue(CustomEqualizerPresets.isEncoded(text))
        assertEquals(list, CustomEqualizerPresets.decode(text))
        val damaged = listOf(text, "zz:1.2:3", "41:1.2.3:0", "41:" + List(10) { 9999 }.joinToString(".") + ":0", "42").joinToString(",")
        assertEquals(list, CustomEqualizerPresets.decode(damaged))
        assertEquals(emptyList(), CustomEqualizerPresets.decode(null))
        assertTrue(!CustomEqualizerPresets.isEncoded("4142;x=1"))
    }

    @Test
    fun aDecodedListKeepsTheFirstOfTwoNamesThatDifferOnlyInCaseAndNoMoreThanTheLimit() {
        val many = (0..CustomEqualizerPresets.MAX_PRESETS + 3).map { CustomEqualizerPreset("P$it", curve, 0) }
        val doubled = listOf(CustomEqualizerPreset("Same", curve, 0), CustomEqualizerPreset("SAME", List(10) { 0 }, 0)) + many
        val read = CustomEqualizerPresets.decode(CustomEqualizerPresets.encode(doubled))
        assertEquals(CustomEqualizerPresets.MAX_PRESETS, read.size)
        assertEquals(curve, read[0].levels)
        assertEquals("P0", read[1].name)
    }

    @Test
    fun aMergeKeepsTheDevicesPresetsAndAddsOnlyNewNamesWhileThereIsRoom() {
        val device = listOf(CustomEqualizerPreset("A", curve, 0))
        val file = listOf(CustomEqualizerPreset("a", List(10) { 0 }, 0), CustomEqualizerPreset("B", curve, 0))
        assertEquals(listOf("A", "B"), CustomEqualizerPresets.merged(device, file).map { it.name })
        assertEquals(curve, CustomEqualizerPresets.merged(device, file)[0].levels)
        val full = (0 until CustomEqualizerPresets.MAX_PRESETS).map { CustomEqualizerPreset("D$it", curve, 0) }
        assertEquals(full, CustomEqualizerPresets.merged(full, file))
    }

    private fun assertNotNullList(value: List<CustomEqualizerPreset>?): List<CustomEqualizerPreset> =
        kotlin.test.assertNotNull(value)

    @Test
    fun aLongNameWhoseVisiblePartIsCutOffIsNoName() {
        val name = "\u200B".repeat(CustomEqualizerPresets.MAX_NAME_CHARS) + "a"
        assertEquals("", CustomEqualizerPresets.cleanName(name))
        assertEquals(CustomEqualizerPresets.cleanName(name), CustomEqualizerPresets.cleanName(CustomEqualizerPresets.cleanName(name)))
    }
}
