// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_orchestral
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_dance_pop
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_acoustic
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_ballads
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_edm
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_downtempo
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_jazz
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_folk
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_dark
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_beats
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_groove
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_dream
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_soaring
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_piano
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_ambient
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_synth
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_funk
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_disco
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_rock
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_heavy
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_rap
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_trap
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_club
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_latin
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_indie
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_soul
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_bass
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_breaks
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_fast
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_calm
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_classical
import io.github.nikitasud.latentjam.app.generated.resources.sound_mix_cinematic
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldSemanticTitle
import org.jetbrains.compose.resources.stringResource

@Composable
internal fun soundMixLabels(): Map<LibraryWorldSemanticTitle, String> = mapOf(
    LibraryWorldSemanticTitle.SOUND_ORCHESTRAL to stringResource(Res.string.sound_mix_orchestral),
    LibraryWorldSemanticTitle.SOUND_DANCE_POP to stringResource(Res.string.sound_mix_dance_pop),
    LibraryWorldSemanticTitle.SOUND_ACOUSTIC to stringResource(Res.string.sound_mix_acoustic),
    LibraryWorldSemanticTitle.SOUND_BALLADS to stringResource(Res.string.sound_mix_ballads),
    LibraryWorldSemanticTitle.SOUND_EDM to stringResource(Res.string.sound_mix_edm),
    LibraryWorldSemanticTitle.SOUND_DOWNTEMPO to stringResource(Res.string.sound_mix_downtempo),
    LibraryWorldSemanticTitle.SOUND_JAZZ to stringResource(Res.string.sound_mix_jazz),
    LibraryWorldSemanticTitle.SOUND_FOLK to stringResource(Res.string.sound_mix_folk),
    LibraryWorldSemanticTitle.SOUND_DARK to stringResource(Res.string.sound_mix_dark),
    LibraryWorldSemanticTitle.SOUND_BEATS to stringResource(Res.string.sound_mix_beats),
    LibraryWorldSemanticTitle.SOUND_GROOVE to stringResource(Res.string.sound_mix_groove),
    LibraryWorldSemanticTitle.SOUND_DREAM to stringResource(Res.string.sound_mix_dream),
    LibraryWorldSemanticTitle.SOUND_SOARING to stringResource(Res.string.sound_mix_soaring),
    LibraryWorldSemanticTitle.SOUND_PIANO to stringResource(Res.string.sound_mix_piano),
    LibraryWorldSemanticTitle.SOUND_AMBIENT to stringResource(Res.string.sound_mix_ambient),
    LibraryWorldSemanticTitle.SOUND_SYNTH to stringResource(Res.string.sound_mix_synth),
    LibraryWorldSemanticTitle.SOUND_FUNK to stringResource(Res.string.sound_mix_funk),
    LibraryWorldSemanticTitle.SOUND_DISCO to stringResource(Res.string.sound_mix_disco),
    LibraryWorldSemanticTitle.SOUND_ROCK to stringResource(Res.string.sound_mix_rock),
    LibraryWorldSemanticTitle.SOUND_HEAVY to stringResource(Res.string.sound_mix_heavy),
    LibraryWorldSemanticTitle.SOUND_RAP to stringResource(Res.string.sound_mix_rap),
    LibraryWorldSemanticTitle.SOUND_TRAP to stringResource(Res.string.sound_mix_trap),
    LibraryWorldSemanticTitle.SOUND_CLUB to stringResource(Res.string.sound_mix_club),
    LibraryWorldSemanticTitle.SOUND_LATIN to stringResource(Res.string.sound_mix_latin),
    LibraryWorldSemanticTitle.SOUND_INDIE to stringResource(Res.string.sound_mix_indie),
    LibraryWorldSemanticTitle.SOUND_SOUL to stringResource(Res.string.sound_mix_soul),
    LibraryWorldSemanticTitle.SOUND_BASS to stringResource(Res.string.sound_mix_bass),
    LibraryWorldSemanticTitle.SOUND_BREAKS to stringResource(Res.string.sound_mix_breaks),
    LibraryWorldSemanticTitle.SOUND_FAST to stringResource(Res.string.sound_mix_fast),
    LibraryWorldSemanticTitle.SOUND_CALM to stringResource(Res.string.sound_mix_calm),
    LibraryWorldSemanticTitle.SOUND_CLASSICAL to stringResource(Res.string.sound_mix_classical),
    LibraryWorldSemanticTitle.SOUND_CINEMATIC to stringResource(Res.string.sound_mix_cinematic),
)
