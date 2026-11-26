/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

internal class PlaylistShortcutChangesTest {
    private fun pinned(id: String, label: String, enabled: Boolean = true) = PinnedPlaylistShortcut(id, label, enabled)

    @Test
    fun aRestoredBackupLeavesNoShortcutSayingWhatIsNoLongerTrue() {
        // "Road" was deleted (its icon greyed out) and the backup brings it back under the same id; "Gym" is
        // dropped by the restore; "Evening" comes back under another name; "Morning" is as it was.
        val changes = playlistShortcutChanges(
            pinned = listOf(
                pinned("road", "Road", enabled = false),
                pinned("gym", "Gym"),
                pinned("evening", "Evening"),
                pinned("morning", "Morning"),
            ),
            playlists = mapOf("road" to "Road", "evening" to "Late evening", "morning" to "Morning"),
        )
        assertEquals(listOf(pinned("gym", "Gym")), changes.disable)
        assertEquals(listOf("road"), changes.enable)
        assertEquals(mapOf("evening" to "Late evening"), changes.rename)
    }

    @Test
    fun shortcutsThatAreTrueAlreadyAreLeftAlone() {
        val changes = playlistShortcutChanges(
            pinned = listOf(pinned("a", "A"), pinned("gone", "Gone", enabled = false)),
            playlists = mapOf("a" to "A", "other" to "Never pinned"),
        )
        assertEquals(PlaylistShortcutChanges(), changes)
        assertEquals(PlaylistShortcutChanges(), playlistShortcutChanges(emptyList(), mapOf("a" to "A")))
    }
}
