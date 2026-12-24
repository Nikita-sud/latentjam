/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.tag_problem_bad_year
import io.github.nikitasud.latentjam.app.generated.resources.action_edit_album
import io.github.nikitasud.latentjam.app.generated.resources.action_edit_artist
import io.github.nikitasud.latentjam.app.generated.resources.bulk_different
import io.github.nikitasud.latentjam.app.generated.resources.bulk_done
import io.github.nikitasud.latentjam.app.generated.resources.bulk_file_reason
import io.github.nikitasud.latentjam.app.generated.resources.bulk_keep_field
import io.github.nikitasud.latentjam.app.generated.resources.bulk_kept
import io.github.nikitasud.latentjam.app.generated.resources.bulk_more_files
import io.github.nikitasud.latentjam.app.generated.resources.bulk_not_changed
import io.github.nikitasud.latentjam.app.generated.resources.bulk_not_editable
import io.github.nikitasud.latentjam.app.generated.resources.bulk_nothing_editable
import io.github.nikitasud.latentjam.app.generated.resources.bulk_reading
import io.github.nikitasud.latentjam.app.generated.resources.bulk_remove_field
import io.github.nikitasud.latentjam.app.generated.resources.bulk_removed_all
import io.github.nikitasud.latentjam.app.generated.resources.bulk_removed_one
import io.github.nikitasud.latentjam.app.generated.resources.bulk_result
import io.github.nikitasud.latentjam.app.generated.resources.bulk_save
import io.github.nikitasud.latentjam.app.generated.resources.bulk_saving
import io.github.nikitasud.latentjam.app.generated.resources.bulk_stop
import io.github.nikitasud.latentjam.app.generated.resources.count_fields
import io.github.nikitasud.latentjam.app.generated.resources.count_files
import io.github.nikitasud.latentjam.app.generated.resources.info_album
import io.github.nikitasud.latentjam.app.generated.resources.info_album_artist
import io.github.nikitasud.latentjam.app.generated.resources.info_artist
import io.github.nikitasud.latentjam.app.generated.resources.info_cancel
import io.github.nikitasud.latentjam.app.generated.resources.info_disc_number
import io.github.nikitasud.latentjam.app.generated.resources.info_disc_total
import io.github.nikitasud.latentjam.app.generated.resources.info_edit
import io.github.nikitasud.latentjam.app.generated.resources.info_genre
import io.github.nikitasud.latentjam.app.generated.resources.info_save
import io.github.nikitasud.latentjam.app.generated.resources.info_saving
import io.github.nikitasud.latentjam.app.generated.resources.info_track_total
import io.github.nikitasud.latentjam.app.generated.resources.info_year
import io.github.nikitasud.latentjam.library.tags.CoverEdit
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** Where an N-track edit was opened from: it names the sheet and puts that field first. */
internal enum class BulkEditScope { ALBUM, ARTIST, SELECTION }

private fun bulkFormSaver(draft: TagDraft) = Saver<BulkTagForm, List<String>>(
    save = { draft.save(it.toSaveable()) },
    restore = { BulkTagForm.fromSaveable(draft.restore(it)) },
)

private val BulkResultSaver = Saver<BulkResult?, List<String>>(
    save = { it?.toSaveable() ?: emptyList() },
    restore = { BulkResult.fromSaveable(it) },
)

/**
 * Edits the fields [tracks] can share, all at once (spec §6.2–§6.3).
 *
 * The sheet reads every file first, so which files cannot be edited, and why, is known before
 * anything is typed. Those files are set aside, never sent to the writer. The files are read once
 * per set of tracks: a rescan while the sheet is open does not read them again, so the fields never
 * vanish mid-edit. That is safe because a field the user left alone is never written, whatever the
 * files hold by the time of the save.
 *
 * [onSaved] runs after any save that wrote at least one file, with the tracks the save was for. A
 * save that wrote every file closes the sheet; any other result stays on screen, file by file.
 */
