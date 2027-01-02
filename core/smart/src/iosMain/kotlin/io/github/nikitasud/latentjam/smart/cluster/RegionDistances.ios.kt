// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart.cluster

// The iOS shell supplies the embedding only. Region clustering uses the common implementation.
internal actual fun nativeRegionDistances(
    rows: FloatArray, n: Int, dim: Int, inverseNorms: DoubleArray, output: DoubleArray, cancellation: MapCancellation,
): Int = 3
