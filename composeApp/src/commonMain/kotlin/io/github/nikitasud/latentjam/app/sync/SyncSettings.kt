/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.DialogText
import io.github.nikitasud.latentjam.app.AppAlertDialog
import io.github.nikitasud.latentjam.app.AppGraph
import io.github.nikitasud.latentjam.app.AppLinearProgress
import io.github.nikitasud.latentjam.app.SettingsActionRow
import io.github.nikitasud.latentjam.app.SettingsBody
import io.github.nikitasud.latentjam.app.SettingsSection
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.action_cancel
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders_failed
import io.github.nikitasud.latentjam.app.generated.resources.sync_body
import io.github.nikitasud.latentjam.app.generated.resources.sync_change
import io.github.nikitasud.latentjam.app.generated.resources.sync_choose
import io.github.nikitasud.latentjam.app.generated.resources.sync_delete_failed
import io.github.nikitasud.latentjam.app.generated.resources.sync_delete_files
import io.github.nikitasud.latentjam.app.generated.resources.sync_device_absent
import io.github.nikitasud.latentjam.app.generated.resources.sync_done
import io.github.nikitasud.latentjam.app.generated.resources.sync_failed
import io.github.nikitasud.latentjam.app.generated.resources.sync_folder
import io.github.nikitasud.latentjam.app.generated.resources.sync_folder_missing
import io.github.nikitasud.latentjam.app.generated.resources.sync_history_off
import io.github.nikitasud.latentjam.app.generated.resources.sync_keep_files
import io.github.nikitasud.latentjam.app.generated.resources.sync_later_version
import io.github.nikitasud.latentjam.app.generated.resources.sync_listens_waiting
import io.github.nikitasud.latentjam.app.generated.resources.sync_no_access
import io.github.nikitasud.latentjam.app.generated.resources.sync_no_devices
import io.github.nikitasud.latentjam.app.generated.resources.sync_no_library
import io.github.nikitasud.latentjam.app.generated.resources.sync_now
import io.github.nikitasud.latentjam.app.generated.resources.sync_privacy_note
import io.github.nikitasud.latentjam.app.generated.resources.sync_running
import io.github.nikitasud.latentjam.app.generated.resources.sync_title
import io.github.nikitasud.latentjam.app.generated.resources.sync_turn_off
import io.github.nikitasud.latentjam.app.generated.resources.sync_turn_off_body
import io.github.nikitasud.latentjam.app.generated.resources.sync_turn_off_others
import io.github.nikitasud.latentjam.app.generated.resources.sync_unreadable
import io.github.nikitasud.latentjam.app.generated.resources.sync_warning
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** Off until a folder is chosen; what choosing one means for the listener's privacy is said before the choice. */
@Composable
internal fun SyncSection(snackbarHostState: SnackbarHostState) {
    val host = AppGraph.folderSync
    val scope = rememberCoroutineScope()
    val folder by host.place.chosen.collectAsState()
    val status by host.sync.status.collectAsState()
    var turningOff by remember { mutableStateOf(false) }
    val refused = stringResource(Res.string.settings_lyrics_folders_failed)
    val notRemoved = stringResource(Res.string.sync_delete_failed)
    val savesHistory by AppGraph.settings.saveListeningHistory.collectAsState()
    val pick = rememberSyncFolderPicker { usable ->
        if (usable) host.chosen() else scope.launch { snackbarHostState.showSnackbar(refused) }
    }

    SettingsSection(stringResource(Res.string.sync_title)) {
        SettingsBody(stringResource(Res.string.sync_body))
        SettingsBody(stringResource(Res.string.sync_warning))
        val name = folder
        if (name == null) {
            SettingsActionRow(title = stringResource(Res.string.sync_choose), subtitle = null, onClick = pick)
            return@SettingsSection
        }
        SettingsBody(stringResource(Res.string.sync_folder, name))
        if (!savesHistory) SettingsBody(stringResource(Res.string.sync_history_off))
        SyncReport(status)
        SettingsActionRow(
            title = stringResource(Res.string.sync_now), subtitle = null, enabled = !status.running, onClick = host::pass,
        )
        SettingsActionRow(title = stringResource(Res.string.sync_change), subtitle = null, onClick = pick)
        SettingsActionRow(title = stringResource(Res.string.sync_turn_off), subtitle = null, onClick = { turningOff = true })
    }

    if (turningOff) {
        fun turnOff(removeFiles: Boolean) {
            turningOff = false
            // The work is not the page's: left half-way, the files would be gone and the folder still chosen.
            val off = AppGraph.appScope.async { host.switchOff(removeFiles) }
            scope.launch { if (!off.await()) snackbarHostState.showSnackbar(notRemoved) }
        }
        AppAlertDialog(
            onDismissRequest = { turningOff = false },
            title = { Text(stringResource(Res.string.sync_turn_off)) },
            text = { DialogText(stringResource(Res.string.sync_turn_off_body) + " " + stringResource(Res.string.sync_turn_off_others)) },
            confirmButton = {
                Column {
                    TextButton(onClick = { turnOff(removeFiles = false) }) { Text(stringResource(Res.string.sync_keep_files)) }
                    TextButton(onClick = { turnOff(removeFiles = true) }) { Text(stringResource(Res.string.sync_delete_files)) }
                }
            },
            dismissButton = { TextButton(onClick = { turningOff = false }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
}

/** Beside every promise that something stays on this device: what sync writes elsewhere, while it is on. */
@Composable
internal fun SyncPrivacyNote() {
    if (AppGraph.folderSync.place.chosen.collectAsState().value == null) return
    SettingsBody(stringResource(Res.string.sync_privacy_note))
    if (!AppGraph.settings.saveListeningHistory.collectAsState().value) SettingsBody(stringResource(Res.string.sync_history_off))
}

@Composable
private fun SyncReport(status: SyncStatus) {
    if (status.running) {
        SettingsBody(stringResource(Res.string.sync_running))
        AppLinearProgress(modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp))
        return
    }
    val problem = when (status.problem) {
        SyncProblem.NO_ACCESS -> Res.string.sync_no_access
        SyncProblem.FOLDER_MISSING -> Res.string.sync_folder_missing
        SyncProblem.FAILED -> Res.string.sync_failed
        SyncProblem.NO_LIBRARY -> Res.string.sync_no_library
        SyncProblem.LATER_VERSION -> Res.string.sync_later_version
        null -> null
    }
    if (problem != null) SettingsBody(stringResource(problem))
    if (status.lastPassMs == null) return
    if (status.unreadable > 0) SettingsBody(stringResource(Res.string.sync_unreadable))
    if (status.listensWaiting) SettingsBody(stringResource(Res.string.sync_listens_waiting))
    if (problem == null && status.unreadable == 0 && !status.listensWaiting) SettingsBody(stringResource(Res.string.sync_done))
    if (status.devices.isEmpty()) SettingsBody(stringResource(Res.string.sync_no_devices))
    for (device in status.devices) {
        SettingsBody(
            if (device.absent == 0) device.name else pluralStringResource(Res.plurals.sync_device_absent, device.absent, device.name, device.absent),
        )
    }
}
