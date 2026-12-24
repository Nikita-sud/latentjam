/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.graphics.Shape
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetState
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.ui.graphics.graphicsLayer
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.action_close
import io.github.nikitasud.latentjam.app.generated.resources.cd_sheet_handle
import org.jetbrains.compose.resources.stringResource
import kotlin.math.abs
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.runtime.remember
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties

/**
 * Sheets, dialogs and snackbars share the player's language: the queue sheet's colour, its 24 dp
 * corner and its handle. Stock Material gave each of them its own radius (28, 28, 4) and the
 * sheets a lighter container than the player's, so every overlay looked borrowed.
 */
internal val OverlayShape: Shape
    @Composable @ReadOnlyComposable get() = RoundedCornerShape(24.dp.corner())
private val SheetShape: Shape
    @Composable @ReadOnlyComposable get() = RoundedCornerShape(topStart = 24.dp.corner(), topEnd = 24.dp.corner())

/**
 * The queue sheet's handle: 32 x 4 on an 18 dp strip. Material makes a button of it that opens the sheet fully or
 * closes it, and takes the button's name from here.
 */
@Composable
internal fun SheetHandle() {
    Box(
        modifier = Modifier.named(stringResource(Res.string.cd_sheet_handle)).fillMaxWidth().padding(top = 8.dp, bottom = 6.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(width = 32.dp, height = 4.dp)
                .background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f), RoundedCornerShape(2.dp)),
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AppModalSheet(
    onDismissRequest: () -> Unit,
    modifier: Modifier = Modifier,
    sheetState: SheetState = rememberModalBottomSheetState(),
    sheetGesturesEnabled: Boolean = true,
    contentWindowInsets: @Composable () -> WindowInsets = { BottomSheetDefaults.windowInsets },
    content: @Composable ColumnScope.() -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismissRequest,
        modifier = modifier.navigationBarFade(MaterialTheme.colorScheme.surfaceContainerHigh),
        sheetState = sheetState,
        sheetGesturesEnabled = sheetGesturesEnabled,
        shape = SheetShape,
        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 0.dp,
        dragHandle = { SheetHandle() },
        contentWindowInsets = contentWindowInsets,
    ) {
        // A sheet keeps its own content above the bar, whatever page opened it.
        CompositionLocalProvider(LocalScrollEndInset provides 0.dp) { content() }
    }
}

@Composable
internal fun AppAlertDialog(
    onDismissRequest: () -> Unit,
    confirmButton: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    dismissButton: (@Composable () -> Unit)? = null,
    icon: (@Composable () -> Unit)? = null,
    title: (@Composable () -> Unit)? = null,
    text: (@Composable () -> Unit)? = null,
    properties: DialogProperties = DialogProperties(),
) {
    AlertDialog(
        onDismissRequest = onDismissRequest,
        confirmButton = confirmButton,
        modifier = modifier,
        dismissButton = dismissButton,
        icon = icon,
        title = title,
        text = text,
        shape = OverlayShape,
        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        textContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        tonalElevation = 0.dp,
        properties = properties,
    )
}

/**
 * The words of a confirmation. A dialog gives its text the height that is left and cuts the rest without a sign, so
 * in a low window with large text the end of a warning was missing. Only for plain text: a dialog whose text is a
 * list scrolls that list itself, and a lazy one inside this would be measured without an end.
 */
@Composable
internal fun DialogText(text: String) {
    Text(text, Modifier.verticalScroll(rememberScrollState()))
}

/**
 * Undo and notices: a dark card with the mini player's corner, instead of Material's light
 * rectangle that flashed against the dark library right above the player. A sideways swipe puts
 * it away; that counts as a dismissal (as its close button or the timeout would), never as Undo.
 */
@Composable
internal fun AppSnackbarHost(hostState: SnackbarHostState, modifier: Modifier = Modifier) {
    SnackbarHost(hostState, modifier) { data ->
        // Plain remember, not the saveable state: each snackbar the host shows starts settled.
        val threshold = SwipeToDismissBoxDefaults.positionalThreshold
        val swipe = remember { SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, threshold) }
        // The margin sits outside the swipe area: around the data overload's card (which pads
        // itself) it would catch taps and drags meant for the rows underneath.
        SwipeToDismissBox(
            state = swipe,
            backgroundContent = {},
            modifier = Modifier.padding(12.dp),
            onDismiss = { data.dismiss() },
        ) {
            val actionLabel = data.visuals.actionLabel
            Snackbar(
                // On a wide screen the card is narrower than the window, so it fades as it goes
                // rather than stopping half way out.
                modifier = Modifier.graphicsLayer {
                    val offset = runCatching { swipe.requireOffset() }.getOrDefault(0f)
                    alpha = if (size.width > 0f) (1f - abs(offset) / size.width).coerceIn(0f, 1f) else 1f
                },
                action = actionLabel?.let { label ->
                    {
                        TextButton(
                            onClick = { data.performAction() },
                            colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
                        ) { Text(label) }
                    }
                },
                dismissAction = if (data.visuals.withDismissAction) {
                    {
                        IconButton(onClick = { data.dismiss() }) {
                            Icon(Icons.Rounded.Close, contentDescription = stringResource(Res.string.action_close))
                        }
                    }
                } else {
                    null
                },
                shape = OverlayShape,
                containerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                contentColor = MaterialTheme.colorScheme.onSurface,
                actionContentColor = MaterialTheme.colorScheme.onSurface,
                dismissActionContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            ) { Text(data.visuals.message) }
        }
    }
}

/**
 * Where this element passes under the navigation bar, its content fades into [colour]. A sheet
 * opened half way leaves its lower rows under the bar; with no system scrim there (the app turns it
 * off), three buttons sat right on their text. Behind three buttons the rows show through murkily
 * and the buttons sit on [colour]; the gesture pill needs no protection, so nothing is drawn.
 */
@Composable
internal fun Modifier.navigationBarFade(colour: Color): Modifier {
    val density = LocalDensity.current
    val bar = WindowInsets.navigationBars.getBottom(density).toFloat()
    if (bar < with(density) { THREE_BUTTON_BAR_MIN.toPx() }) return this
    var top by remember { mutableFloatStateOf(0f) }
    var windowHeight by remember { mutableFloatStateOf(0f) }
    return onGloballyPositioned {
        top = it.positionInRoot().y
        windowHeight = it.findRootCoordinates().size.height.toFloat()
    }.drawWithContent {
        drawContent()
        val barTop = windowHeight - bar - top
        if (windowHeight <= 0f || barTop >= size.height) return@drawWithContent
        drawRect(
            Brush.verticalGradient(
                0f to colour.copy(alpha = 0.4f),
                1f to colour,
                startY = barTop,
                endY = barTop + bar,
            ),
            topLeft = Offset(0f, barTop),
            size = Size(size.width, bar),
        )
    }
}

/**
 * Room a page that runs on under the navigation bar leaves after its last item, so that item can
 * still be scrolled clear of the bar. Zero where the page already stops above the bar.
 */
internal val LocalScrollEndInset = staticCompositionLocalOf { 0.dp }

/** A navigation bar this tall holds three buttons; the gesture pill's is about 24 dp. */
internal val THREE_BUTTON_BAR_MIN = 32.dp
