/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.*
import io.github.nikitasud.latentjam.playback.EqualizerController
import io.github.nikitasud.latentjam.playback.EqualizerPreset
import io.github.nikitasud.latentjam.playback.EqualizerState
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/**
 * The Presets card's head and chips: the built-in presets, then the ones the listener saved (issue #46). Save keeps
 * the curve that plays now under a name; a saved preset that plays now can be renamed or deleted. A saved preset is
 * shown as playing while the curve is exactly its own, so moving a band clears it as it clears a built-in one.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun EqualizerPresetChooser(
    state: EqualizerState,
    equalizer: EqualizerController,
    settings: AppSettings,
    /** The saved preset the listener chose or saved last: of two with the same curve, the one shown as playing. */
    lastName: String?,
    onLastName: (String?) -> Unit,
    builtInLabel: @Composable (EqualizerPreset) -> String,
) {
    val scope = rememberCoroutineScope()
    val saved by settings.customEqualizerPresets.collectAsState()
    val playing = CustomEqualizerPresets.playing(saved, state, lastName)
    // A saved name must not read as a built-in preset's: two chips with one label could not be told apart.
    val builtInNames = state.presets.map { builtInLabel(it) }
    var dialog by rememberSaveable(stateSaver = PresetDialogSaver) { mutableStateOf(null) }

    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(Res.string.equalizer_presets), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
        // A curve that is not heard is not offered for saving: the equalizer must be on.
        TextButton(onClick = { dialog = PresetDialog.Save }, enabled = state.enabled) {
            Text(stringResource(Res.string.equalizer_preset_save))
        }
        TextButton(onClick = { scope.launch { equalizer.reset() } }) {
            Text(stringResource(Res.string.equalizer_reset_short))
        }
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        state.presets.forEach { preset ->
            AppChoiceChip(
                selected = state.activePreset == preset.index,
                onClick = { scope.launch { equalizer.applyPreset(preset.index) } },
                label = builtInLabel(preset),
            )
        }
        saved.forEachIndexed { index, preset ->
            AppChoiceChip(
                selected = index == playing,
                onClick = {
                    onLastName(preset.name)
                    scope.launch { equalizer.applyCurve(preset.levels, preset.bass) }
                },
                label = preset.name,
            )
        }
    }
    saved.getOrNull(playing)?.let { preset ->
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = { dialog = PresetDialog.Rename(preset.name) }) { Text(stringResource(Res.string.action_rename)) }
            TextButton(onClick = { dialog = PresetDialog.Delete(preset.name) }) { Text(stringResource(Res.string.action_delete)) }
        }
    }

    when (val shown = dialog) {
        null -> Unit
        PresetDialog.Save -> {
            // Saving over a preset is offered only for the one playing now: a preset chosen earlier, before a
            // built-in one or a band move, is not what the listener hears and must not be replaced in one tap.
            val suggested = saved.getOrNull(playing)?.name ?: defaultPresetName(saved)
            PresetNameDialog(
                title = stringResource(Res.string.equalizer_preset_save_title),
                initialName = suggested,
                verdict = { name -> saveVerdict(saved, builtInNames, name) },
                onConfirm = { name ->
                    val levels = state.bands.sortedBy { it.index }.map { it.levelMillibels }
                    val bass = state.bassBoostStrength
                    CustomEqualizerPresets.saved(saved, name, levels, bass)?.let { updated ->
                        settings.setCustomEqualizerPresets(updated)
                        onLastName(CustomEqualizerPresets.cleanName(name))
                        // The same sound, now as the saved preset: it shows as playing and can be renamed at once,
                        // also when the curve was a built-in preset's.
                        scope.launch { equalizer.applyCurve(levels, bass) }
                    }
                    dialog = null
                },
                onDismiss = { dialog = null },
            )
        }
        is PresetDialog.Rename -> {
            val index = CustomEqualizerPresets.indexOfName(saved, shown.name)
            PresetNameDialog(
                title = stringResource(Res.string.equalizer_preset_rename_title),
                initialName = shown.name,
                verdict = { name -> renameVerdict(saved, builtInNames, index, name) },
                onConfirm = { name ->
                    CustomEqualizerPresets.renamed(saved, index, name)?.let { updated ->
                        settings.setCustomEqualizerPresets(updated)
                        if (lastName.equals(shown.name, ignoreCase = true)) onLastName(CustomEqualizerPresets.cleanName(name))
                    }
                    dialog = null
                },
                onDismiss = { dialog = null },
            )
        }
        is PresetDialog.Delete -> AppAlertDialog(
            onDismissRequest = { dialog = null },
            title = { Text(stringResource(Res.string.equalizer_preset_delete_title, shown.name)) },
            text = { DialogText(stringResource(Res.string.equalizer_preset_delete_body)) },
            confirmButton = {
                TextButton(onClick = {
                    val index = CustomEqualizerPresets.indexOfName(saved, shown.name)
                    settings.setCustomEqualizerPresets(CustomEqualizerPresets.removed(saved, index))
                    if (lastName.equals(shown.name, ignoreCase = true)) onLastName(null)
                    dialog = null
                }) { Text(stringResource(Res.string.action_delete)) }
            },
            dismissButton = { TextButton(onClick = { dialog = null }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
}

/** The name the name field holds, judged: what the confirm button says, a note under the field, and whether it may go. */
private data class NameVerdict(val confirm: String, val note: String?, val isError: Boolean, val allowed: Boolean)

@Composable
private fun saveVerdict(saved: List<CustomEqualizerPreset>, builtIn: List<String>, name: String): NameVerdict {
    val clean = CustomEqualizerPresets.cleanName(name)
    val replaces = clean.isNotEmpty() && CustomEqualizerPresets.indexOfName(saved, clean) >= 0
    // Only a new name is held against the built-in labels: a preset that came with one (a backup, another language)
    // can still be updated in place.
    val builtInName = !replaces && isBuiltInName(builtIn, clean)
    val full = !replaces && saved.size >= CustomEqualizerPresets.MAX_PRESETS
    return NameVerdict(
        confirm = stringResource(if (replaces) Res.string.equalizer_preset_replace else Res.string.equalizer_preset_save),
        note = when {
            builtInName -> stringResource(Res.string.equalizer_preset_name_taken)
            full -> stringResource(Res.string.equalizer_preset_full, CustomEqualizerPresets.MAX_PRESETS)
            replaces -> stringResource(Res.string.equalizer_preset_replace_note)
            else -> null
        },
        isError = full || builtInName,
        allowed = clean.isNotEmpty() && !full && !builtInName,
    )
}

private fun isBuiltInName(builtIn: List<String>, clean: String): Boolean =
    clean.isNotEmpty() && builtIn.any { it.equals(clean, ignoreCase = true) }

@Composable
private fun renameVerdict(saved: List<CustomEqualizerPreset>, builtIn: List<String>, index: Int, name: String): NameVerdict {
    val clean = CustomEqualizerPresets.cleanName(name)
    val other = CustomEqualizerPresets.indexOfName(saved, clean)
    val taken = clean.isNotEmpty() && (other >= 0 && other != index || isBuiltInName(builtIn, clean))
    return NameVerdict(
        confirm = stringResource(Res.string.action_rename),
        note = if (taken) stringResource(Res.string.equalizer_preset_name_taken) else null,
        isError = taken,
        allowed = clean.isNotEmpty() && !taken && index >= 0,
    )
}

/** "My preset 1", or the first number no saved preset is named with. */
@Composable
private fun defaultPresetName(saved: List<CustomEqualizerPreset>): String {
    // One lookup, then plain text: at most MAX_PRESETS names can be taken, so a free number is found.
    val pattern = stringResource(Res.string.equalizer_preset_default_name)
    return (saved.size + 1..saved.size + CustomEqualizerPresets.MAX_PRESETS + 1)
        .map { pattern.replace("%1\$d", it.toString()) }
        .first { CustomEqualizerPresets.indexOfName(saved, it) < 0 }
}

internal sealed interface PresetDialog {
    data object Save : PresetDialog
    data class Rename(val name: String) : PresetDialog
    data class Delete(val name: String) : PresetDialog
}

/**
 * The open dialog comes back with a rebuilt screen, as the name typed in it does. Without it that name waited for the
 * next dialog, and stood there in place of the preset's own.
 */
internal val PresetDialogSaver: Saver<PresetDialog?, List<String>> = Saver(
    save = { shown ->
        when (shown) {
            null -> emptyList()
            PresetDialog.Save -> listOf("save")
            is PresetDialog.Rename -> listOf("rename", shown.name)
            is PresetDialog.Delete -> listOf("delete", shown.name)
        }
    },
    restore = { saved ->
        when (saved.firstOrNull()) {
            "save" -> PresetDialog.Save
            "rename" -> PresetDialog.Rename(saved[1])
            "delete" -> PresetDialog.Delete(saved[1])
            else -> null
        }
    },
)

@Composable
private fun PresetNameDialog(
    title: String,
    initialName: String,
    verdict: @Composable (String) -> NameVerdict,
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var name by rememberSaveable { mutableStateOf(initialName.withinNameLimit()) }
    val judged = verdict(name)
    val focusRequester = remember { FocusRequester() }
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            // A low window or large text leaves less than this needs, and what is over is cut without a sign.
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                EditorTextField(
                    label = stringResource(Res.string.equalizer_preset_name),
                    value = name,
                    onValueChange = { name = it.withinNameLimit() },
                    isError = judged.isError,
                    modifier = Modifier.focusRequester(focusRequester),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { if (judged.allowed) onConfirm(name) }),
                )
                judged.note?.let { note ->
                    Text(
                        note,
                        style = MaterialTheme.typography.bodySmall,
                        color = if (judged.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.announced(),
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(name) }, enabled = judged.allowed) { Text(judged.confirm) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
    )
    LaunchedEffect(Unit) {
        withFrameNanos { }
        runCatching { focusRequester.requestFocus() }
    }
}
