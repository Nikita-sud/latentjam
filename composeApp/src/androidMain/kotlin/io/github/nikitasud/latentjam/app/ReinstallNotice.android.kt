/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.pm.PackageManager
import android.os.Build
import java.security.MessageDigest

internal actual fun isSignedWithGitHubKey(): Boolean = runCatching {
    val context = AndroidAppContext.value
    val signatures = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        context.packageManager.getPackageInfo(context.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
            .signingInfo?.apkContentsSigners
    } else {
        @Suppress("DEPRECATION")
        context.packageManager.getPackageInfo(context.packageName, PackageManager.GET_SIGNATURES).signatures
    }
    signatures.orEmpty().any { sha256Hex(it.toByteArray()) == GITHUB_CERTIFICATE_SHA256 }
}.getOrDefault(false)

internal fun sha256Hex(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { (it.toInt() and 0xFF).toString(16).padStart(2, '0') }
