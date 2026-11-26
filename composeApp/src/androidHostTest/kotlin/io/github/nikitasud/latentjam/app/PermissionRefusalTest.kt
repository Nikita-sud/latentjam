/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class PermissionRefusalTest {
    @Test
    fun aDismissedDialogIsNotARefusalForGood() {
        // Tapped outside the system's dialog, or Back: no rationale is due, and the dialog would come up again.
        assertFalse(refusedForGood(rationaleBefore = false, rationaleAfter = false, answeredAfterMs = 2_400))
        // The first "Don't allow": a rationale is due now.
        assertFalse(refusedForGood(rationaleBefore = false, rationaleAfter = true, answeredAfterMs = 1_800))
        // The second one: it was due, and is not any more.
        assertTrue(refusedForGood(rationaleBefore = true, rationaleAfter = false, answeredAfterMs = 1_500))
        // Refused for good earlier: the system answers at once and shows nothing.
        assertTrue(refusedForGood(rationaleBefore = false, rationaleAfter = false, answeredAfterMs = 40))
        // The Activity was recreated under the dialog and nothing is known of the request: not for good.
        assertFalse(refusedForGood(rationaleBefore = false, rationaleAfter = false, answeredAfterMs = 9_000_000))
        // A second answer of that kind in a row offers the settings: a system slow to refuse must not leave a
        // button that does nothing.
        assertTrue(refusedForGood(rationaleBefore = false, rationaleAfter = false, answeredAfterMs = 900, unexplainedBefore = 1))
        assertFalse(refusedForGood(rationaleBefore = false, rationaleAfter = true, answeredAfterMs = 900, unexplainedBefore = 1))
    }
}