@Composable
internal fun BulkTagEditorSheet(
    tracks: List<TrackDescriptor>,
    scope: BulkEditScope,
    onSaved: (List<TrackDescriptor>, TagSaveResult) -> Unit,
    onDismiss: () -> Unit,
) {
    // Everything the sheet saves is saved inside this key ([savedEditKey]), so it comes back only to these tracks.
    key(savedEditKey("bulk", tracks.map { it.id })) { BulkTagEditorSheetContent(tracks, scope, onSaved, onDismiss) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BulkTagEditorSheetContent(
    tracks: List<TrackDescriptor>,
    scope: BulkEditScope,
    onSaved: (List<TrackDescriptor>, TagSaveResult) -> Unit,
    onDismiss: () -> Unit,
) {
    val coroutines = rememberCoroutineScope()
    val access = rememberTagWriteAccess()
    val trackIds = remember(tracks) { tracks.map { it.id } }
    var targets by remember(trackIds) { mutableStateOf<BulkTargets?>(null) }
    var readCount by remember(trackIds) { mutableIntStateOf(0) }
    LaunchedEffect(trackIds) {
        targets = readBulkTargets(tracks, onRead = { readCount++ }, read = ::readTagFile)
    }
    val baseline = remember(targets) { targets?.let { BulkBaseline.of(it.editable.map { (_, snapshot) -> snapshot }) } }
    val editable = remember(targets) { targets?.editable?.map { it.first }.orEmpty() }

    val draft = remember(trackIds) { TagDraft(tagDraftFiles) }
    var form by rememberSaveable(trackIds, stateSaver = bulkFormSaver(draft)) { mutableStateOf(BulkTagForm()) }
    var result by rememberSaveable(trackIds, stateSaver = BulkResultSaver) { mutableStateOf(null) }
    var failure by remember(trackIds) { mutableStateOf<TagProblem?>(null) }

    // On the app's scope: the sheet's own is cancelled as it leaves, which would keep the file.
    fun forgetPickedCover() {
        (form.cover as? CoverChoice.Replace)?.let { AppGraph.appScope.launch { deleteTagCover(it.reference) } }
    }

    val saver = rememberTagSaver { finished ->
        // The user closed the system's permission dialog. They know they did.
        if (finished.cancelled) return@rememberTagSaver
        if (finished.lost) {
            failure = TagProblem.LOST
            return@rememberTagSaver
        }
        if (finished.savedCount > 0) {
            // From the result's own keys, so a report claimed after recreation, before the files
            // were read again, still names the right tracks.
            val keys = finished.entries.mapTo(HashSet()) { it.key }
            onSaved(tracks.filter { access?.keyOf(it) in keys }, finished)
        }
        if (finished.notChanged.isEmpty()) {
            forgetPickedCover()
            draft.forget()
            onDismiss()
        } else {
            result = BulkResult.of(finished)
        }
    }
    val saving = saver?.busy == true
    val progress = saver?.progress()
    // True from "Replace" until the pick reports back: the image is decoded after the picker has closed, and a
    // save started meanwhile went without it (see the single-track editor).
    var picking by remember { mutableStateOf(false) }
    val pickCover = rememberTagCoverPicker { pick ->
        picking = false
        when (pick) {
            is TagCoverPick.Picked -> {
                forgetPickedCover()
                form = form.copy(cover = CoverChoice.Replace(pick.reference))
            }
            TagCoverPick.Failed -> failure = TagProblem.BAD_IMAGE
            TagCoverPick.Cancelled -> Unit
        }
    }
    // True from the Save tap until the saver owns the request: reading a picked cover suspends.
    var starting by remember { mutableStateOf(false) }
    val busy = saving || starting

    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var askDiscard by remember { mutableStateOf(false) }
    // Snapshot state, read when asked. A shown result has nothing left to lose.
    val sheetBusy = { starting || saver?.busy == true }
    val unsaved = { result == null && form.hasUnsaved(baseline) }
    val sheetState = rememberEditorSheetState(busy = sheetBusy, unsaved = unsaved, onUnsaved = { askDiscard = true })
    val discard = {
        askDiscard = false
        forgetPickedCover()
        draft.forget()
        onDismiss()
    }
    // Back, the scrim, a drag or a stray key: never mid-save, and never past unsaved changes unasked.
    val leave = {
        when {
            sheetBusy() -> Unit
            unsaved() -> askDiscard = true
            else -> discard()
        }
    }
    // A vetoed drag can be left resting part-way down; keeping the edit puts the sheet back up.
    val keepEditing = {
        askDiscard = false
        coroutines.launch { sheetState.show() }
        Unit
    }
    if (askDiscard) DiscardChangesDialog(onDiscard = discard, onKeepEditing = keepEditing)

    AppModalSheet(
        onDismissRequest = leave,
        sheetState = sheetState,
        // A drag cannot be vetoed reliably (a size change mid-drag hides the sheet regardless), so
        // with unsaved changes or a save running the sheet does not drag at all.
        sheetGesturesEnabled = !sheetBusy() && !unsaved(),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding()) {
            Column(
                modifier = Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column {
                    Text(
                        text = stringResource(
                            when (scope) {
                                BulkEditScope.ALBUM -> Res.string.action_edit_album
                                BulkEditScope.ARTIST -> Res.string.action_edit_artist
                                BulkEditScope.SELECTION -> Res.string.info_edit
                            },
                        ),
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Text(
                        text = pluralStringResource(Res.plurals.count_files, tracks.size, tracks.size),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    // Always here, empty until there is a result: a screen reader speaks what changes in a node it
                    // knows, and need not speak one that first appears together with its words.
                    Box(Modifier.readAsOne().announced()) {
                        result?.let { ResultLine(it, Modifier.padding(top = 12.dp)) }
                    }
                    result?.let { ResultFiles(it, tracks, access) }
                }
                val shownResult = result
                val shownTargets = targets
                when {
                    shownResult != null -> {
                        // Still listed: the result counts only the files that could be edited, and without this
                        // list "Saved 9 of 10" stood under a header of 12 files with the other two unexplained.
                        if (shownTargets?.notEditable?.isNotEmpty() == true) NotEditableList(shownTargets.notEditable)
                    }
                    shownTargets == null || baseline == null -> Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        AppSpinner(Modifier.size(16.dp), strokeWidth = 2.dp)
                        Text(
                            stringResource(Res.string.bulk_reading, readCount, tracks.size),
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                    else -> {
                        if (shownTargets.notEditable.isNotEmpty()) NotEditableList(shownTargets.notEditable)
                        if (editable.isEmpty()) {
                            Text(stringResource(Res.string.bulk_nothing_editable), style = MaterialTheme.typography.bodyMedium)
                        } else {
                            CoverEditRow(
                                choice = form.cover,
                                currentUri = editable.firstNotNullOfOrNull { it.artworkUri },
                                canRemove = shownTargets.editable.any { (_, snapshot) -> snapshot.cover != null },
                                otherPictures = 0,
                                enabled = !busy && !picking,
                                picking = picking,
                                onReplace = {
                                    picking = true
                                    pickCover()
                                },
                                onRemove = { form = form.copy(cover = CoverChoice.Remove) },
                                onKeep = {
                                    forgetPickedCover()
                                    form = form.copy(cover = CoverChoice.Keep)
                                },
                            )
                            BulkFields(
                                scope = scope,
                                form = form,
                                baseline = baseline,
                                count = editable.size,
                                enabled = !busy,
                                onForm = { form = it },
                            )
                        }
                        failure?.let {
                            Text(
                                tagProblemText(it),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.error,
                                modifier = Modifier.announced(),
                            )
                        }
                    }
                }
                Spacer(Modifier.padding(bottom = 8.dp))
            }
            AppDivider()
            val actions = Modifier.padding(horizontal = 20.dp, vertical = 12.dp)
            when {
                result != null -> Button(
                    onClick = {
                        forgetPickedCover()
                        draft.forget()
                        onDismiss()
                    },
                    modifier = actions.fillMaxWidth().heightIn(min = 48.dp),
                    shape = RoundedCornerShape(16.dp.corner()),
                ) { Text(stringResource(Res.string.bulk_done)) }
                // In the fixed footer, not below the fields: Stop must stay in reach without scrolling.
                saving -> SavingProgress(progress, onStop = { saver?.stop() }, modifier = actions)
                else -> {
                    val fieldCount = baseline?.let { form.changedFieldCount(it) } ?: 0
                    val fields = pluralStringResource(Res.plurals.count_fields, fieldCount, fieldCount)
                    val files = pluralStringResource(Res.plurals.count_files, editable.size, editable.size)
                    val numbersValid = baseline?.let { form.edits(it).run { numbersAreValid && yearIsValid } } == true
                    EditorActions(
                        modifier = actions,
                        cancelLabel = stringResource(Res.string.info_cancel),
                        // While the files are read there is no scope to state yet.
                        confirmLabel = if (baseline == null || editable.isEmpty()) {
                            stringResource(Res.string.info_save)
                        } else {
                            stringResource(Res.string.bulk_save, fields, files)
                        },
                        confirmEnabled = fieldCount > 0 && numbersValid && editable.isNotEmpty() && !picking,
                        busy = starting,
                        // As Back does: the button sits beside Save, and a slip must not cost the edits unasked.
                        onCancel = leave,
                        onConfirm = {
                            // starting and the saver's ids are snapshot state, read here at the tap
                            // rather than taken from the last composition: a second tap before the
                            // next frame sees the first one and does not enqueue the save twice.
                            val base = baseline
                            val current = form
                            val to = editable
                            val ready = !starting && !picking && saver?.busy != true && base != null && to.isNotEmpty() &&
                                current.changedFieldCount(base) > 0 &&
                                    current.edits(base).run { numbersAreValid && yearIsValid }
                            if (ready) {
                                focus.clearFocus()
                                keyboard?.hide()
                                failure = null
                                starting = true
                                coroutines.launch {
                                    try {
                                        val cover = when (val choice = current.cover) {
                                            CoverChoice.Keep -> CoverEdit.Keep
                                            CoverChoice.Remove -> CoverEdit.Remove
                                            is CoverChoice.Replace -> readTagCover(choice.reference)
                                                ?.let { CoverEdit.Replace(it, tagCoverMime(choice.reference)) }
                                        }
                                        when {
                                            cover == null -> failure = TagProblem.BAD_IMAGE
                                            saver == null -> failure = TagProblem.FAILED
                                            else -> saver.start(to, current.edits(base, cover))
                                        }
                                    } finally {
                                        starting = false
                                    }
                                }
                            }
                        },
                    )
                }
            }
        }
    }
}

/** The fields in the order the entry point suggests: an album leads with the album, an artist with the artist. */
@Composable
private fun BulkFields(
    scope: BulkEditScope,
    form: BulkTagForm,
    baseline: BulkBaseline,
    count: Int,
    enabled: Boolean,
    onForm: (BulkTagForm) -> Unit,
) {
    val ordered = when (scope) {
        BulkEditScope.ALBUM -> listOf(BulkField.ALBUM, BulkField.ALBUM_ARTIST, BulkField.ARTIST, BulkField.GENRE)
        else -> listOf(BulkField.ARTIST, BulkField.ALBUM, BulkField.ALBUM_ARTIST, BulkField.GENRE)
    }
    for (field in ordered) BulkTextField(field, form, baseline, count, enabled, onForm)
    BulkTextField(BulkField.YEAR, form, baseline, count, enabled, onForm, KeyboardType.Number, ::yearInput)
    BulkTextField(BulkField.TRACK_TOTAL, form, baseline, count, enabled, onForm, KeyboardType.Number, ::numberInput)
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        BulkTextField(
            BulkField.DISC_NUMBER, form, baseline, count, enabled, onForm, KeyboardType.Number, ::numberInput,
            Modifier.weight(1f),
        )
        BulkTextField(
            BulkField.DISC_TOTAL, form, baseline, count, enabled, onForm, KeyboardType.Number, ::numberInput,
            Modifier.weight(1f),
        )
    }
    if (!form.edits(baseline).yearIsValid) {
        Text(
            stringResource(Res.string.tag_problem_bad_year),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
            modifier = Modifier.announced(),
        )
    }
    if (!form.edits(baseline).numbersAreValid) {
        Text(
            tagProblemText(TagProblem.BAD_NUMBER),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
            modifier = Modifier.announced(),
        )
    }
}

/**
 * One field in its three states. The clear control removes the field from every file, a visible,
 * deliberate choice; undo returns it to Keep. Typing into a removed field sets it instead. An
 * emptied box is Keep, so it says what will be kept rather than looking removed. The clear
 * control is offered only when some file holds the field: there is nothing else to remove.
 *
 * The state is a line under the field, not a placeholder: material3 shows a placeholder only once
 * the field is focused, and the clear control does not focus it.
 */
@Composable
private fun BulkTextField(
    field: BulkField,
    form: BulkTagForm,
    baseline: BulkBaseline,
    count: Int,
    enabled: Boolean,
    onForm: (BulkTagForm) -> Unit,
    keyboard: KeyboardType = KeyboardType.Text,
    filter: (String) -> String = { it },
    modifier: Modifier = Modifier,
) {
    val focus = LocalFocusManager.current
    val removed = form.removed(field)
    val shared = baseline.shared[field]
    val text = if (removed) "" else form.text(field, baseline)
    EditorTextField(
        label = stringResource(field.label()),
        value = text,
        onValueChange = { onForm(form.typed(field, filter(it))) },
        enabled = enabled,
        modifier = modifier,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = ImeAction.Next),
        keyboardActions = KeyboardActions(onNext = { focus.moveFocus(FocusDirection.Down) }),
        supportingText = when {
            // By the count itself: a plural's "one" also takes 21 or 10 by some languages' rules.
            removed -> stringResource(if (count == 1) Res.string.bulk_removed_one else Res.string.bulk_removed_all, count)
            text.isNotBlank() -> null
            shared == SharedValue.Different -> stringResource(Res.string.bulk_different)
            else -> baseline.initialText(field).takeIf(String::isNotBlank)?.let { stringResource(Res.string.bulk_kept, bidiWrap(it)) }
        },
        supportingTextColor = if (removed) MaterialTheme.colorScheme.error else Color.Unspecified,
        trailingIcon = when {
            removed -> {
                {
                    IconButton(onClick = { onForm(form.keep(field)) }, enabled = enabled) {
                        Icon(Icons.AutoMirrored.Rounded.Undo, contentDescription = stringResource(Res.string.bulk_keep_field))
                    }
                }
            }
            shared != SharedValue.Same("") -> {
                {
                    IconButton(onClick = { onForm(form.remove(field)) }, enabled = enabled) {
                        Icon(Icons.Rounded.Close, contentDescription = stringResource(Res.string.bulk_remove_field))
                    }
                }
            }
            else -> null
        },
    )
}

private fun BulkField.label(): StringResource = when (this) {
    BulkField.ARTIST -> Res.string.info_artist
    BulkField.ALBUM -> Res.string.info_album
    BulkField.ALBUM_ARTIST -> Res.string.info_album_artist
    BulkField.GENRE -> Res.string.info_genre
    BulkField.YEAR -> Res.string.info_year
    BulkField.TRACK_TOTAL -> Res.string.info_track_total
    BulkField.DISC_NUMBER -> Res.string.info_disc_number
    BulkField.DISC_TOTAL -> Res.string.info_disc_total
}

@Composable
private fun NotEditableList(files: List<Pair<TrackDescriptor, TagProblem>>) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            pluralStringResource(Res.plurals.bulk_not_editable, files.size, files.size),
            style = MaterialTheme.typography.bodyMedium,
        )
        files.take(BULK_LISTED_FILES).forEach { (track, problem) ->
            FileReasonLine(trackLabel(track, track.id.value), tagProblemText(problem))
        }
        MoreFiles(files.size - BULK_LISTED_FILES)
    }
}

