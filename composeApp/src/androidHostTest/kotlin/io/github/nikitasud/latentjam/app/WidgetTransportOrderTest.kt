/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.test.Test
import kotlin.test.assertEquals
import org.w3c.dom.Element
import org.w3c.dom.Node

/** The widgets' arrows are not mirrored in Arabic or Hebrew, so the row they stand in must not be either. */
internal class WidgetTransportOrderTest {
    @Test
    fun previousStaysLeftOfNextInEveryLanguage() {
        val layouts = listOf(File("src/androidMain/res/layout"), File("composeApp/src/androidMain/res/layout"))
            .first(File::isDirectory).listFiles()!!.filter { it.name.startsWith("widget_playback") }
        assertEquals(3, layouts.size)
        for (layout in layouts) {
            val document = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(layout)
            val views = document.getElementsByTagName("*").let { all -> List(all.length) { all.item(it) as Element } }
            for (id in listOf("widget_previous", "widget_play_pause", "widget_next")) {
                val button = views.single { it.getAttribute("android:id") == "@+id/$id" }
                val row = generateSequence<Node>(button.parentNode) { it.parentNode }.filterIsInstance<Element>()
                    .first { it.getAttribute("android:orientation") == "horizontal" }
                assertEquals("ltr", row.getAttribute("android:layoutDirection"), "${layout.name}: $id")
            }
        }
    }
}
