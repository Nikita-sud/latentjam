/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.IosPrivateFiles
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class IosPayloadFileTest {
    private val files = checkNotNull(IosPrivateFiles.payloads())
    private val name = "payload-test"
    private var legacy: String? = "old"
    private fun payload() = IosPayloadFile(name, files, readLegacy = { legacy }, removeLegacy = { legacy = null })

    @AfterTest
    fun clean() = files.delete(name)

    @Test
    fun theOldValueIsReadUntilAFileTakesItsPlace() {
        assertEquals("old", payload().read())
        payload().write("new")
        assertNull(legacy)
        assertEquals("new", payload().read())
    }

    @Test
    fun aTextLongerThanNSUserDefaultsKeepsIsRead() {
        val long = "\u0436".repeat(5_000_000)
        payload().write(long)
        assertEquals(long, payload().read())
    }

    @Test
    fun aWriteThatFailsKeepsTheOldValue() {
        val nowhere = IosPayloadFile(name, files = null, readLegacy = { legacy }, removeLegacy = { legacy = null })
        runCatching { nowhere.write("new") }
        assertEquals("old", nowhere.read())
    }

    @Test
    fun aLongTextGoesToAFileAndAShortOneBack() {
        var short: String? = null
        fun text() = IosLongText(name, files, readShort = { short }, writeShort = { short = it })
        assertNull(text().read())
        text().write("queue")
        assertEquals("queue", text().read())
        val long = "\u0436".repeat(IosLongText.SHORT_LENGTH + 1)
        text().write(long)
        assertNull(short)
        assertEquals(long, text().read())
        text().write("next")
        assertEquals("next", short)
        assertNull(files.read(name))
        text().write(long)
        text().write(null)
        assertNull(text().read())
    }
}
