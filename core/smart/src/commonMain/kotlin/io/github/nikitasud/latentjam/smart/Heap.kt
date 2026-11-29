/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/** Bytes the managed heap can still grow by (maximum − used); Long.MAX_VALUE where the platform has no such limit. */
public expect fun heapHeadroomBytes(): Long