@Composable
private fun ResultLine(result: BulkResult, modifier: Modifier) {
    Text(
        stringResource(Res.string.bulk_result, result.savedCount, result.total),
        style = MaterialTheme.typography.bodyLarge,
        modifier = modifier,
    )
}

/** Under [ResultLine]: how many files were not changed, and which. */
@Composable
private fun ResultFiles(result: BulkResult, tracks: List<TrackDescriptor>, access: TagWriteAccess?) {
    val byKey = remember(tracks, access) { tracks.associateBy { access?.keyOf(it) ?: it.id.value } }
    val notChanged = result.notChangedCount
    if (notChanged <= 0) return
    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            pluralStringResource(Res.plurals.bulk_not_changed, notChanged, notChanged),
            style = MaterialTheme.typography.bodyMedium,
        )
        result.notChanged.forEach { entry ->
            FileReasonLine(trackLabel(byKey[entry.key], entry.key), entry.problem?.let { tagProblemText(it) }.orEmpty())
        }
        MoreFiles(notChanged - result.notChanged.size)
    }
}

@Composable
private fun FileReasonLine(name: String, reason: String) {
    Text(
        text = stringResource(Res.string.bulk_file_reason, bidiWrap(name), reason),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun MoreFiles(count: Int) {
    if (count > 0) {
        Text(
            pluralStringResource(Res.plurals.bulk_more_files, count, count),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** "Saved 5 of 12" while this sheet's save runs, with Stop; before it starts, it waits its turn. */
@Composable
private fun SavingProgress(progress: TagWriteProgress?, onStop: () -> Unit, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (progress == null) {
            AppLinearProgress(modifier = Modifier.fillMaxWidth())
            Text(stringResource(Res.string.info_saving), style = MaterialTheme.typography.bodyMedium)
        } else {
            AppLinearProgress(
                progress = { progress.done.toFloat() / progress.total.coerceAtLeast(1) },
                modifier = Modifier.fillMaxWidth(),
            )
            Text(
                stringResource(Res.string.bulk_saving, progress.done, progress.total),
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        OutlinedButton(
            onClick = onStop,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            shape = RoundedCornerShape(16.dp.corner()),
        ) { Text(stringResource(Res.string.bulk_stop)) }
    }
}
