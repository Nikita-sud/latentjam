/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.nikitasud.latentjam.app.generated.resources.*
import io.github.nikitasud.latentjam.playback.EqualizerBand
import io.github.nikitasud.latentjam.playback.EqualizerController
import io.github.nikitasud.latentjam.playback.EqualizerFrequencyResponse
import io.github.nikitasud.latentjam.playback.EqualizerOutputKind
import io.github.nikitasud.latentjam.playback.EqualizerPreset
import io.github.nikitasud.latentjam.playback.EqualizerPresetKind
import io.github.nikitasud.latentjam.playback.EqualizerProcessingState
import io.github.nikitasud.latentjam.playback.EqualizerState
import io.github.nikitasud.latentjam.playback.MAX_CROSSFADE_SECONDS
import io.github.nikitasud.latentjam.playback.frequencyResponse
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun EqualizerSettings(equalizer: EqualizerController, settings: AppSettings) {
    LaunchedEffect(equalizer) { equalizer.refreshRoute() }
    PlatformForegroundEffect(onReturn = equalizer::refreshRoute)
    val state by equalizer.state.collectAsState()
    // The meter behind this flow is polled ten times a second while it is collected: not with the app off screen.
    val processing by remember(equalizer) { equalizer.processing }.collectAsStateWithLifecycle(EqualizerProcessingState())
    val response = remember(state, processing.sampleRateHz) {
        state.frequencyResponse(processing.sampleRateHz ?: 48000)
    }
    val scope = rememberCoroutineScope()
    val normalize by settings.normalizeVolume.collectAsState()
    val normalization by AppGraph.normalizationStatus.collectAsState()
    val crossfade by settings.crossfadeSeconds.collectAsState()
    val adaptiveCrossfade by settings.adaptiveCrossfade.collectAsState()
    val savedPresets by settings.customEqualizerPresets.collectAsState()
    var lastPresetName by rememberSaveable { mutableStateOf<String?>(null) }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item {
            Surface(
                shape = RoundedCornerShape(24.dp.corner()),
                color = if (state.enabled) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainer,
            ) {
                Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        Modifier.fillMaxWidth().toggleable(
                            value = state.enabled, enabled = state.available, role = Role.Switch,
                            onValueChange = { scope.launch { equalizer.setEnabled(it) } },
                        ), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(Res.string.settings_equalizer), style = MaterialTheme.typography.titleLarge)
                            Text(
                                if (!state.enabled) stringResource(Res.string.state_off)
                                else state.presets.find { it.index == state.activePreset }?.let { equalizerPresetLabel(it) }
                                    ?: savedPresets.getOrNull(CustomEqualizerPresets.playing(savedPresets, state, lastPresetName))?.name
                                    ?: stringResource(Res.string.equalizer_custom),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                        AppSwitch(checked = state.enabled, onCheckedChange = null, enabled = state.available)
                    }
                    Text(
                        stringResource(
                            when {
                                state.available -> Res.string.equalizer_hint
                                // iOS Music library songs: the track, not the output, bypasses the app's audio.
                                state.preampBypassedForSomeTracks -> Res.string.equalizer_not_applied_library
                                else -> Res.string.equalizer_unavailable_body
                            },
                        ),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
        // Shown even where this track bypasses the app's audio (iOS Music library): the level stays settable for
        // the tracks it does apply to, and the card says it is not applied now.
        if (state.preampSupported) {
            item {
                ToneCard {
                    PreampControlSection(equalizer = equalizer)
                }
            }
        }
        if (state.available) {
            item {
                ToneCard {
                    EqualizerPresetChooser(state, equalizer, settings, lastPresetName, { lastPresetName = it }) { equalizerPresetLabel(it) }
                    response?.let { curve ->
                        // The rate goes to a line of its own where the two do not fit beside each other.
                        FlowRow(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
                            Text(stringResource(Res.string.equalizer_response), style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(end = 12.dp))
                            val rate = kilohertzLabel(curve.sampleRateHz.toFloat())
                            Text(
                                if (processing.sampleRateHz == null) stringResource(Res.string.equalizer_response_preview, rate) else "$rate kHz",
                                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        BandCurve(curve, state.enabled)
                        Text(
                            stringResource(Res.string.equalizer_response_headroom, formatReductionDb(curve.headroomDb)),
                            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    EqualizerBands(
                        state = state,
                        // Keep the saved curve, but do not offer a control the current
                        // stream cannot render. It becomes editable again at a higher rate.
                        renders = { band -> processing.sampleRateHz?.let { band.centreFrequencyHz < it * 0.45 } ?: true },
                        onChange = { band, level -> scope.launch { equalizer.setBandLevel(band.index, level) } },
                    )
                    Text(stringResource(Res.string.equalizer_bands_hint), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (state.bassBoostSupported) item {
                val bassLabel = stringResource(Res.string.equalizer_bass_boost)
                ToneCard {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(bassLabel, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                        Text(stringResource(Res.string.equalizer_bass_value, state.bassBoostStrength / 10), style = MaterialTheme.typography.labelLarge)
                    }
                    AppSlider(
                        value = state.bassBoostStrength.toFloat(),
                        onValueChange = { scope.launch { equalizer.setBassBoost(it.roundToInt()) } },
                        valueRange = 0f..1000f, enabled = state.enabled,
                        modifier = Modifier.semantics { contentDescription = bassLabel },
                    )
                }
            }
        }
        if (state.available && processing.limiterReductionDb != null) item {
            ToneCard {
                val reduction = if (state.enabled) processing.limiterReductionDb ?: 0f else 0f
                Text(
                    stringResource(Res.string.equalizer_peak_reduction, formatReductionDb(reduction)),
                    style = MaterialTheme.typography.titleSmall,
                )
                AppLinearProgress(progress = { (reduction / 12f).coerceIn(0f, 1f) }, modifier = Modifier.fillMaxWidth())
                Text(stringResource(Res.string.equalizer_peak_hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (playbackGainControlsAvailable) {
            item {
                ToneCard {
                    Row(
                        Modifier.fillMaxWidth().toggleable(normalize, role = Role.Switch, onValueChange = settings::setNormalizeVolume),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(stringResource(Res.string.settings_normalize_volume), style = MaterialTheme.typography.titleMedium)
                            Text(stringResource(Res.string.settings_normalize_volume_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        AppSwitch(checked = normalize, onCheckedChange = null)
                    }
                    if (normalize) {
                        val message = when (normalization.phase) {
                            NormalizationPhase.OFF, NormalizationPhase.WAITING -> stringResource(Res.string.normalization_waiting)
                            NormalizationPhase.MEASURING -> stringResource(Res.string.normalization_measuring)
                            NormalizationPhase.UNAVAILABLE -> stringResource(Res.string.normalization_unavailable)
                            NormalizationPhase.READY -> if (normalization.reductionDb < 0.05f) stringResource(Res.string.normalization_unchanged)
                                else stringResource(Res.string.normalization_reduced, formatReductionDb(normalization.reductionDb))
                        }
                        if (normalization.phase == NormalizationPhase.MEASURING) AppLinearProgress(Modifier.fillMaxWidth())
                        Text(message, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
                    }
                }
            }
            if (boundaryFadeControlsAvailable) item {
                ToneCard {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(Res.string.settings_crossfade), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                        Text(if (crossfade == 0) stringResource(Res.string.state_off) else stringResource(Res.string.settings_crossfade_value, crossfade))
                    }
                    Text(stringResource(Res.string.settings_crossfade_subtitle), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    AppSlider(
                        value = crossfade.toFloat(), onValueChange = { settings.setCrossfadeSeconds(it.roundToInt()) },
                        valueRange = 0f..MAX_CROSSFADE_SECONDS.toFloat(), steps = MAX_CROSSFADE_SECONDS - 1,
                        // Named and valued in words: it read "slider, 42 percent".
                        modifier = Modifier.named(
                            stringResource(Res.string.settings_crossfade),
                            if (crossfade == 0) stringResource(Res.string.state_off) else stringResource(Res.string.settings_crossfade_value, crossfade),
                        ),
                    )
                    // The slider becomes the longest blend; SMART shortens it across a change. With the
                    // slider at 0 there is nothing to shorten, so the switch waits for it.
                    Row(
                        Modifier.fillMaxWidth().toggleable(
                            value = adaptiveCrossfade,
                            enabled = crossfade > 0,
                            role = Role.Switch,
                            onValueChange = settings::setAdaptiveCrossfade,
                        ),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f).padding(end = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(stringResource(Res.string.settings_adaptive_crossfade), style = MaterialTheme.typography.titleSmall)
                            Text(
                                stringResource(Res.string.settings_adaptive_crossfade_subtitle),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        AppSwitch(checked = adaptiveCrossfade, onCheckedChange = null, enabled = crossfade > 0)
                    }
                }
            }
        }
    }
}

/**
 * The output level of the output in use, shared by the Sound page and the Android output chooser:
 * a 0.5 dB-stepped slider and ±0.5 dB buttons. Attenuation only (−30…0 dB), for sensitive IEMs.
 */
@Composable
internal fun PreampControlSection(
    equalizer: EqualizerController,
    modifier: Modifier = Modifier,
    /** In the output chooser: the device list above already names the output, and the page explains the rest. */
    compact: Boolean = false,
) {
    val state by equalizer.state.collectAsState()
    if (!state.preampSupported) return
    val scope = rememberCoroutineScope()
    val preampLabel = stringResource(Res.string.equalizer_preamp)
    val routeName = equalizerOutputLabel(state)
    val minMb = state.minPreampMillibels
    val maxMb = state.maxPreampMillibels
    val currentMb = state.preampMillibels.coerceIn(minMb, maxMb)
    // Every edit names the output it was made for: one that lands after the output changed is dropped.
    val routeKey = state.outputRouteKey
    var sliderMb by remember(routeKey) { mutableIntStateOf(currentMb) }
    var dragging by remember(routeKey) { mutableStateOf(false) }
    LaunchedEffect(currentMb, dragging) {
        if (!dragging) sliderMb = currentMb
    }
    LaunchedEffect(routeKey, equalizer) {
        snapshotFlow { sliderMb }.drop(1).collect { target ->
            equalizer.setPreamp(target, routeKey)
        }
    }
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val displayedMb = if (dragging) sliderMb else currentMb
    val valueText = stringResource(
        Res.string.equalizer_preamp_value,
        bidiSignedNumber(formatEqualizerDb(displayedMb.toFloat()), rtl),
    )
    val quieterDescription = stringResource(Res.string.equalizer_preamp_quieter)
    val louderDescription = stringResource(Res.string.equalizer_preamp_louder)

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            // No one-tap reset: for sensitive ears, the way back to 0 dB is a deliberate drag.
            Text(preampLabel, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            Text(valueText, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium)
        }
        if (routeName != null && !compact) {
            Text(
                text = stringResource(Res.string.equalizer_preamp_route, routeName),
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        // Said up front where some tracks bypass the level, in red while one plays.
        if (!state.available || state.preampBypassedForSomeTracks) {
            Text(
                text = stringResource(Res.string.equalizer_preamp_not_applied),
                style = MaterialTheme.typography.bodyMedium,
                color = if (!state.available) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (!compact) {
            Text(
                text = stringResource(Res.string.equalizer_preamp_subtitle),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        // A new output recreates the controls: a drag under way for the old one ends instead of carrying on.
        key(routeKey) { Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedButton(
                onClick = {
                    val next = (sliderMb - 50).coerceAtLeast(minMb)
                    sliderMb = next
                    scope.launch { equalizer.setPreamp(next, routeKey) }
                },
                enabled = displayedMb > minMb,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 0.dp),
                modifier = Modifier.minimumInteractiveComponentSize().height(32.dp)
                    .semantics { contentDescription = quieterDescription },
            ) {
                Text(
                    formatEqualizerDb(-50f),
                    style = MaterialTheme.typography.labelMedium.copy(textDirection = TextDirection.Ltr),
                    modifier = Modifier.clearAndSetSemantics {},
                )
            }
            AppSlider(
                value = sliderMb.toFloat(),
                onValueChange = { raw ->
                    // A tap far to the right is one event: it raises by at most 3 dB. A drag advances synchronously
                    // per pointer step without waiting on StateFlow recomposition, and snapshotFlow coalesces writes.
                    dragging = true
                    sliderMb = ((raw / 50f).roundToInt() * 50).coerceIn(minMb, maxMb)
                        .coerceAtMost(sliderMb + MAX_RAISE_PER_EDIT_MB)
                },
                onValueChangeFinished = {
                    dragging = false
                    scope.launch { equalizer.setPreamp(sliderMb, routeKey) }
                },
                valueRange = minMb.toFloat()..maxMb.toFloat(),
                modifier = Modifier.weight(1f).named(preampLabel, valueText),
            )
            OutlinedButton(
                onClick = {
                    val next = (sliderMb + 50).coerceAtMost(maxMb)
                    sliderMb = next
                    scope.launch { equalizer.setPreamp(next, routeKey) }
                },
                enabled = displayedMb < maxMb,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 0.dp),
                modifier = Modifier.minimumInteractiveComponentSize().height(32.dp)
                    .semantics { contentDescription = louderDescription },
            ) {
                Text(
                    formatEqualizerDb(50f),
                    style = MaterialTheme.typography.labelMedium.copy(textDirection = TextDirection.Ltr),
                    modifier = Modifier.clearAndSetSemantics {},
                )
            }
        } }
    }
}

/** The most one slider event may raise the output level, in millibels. */
private const val MAX_RAISE_PER_EDIT_MB = 300

@Composable
private fun equalizerOutputLabel(state: EqualizerState): String? {
    state.outputRouteName?.takeIf { it.isNotBlank() }?.let { return it }
    return when (state.outputRouteKind) {
        EqualizerOutputKind.SPEAKER -> stringResource(Res.string.output_phone_speaker)
        EqualizerOutputKind.WIRED -> stringResource(Res.string.output_headphones)
        EqualizerOutputKind.USB -> stringResource(Res.string.output_usb_audio)
        EqualizerOutputKind.BLUETOOTH -> stringResource(Res.string.output_bluetooth)
        EqualizerOutputKind.OTHER, null -> null
    }
}

@Composable
private fun ToneCard(content: @Composable ColumnScope.() -> Unit) {
    Surface(shape = RoundedCornerShape(24.dp.corner()), color = MaterialTheme.colorScheme.surfaceContainerLow) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}

private const val SCALE_GLIDE_MS = 250
private const val MIN_SCALE_DB = 12f
private const val SCALE_STEP_DB = 6f
private const val FLAT_DB = 0.05f

/**
 * The band sliders, lowest frequency first from the left in every language, as frequency axes run ([TimeDirection]) and
 * as [BandCurve] above them does. A band the stream cannot render ([renders]) is shown but not offered.
 */
@Composable
internal fun EqualizerBands(state: EqualizerState, renders: (EqualizerBand) -> Boolean, onChange: (EqualizerBand, Int) -> Unit) {
    TimeDirection {
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).height(200.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
        ) {
            state.bands.forEach { band ->
                EqualizerBandSlider(
                    label = if (band.centreFrequencyHz >= 1000) "${band.centreFrequencyHz / 1000}k" else "${band.centreFrequencyHz}",
                    description = "${band.centreFrequencyHz} Hz",
                    value = band.levelMillibels.toFloat(),
                    range = state.minLevelMillibels.toFloat()..state.maxLevelMillibels.toFloat(),
                    enabled = state.enabled && renders(band),
                    onChange = { onChange(band, it.roundToInt()) },
                )
            }
        }
    }
}

/** The actual linear filter response on a logarithmic frequency axis, low to high from the left in every language. */
@Composable
internal fun BandCurve(response: EqualizerFrequencyResponse, enabled: Boolean) {
    val accent = MaterialTheme.colorScheme.primary.copy(alpha = if (enabled) 1f else 0.3f)
    val grid = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.15f)
    val labelColor = MaterialTheme.colorScheme.onSurfaceVariant
    val peak = response.points.maxOf { abs(it.gainDb) }
    // The scale steps (12, 18, 24 dB) as the curve grows, and then stays: it never shrinks under the finger that is
    // moving a slider back. A flat curve (Reset, or the page opened again) starts it over. The labels name the new
    // step at once, and the curve glides to it, so that crossing a step does not make the whole graph jump (#48).
    var held by remember { mutableFloatStateOf(MIN_SCALE_DB) }
    val scaleTarget = if (peak < FLAT_DB) MIN_SCALE_DB else maxOf(held, ceil(peak / SCALE_STEP_DB) * SCALE_STEP_DB)
    SideEffect { held = scaleTarget }
    val scale by animateFloatAsState(scaleTarget, tween(SCALE_GLIDE_MS), label = "equalizer scale")
    val description = stringResource(Res.string.equalizer_response)
    // "+12" in one line at the largest text sizes too.
    val scaleWidth = with(LocalDensity.current) { maxOf(40.dp, MaterialTheme.typography.labelSmall.fontSize.toDp() * 2.1f) }
    TimeDirection {
        Row(Modifier.fillMaxWidth().height(144.dp)) {
            Column(Modifier.width(scaleWidth).fillMaxHeight(), verticalArrangement = Arrangement.SpaceBetween) {
                val scaleStyle = MaterialTheme.typography.labelSmall.copy(textDirection = TextDirection.Ltr)
                Text("+${scaleTarget.roundToInt()}", style = scaleStyle, color = labelColor)
                Text(stringResource(Res.string.equalizer_preamp_value, "0"), style = scaleStyle, color = labelColor)
                Text("−${scaleTarget.roundToInt()}", style = scaleStyle, color = labelColor)
            }
            Canvas(Modifier.weight(1f).fillMaxHeight().padding(vertical = 6.dp).semantics { contentDescription = description }) {
                for (fraction in listOf(0f, 0.5f, 1f)) {
                    drawLine(grid, Offset(0f, size.height * fraction), Offset(size.width, size.height * fraction))
                }
                val path = Path()
                response.points.forEachIndexed { index, point ->
                    val x = size.width * index / response.points.lastIndex
                    // While the scale is still gliding to a larger step, the peak stays on the graph's edge.
                    val y = (size.height * (0.5f - point.gainDb / (2 * scale))).coerceIn(0f, size.height)
                    if (index == 0) path.moveTo(x, y) else path.lineTo(x, y)
                }
                val fill = Path().apply {
                    addPath(path)
                    lineTo(size.width, size.height / 2)
                    lineTo(0f, size.height / 2)
                    close()
                }
                drawPath(fill, Brush.verticalGradient(listOf(accent.copy(alpha = 0.12f), accent.copy(alpha = 0.02f))))
                drawPath(path, accent, style = Stroke(2.dp.toPx()))
            }
        }
        Row(Modifier.fillMaxWidth().padding(start = scaleWidth), horizontalArrangement = Arrangement.SpaceBetween) {
            Text("${response.points.first().frequencyHz.roundToInt()} Hz", style = MaterialTheme.typography.labelSmall, color = labelColor)
            Text("${kilohertzLabel(response.points.last().frequencyHz.roundToInt().toFloat())} kHz", style = MaterialTheme.typography.labelSmall, color = labelColor)
        }
    }
}

/**
 * The numbers of this page as the language writes them: [currentDecimalSeparator], the rule every size label of
 * the app follows ("44,1 kHz" where a comma is the decimal sign), and a minus sign for a negative value, as the
 * curve's scale has. They were written with a full stop and a hyphen in every language.
 */
private fun localNumber(text: String, separator: Char): String = text.replace('.', separator).replace('-', '−')

internal fun formatReductionDb(value: Float, separator: Char = currentDecimalSeparator()): String =
    localNumber(((value * 10).roundToInt() / 10f).toString(), separator)

/** Hertz as kilohertz with no trailing ".0": 44100 is "44.1", 48000 is "48". */
internal fun kilohertzLabel(hertz: Float, separator: Char = currentDecimalSeparator()): String =
    localNumber((hertz / 1000f).toString().removeSuffix(".0"), separator)

@Composable
private fun EqualizerBandSlider(label: String, description: String, value: Float, range: ClosedFloatingPointRange<Float>, enabled: Boolean, onChange: (Float) -> Unit) {
    var display by remember { mutableFloatStateOf(value) }
    var dragging by remember { mutableStateOf(false) }
    val currentChange by rememberUpdatedState(onChange)
    val currentValue by rememberUpdatedState(value)
    // The gesture is dropped without a word when its band is switched off or gets another range under the finger.
    LaunchedEffect(enabled, range) { dragging = false }
    LaunchedEffect(value, dragging) { if (!dragging) display = value }
    val accent = MaterialTheme.colorScheme.primary.copy(alpha = if (enabled) 1f else 0.3f)
    val track = MaterialTheme.colorScheme.surfaceVariant
    val valueText = formatEqualizerDb(display)
    // Room for "−10,5" at the largest text sizes too: it has no place to break and lost its last figure.
    val width = with(LocalDensity.current) { maxOf(52.dp, MaterialTheme.typography.labelSmall.fontSize.toDp() * 2.9f) }
    Column(
        Modifier.width(width).fillMaxHeight().semantics(mergeDescendants = true) {
            contentDescription = description
            stateDescription = valueText
            progressBarRangeInfo = ProgressBarRangeInfo(display, range)
            if (!enabled) disabled() else setProgress { currentChange(it.coerceIn(range.start, range.endInclusive)); true }
        }.movedByArrows(vertical = true, enabled = enabled, range = range, value = { currentValue }, onValue = { currentChange(it) }),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            valueText,
            style = MaterialTheme.typography.labelSmall.copy(textDirection = TextDirection.Ltr),
            fontWeight = FontWeight.Medium,
            maxLines = 1,
        )
        Canvas(
            Modifier.weight(1f).fillMaxWidth().padding(vertical = 12.dp)
                .pointerInput(enabled, range) {
                    if (enabled) detectTapGestures { point ->
                        val raw = range.endInclusive - point.y / size.height * (range.endInclusive - range.start)
                        currentChange(((raw / 50).roundToInt() * 50f).coerceIn(range.start, range.endInclusive))
                    }
                }
                .pointerInput(enabled, range) {
                    if (enabled) detectVerticalDragGestures(
                        onDragStart = { dragging = true; display = currentValue },
                        onDragEnd = { dragging = false },
                        onDragCancel = { dragging = false },
                    ) { change, amount ->
                        change.consume()
                        display = (display - amount / size.height * (range.endInclusive - range.start)).coerceIn(range.start, range.endInclusive)
                        currentChange((display / 50).roundToInt() * 50f)
                    }
                },
        ) {
            val x = size.width / 2
            val y = size.height * (1 - (display - range.start) / (range.endInclusive - range.start))
            val mid = size.height * range.endInclusive / (range.endInclusive - range.start)
            drawRoundRect(track, Offset(x - 3.dp.toPx(), 0f), Size(6.dp.toPx(), size.height), CornerRadius(3.dp.toPx()))
            drawLine(accent, Offset(x, mid), Offset(x, y), 6.dp.toPx())
            drawLine(accent.copy(alpha = 0.5f), Offset(x - 9.dp.toPx(), mid), Offset(x + 9.dp.toPx(), mid), 1.dp.toPx())
            drawCircle(accent, 9.dp.toPx(), Offset(x, y))
        }
        Text(label, style = MaterialTheme.typography.labelMedium)
    }
}

internal fun formatEqualizerDb(value: Float, separator: Char = currentDecimalSeparator()): String {
    val half = (value / 50).roundToInt()
    val text = if (half % 2 == 0) (half / 2).toString() else (half / 2f).toString()
    return (if (half > 0) "+" else "") + localNumber(text, separator)
}

/**
 * Isolates a signed number as left-to-right (UAX #9 LRI…PDI) when interpolated into an RTL string such as
 * `"%1$s ديسيبل"` or `"%1$s דציבל"`, so `"−18"` never reorders into `"18−"`.
 */
internal fun bidiSignedNumber(number: String, rtl: Boolean): String =
    if (rtl && (number.startsWith('−') || number.startsWith('+') || number.startsWith('-'))) "\u2066$number\u2069" else number

@Composable
private fun equalizerPresetLabel(preset: EqualizerPreset): String = when (preset.kind) {
    EqualizerPresetKind.FLAT -> stringResource(Res.string.equalizer_preset_flat)
    EqualizerPresetKind.BASS -> stringResource(Res.string.equalizer_preset_bass)
    EqualizerPresetKind.TREBLE -> stringResource(Res.string.equalizer_preset_treble)
    EqualizerPresetKind.VOCAL -> stringResource(Res.string.equalizer_preset_vocal)
    EqualizerPresetKind.ELECTRONIC -> stringResource(Res.string.equalizer_preset_electronic)
    null -> preset.name
}
