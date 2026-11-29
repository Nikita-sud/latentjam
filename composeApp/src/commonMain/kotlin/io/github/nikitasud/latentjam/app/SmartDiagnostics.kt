/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

/** Writes a debug file where `adb pull` reaches it without run-as (Android: the app's external files dir); its path. */
internal expect fun writeDebugFile(name: String, text: String): String?

/** Appends one line to a debug file beside [writeDebugFile]'s (rotated past a few MB); false where unsupported. */
internal expect fun appendDebugLine(name: String, line: String): Boolean
