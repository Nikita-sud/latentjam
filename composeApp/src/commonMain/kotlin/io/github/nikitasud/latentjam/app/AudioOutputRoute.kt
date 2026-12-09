/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Bluetooth
import androidx.compose.material.icons.rounded.Headphones
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.cd_output_route
import io.github.nikitasud.latentjam.app.generated.resources.equalizer_preamp_off_short
import io.github.nikitasud.latentjam.app.generated.resources.equalizer_preamp_value
import io.github.nikitasud.latentjam.app.generated.resources.output_current
import io.github.nikitasud.latentjam.app.generated.resources.output_bluetooth
import io.github.nikitasud.latentjam.app.generated.resources.output_headphones
import io.github.nikitasud.latentjam.app.generated.resources.output_phone_speaker
import io.github.nikitasud.latentjam.app.generated.resources.output_usb_audio
import io.github.nikitasud.latentjam.playback.EqualizerOutputKind
import io.github.nikitasud.latentjam.playback.EqualizerState
import org.jetbrains.compose.resources.stringResource

/** Where the sound is going right now. */
internal enum class AudioOutputKind { SPEAKER, WIRED, USB, BLUETOOTH, OTHER }

/** [name] is the device's own name when known; named kinds also have a localized fallback. */
internal data class AudioOutputRoute(val kind: AudioOutputKind, val name: String?)

/** The current output, kept current as devices come and go; null where the platform cannot say. */
@Composable
internal expect fun rememberAudioOutputRoute(): AudioOutputRoute?

/** Opens the output chooser, or null where there is none to open. */
@Composable
internal expect fun rememberAudioOutputChooser(): (() -> Unit)?

/**
 * The output as a status in the player's top bar: an icon, the device's name, and the output
 * level when it is lowered, so a listener with sensitive IEMs sees it before pressing Play. Only a
 * long name is shortened; the level always shows. Pass 0 where the level is not applied.
 *
 * A tap opens the output chooser where one exists; otherwise the status simply states the fact.
 */
@Composable
internal fun AudioOutputStatus(
    route: AudioOutputRoute,
    onOpen: (() -> Unit)?,
    preampMillibels: Int = 0,
    /** The output has a lowered level that this track does not get (iOS Music library items): say so. */
    levelNotApplied: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val haptics = LocalHapticFeedback.current
    val showsLevel = preampMillibels < 0 || levelNotApplied
    val name = route.name ?: stringResource(
        when (route.kind) {
            AudioOutputKind.SPEAKER -> Res.string.output_phone_speaker
            AudioOutputKind.WIRED -> Res.string.output_headphones
            AudioOutputKind.USB -> Res.string.output_usb_audio
            AudioOutputKind.BLUETOOTH -> Res.string.output_bluetooth
            // An unnamed output is worth a status only when it carries a level.
            AudioOutputKind.OTHER -> if (showsLevel) Res.string.output_current else return
        },
    )
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val level = when {
        levelNotApplied -> stringResource(Res.string.equalizer_preamp_off_short)
        preampMillibels < 0 -> stringResource(
            Res.string.equalizer_preamp_value,
            bidiSignedNumber(formatEqualizerDb(preampMillibels.toFloat()), rtl),
        )
        else -> null
    }
    val label = if (level != null) "$name · $level" else name
    val description = if (onOpen != null) stringResource(Res.string.cd_output_route, label) else label
    Row(
        modifier = modifier
            .height(32.dp)
            .clip(RoundedCornerShape(16.dp.corner()))
            .then(
                if (onOpen != null) {
                    Modifier.clickable(role = Role.Button) {
                        haptics.play(PlayerHaptic.TAP)
                        onOpen()
                    }
                } else {
                    Modifier
                },
            )
            .semantics { contentDescription = description }
            .padding(start = 8.dp, end = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = when (route.kind) {
                AudioOutputKind.SPEAKER -> Icons.AutoMirrored.Rounded.VolumeUp
                AudioOutputKind.WIRED, AudioOutputKind.USB -> Icons.Rounded.Headphones
                AudioOutputKind.BLUETOOTH -> Icons.Rounded.Bluetooth
                AudioOutputKind.OTHER -> Icons.AutoMirrored.Rounded.VolumeUp
            },
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = name,
            style = MaterialTheme.typography.labelMedium.metadata(),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false).widthIn(max = 150.dp),
        )
        if (level != null) {
            // Its own text, so in a right-to-left row the dot stays between the name and a left-to-right "−18 dB".
            Text(
                text = "·",
                style = MaterialTheme.typography.labelMedium.metadata(),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = level,
                style = MaterialTheme.typography.labelMedium.metadata(),
                color = if (levelNotApplied) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
            )
        }
    }
}

/** The level's route kind as a label kind. */
internal fun EqualizerOutputKind.toAudioOutputKind(): AudioOutputKind = when (this) {
    EqualizerOutputKind.SPEAKER -> AudioOutputKind.SPEAKER
    EqualizerOutputKind.WIRED -> AudioOutputKind.WIRED
    EqualizerOutputKind.USB -> AudioOutputKind.USB
    EqualizerOutputKind.BLUETOOTH -> AudioOutputKind.BLUETOOTH
    EqualizerOutputKind.OTHER -> AudioOutputKind.OTHER
}

/**
 * Reconciles the platform UI route with the equalizer's active route so device icon, name and output level never
 * disagree (including when the platform query is null before session activation or generic on Android < 13).
 */
internal fun reconcileOutputRoute(
    systemRoute: AudioOutputRoute?,
    equalizerState: EqualizerState,
): AudioOutputRoute? {
    val eqKind = equalizerState.outputRouteKind?.toAudioOutputKind()
    if (eqKind != null && (eqKind != AudioOutputKind.OTHER || equalizerState.outputRouteName != null)) {
        return AudioOutputRoute(eqKind, equalizerState.outputRouteName)
    }
    return systemRoute
}
