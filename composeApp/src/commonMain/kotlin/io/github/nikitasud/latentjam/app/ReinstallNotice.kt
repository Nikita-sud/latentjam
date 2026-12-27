/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_after
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_backup
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_ok
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_steps
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_stores
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_title
import io.github.nikitasud.latentjam.app.generated.resources.reinstall_why
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/**
 * The certificate of the APKs on GitHub up to this version. 1.0.0 is signed with another, which Android does not install
 * over this one. F-Droid and Google Play sign with keys of their own, and their listeners have nothing to do.
 */
internal const val GITHUB_CERTIFICATE_SHA256 = "dd7001b32e9693c346d596fccdd65e6d307590a21878c49d785a2cabb4554a2b"

/** Whether this installation carries [GITHUB_CERTIFICATE_SHA256]; never on iOS. */
internal expect fun isSignedWithGitHubKey(): Boolean

internal const val GOOGLE_PLAY_URL = "https://play.google.com/store/apps/details?id=io.github.nikitasud.latentjam.kmp"
internal const val F_DROID_URL = "https://f-droid.org/packages/io.github.nikitasud.latentjam.kmp/"

/** Not over the system's permission questions, and not before there are songs: until then there is nothing to lose. */
internal fun showsReinstallNotice(signedWithGitHubKey: Boolean, seen: Boolean, promptPending: Boolean, hasSongs: Boolean): Boolean =
    signedWithGitHubKey && !seen && !promptPending && hasSongs

/**
 * Says once, in the last version under the old key, that the next one needs a reinstall. It counts as seen when the
 * listener answers it, so that a process ended behind it does not lose it; the backup page keeps saying it.
 */
@Composable
internal fun ReinstallNotice(hasSongs: Boolean, snackbar: SnackbarHostState, onBackup: () -> Unit) {
    val settings = AppGraph.settings
    val signed = remember { isSignedWithGitHubKey() }
    val seen by settings.reinstallNoticeSeen.collectAsState()
    val promptPending by AppGraph.permissions.notificationPromptPending.collectAsState()
    if (!showsReinstallNotice(signed, seen, promptPending, hasSongs)) return
    fun answered() = settings.setReinstallNoticeSeen(true)
    AppAlertDialog(
        onDismissRequest = ::answered,
        // It opens by itself, often under a finger on its way to a song: only Back and the buttons answer it.
        properties = DialogProperties(dismissOnClickOutside = false),
        title = { Text(stringResource(Res.string.reinstall_title)) },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(stringResource(Res.string.reinstall_why))
                Text(stringResource(Res.string.reinstall_stores))
                Text(stringResource(Res.string.reinstall_steps))
                Text(stringResource(Res.string.reinstall_after))
                // The copy comes first: uninstalling erases the playlists and the history.
                Column {
                    Button(
                        onClick = {
                            answered()
                            onBackup()
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text(stringResource(Res.string.reinstall_backup)) }
                    StoreButtons(snackbar)
                }
            }
        },
        confirmButton = { TextButton(onClick = ::answered) { Text(stringResource(Res.string.reinstall_ok)) } },
    )
}

@Composable
private fun StoreButtons(snackbar: SnackbarHostState) {
    val open = rememberStoreOpener(snackbar)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton(onClick = { open(GOOGLE_PLAY_URL) }) { Text("Google Play") }
        OutlinedButton(onClick = { open(F_DROID_URL) }) { Text("F-Droid") }
    }
}

@Composable
private fun rememberStoreOpener(snackbar: SnackbarHostState): (String) -> Unit {
    val uriHandler = LocalUriHandler.current
    val scope = rememberCoroutineScope()
    return { address -> openLink(address, uriHandler::openUri) { scope.launch { snackbar.showSnackbar(it) } } }
}

/** The same on the backup page, where it stays. */
@Composable
internal fun ReinstallSettingsNote(snackbar: SnackbarHostState) {
    if (!remember { isSignedWithGitHubKey() }) return
    val open = rememberStoreOpener(snackbar)
    SettingsSection(stringResource(Res.string.reinstall_title)) {
        SettingsBody(stringResource(Res.string.reinstall_why))
        SettingsBody(stringResource(Res.string.reinstall_stores))
        SettingsBody(stringResource(Res.string.reinstall_steps))
        SettingsBody(stringResource(Res.string.reinstall_after))
        SettingsActionRow(title = "Google Play", subtitle = null, onClick = { open(GOOGLE_PLAY_URL) })
        SettingsActionRow(title = "F-Droid", subtitle = null, onClick = { open(F_DROID_URL) })
    }
}
