/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import androidx.test.platform.app.InstrumentationRegistry

/** Explicit target so device checks never accidentally test a different installed release. */
internal fun deviceAppPackage(): String =
    if (InstrumentationRegistry.getArguments().getString("preview") == "true") {
        "io.github.nikitasud.latentjam.kmp.preview"
    } else {
        "io.github.nikitasud.latentjam.kmp"
    }
