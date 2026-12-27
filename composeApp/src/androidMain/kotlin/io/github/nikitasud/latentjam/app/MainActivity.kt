/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.drawable.ColorDrawable
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.core.app.ActivityCompat
import androidx.core.view.WindowCompat
import androidx.lifecycle.DEFAULT_ARGS_KEY
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.CreationExtras
import androidx.lifecycle.viewmodel.MutableCreationExtras
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.rememberUpdatedState
import androidx.activity.compose.rememberLauncherForActivityResult
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.permission_audio_rationale
import io.github.nikitasud.latentjam.app.generated.resources.permission_audio_settings_rationale
import io.github.nikitasud.latentjam.app.generated.resources.permission_continue
import io.github.nikitasud.latentjam.app.generated.resources.permission_grant
import io.github.nikitasud.latentjam.app.generated.resources.permission_not_now
import io.github.nikitasud.latentjam.app.generated.resources.permission_notifications_rationale
import io.github.nikitasud.latentjam.app.generated.resources.permission_notifications_title
import io.github.nikitasud.latentjam.app.generated.resources.permission_open_settings
import io.github.nikitasud.latentjam.playback.PlaybackTileService
import org.jetbrains.compose.resources.stringResource

/**
 * Android UI entry point: gates on the audio-media permission, then hosts the shared [App]
 * composable. [LatentJamApplication] starts [AppGraph] before any Activity, service, receiver,
 * or Android Auto browser can enter the process.
 *
 * Lives in :composeApp's androidMain (not :androidApp) because AGP 9's
 * application plugin cannot host Kotlin alongside the KMP toolchain; the
 * :androidApp packaging shell declares this activity in its manifest by
 * fully-qualified name.
 */
class MainActivity : ComponentActivity() {

    private val externalAudioOpener by lazy {
        val context = applicationContext
        val factory = viewModelFactory {
            initializer {
                AndroidExternalAudioOpener(
                    createSavedStateHandle(),
                    userChoiceRevision = { AppGraph.playback.userChoiceRevision },
                    readPlaylist = { uri -> readExternalPlaylist(context.contentResolver, uri) },
                ) { uri, tracks, library ->
                    resolveExternalAudio(context, uri, tracks, library)
                }
            }
        }
        ViewModelProvider(this, factory)[AndroidExternalAudioOpener::class.java]
    }

    /**
     * Without the extras of the intent that opened this activity. A saved-state handle takes them as its first state,
     * so whoever starts the app (this activity is exported) could name songs for the deletion queue under its own
     * key, which Android 9 and older carried out unasked; and an ordinary extra called "operation" ended the app.
     * What an intent may ask for is read from the intent, in [onCreate] and [onNewIntent].
     */
    override val defaultViewModelCreationExtras: CreationExtras
        get() = MutableCreationExtras(super.defaultViewModelCreationExtras).apply { set(DEFAULT_ARGS_KEY, Bundle()) }

    private var audioPermissionGranted by mutableStateOf(false)
    private var audioPermissionGateDismissed by mutableStateOf(false)

    /** The Quick Settings tile could not start playback from the background; see [onResume]. */
    private var playOnResume = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        layOutEdgeToEdge()
        applyStoredWindowTheme()
        // Every launch intent is consumed once: a recreation or a relaunch from recents replays the
        // stored copy, which must not open a file or playlist again or undo a later Pause or "Not now".
        dropUnreadableExtras(intent)
        val fromHistory = (intent?.flags ?: 0) and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        // SavedStateHandle already owns any unfinished request after recreation. Re-reading the
        // launch intent here would replay an already consumed file after a locale/rotation change.
        if (savedInstanceState == null && !fromHistory) {
            externalAudioOpener.submit(intent?.action, intent?.dataString, intent?.resolveType(contentResolver))
        }
        if (savedInstanceState == null && !fromHistory) consumeContinueAnalysis(intent)
        if (savedInstanceState == null && !fromHistory) consumePlaylistShortcut(intent)
        if (savedInstanceState == null) takePlayRequest(intent)
        audioPermissionGranted = hasAudioPermission()
        audioPermissionGateDismissed = getSharedPreferences(
            AUDIO_GATE_PREFERENCES,
            Context.MODE_PRIVATE,
        ).getBoolean(KEY_AUDIO_GATE_DISMISSED, false)
        forgetGateDismissalOnceGranted()
        // A recreation keeps the launch intent: asking again would undo a later "Not now".
        if (savedInstanceState == null && !fromHistory) reopenAudioGateIfAsked(intent)
        // Access granted in the system settings while widgets were drawn without it: give them their controls back
        // (onResume only sees a change made while this activity lived).
        if (savedInstanceState == null && audioPermissionGranted) refreshPlaybackWidgets(this)
        setContent {
            if (audioPermissionGranted || audioPermissionGateDismissed) {
                Box(Modifier.fillMaxSize().semantics { testTagsAsResourceId = true }) {
                App(
                    engine = AppGraph.engine,
                    library = AppGraph.library,
                    playback = AppGraph.playback,
                    externalAudioOpener = externalAudioOpener,
                )
                ContextualNotificationPermissionRequest(AppGraph.permissions)
                }
            } else {
                AudioPermissionGate(
                    permissions = AppGraph.permissions,
                    onGranted = {
                        audioPermissionGranted = true
                        setAudioGateDismissed(false)
                        refreshPlaybackWidgets(this)
                    },
                    onContinueWithoutAccess = { setAudioGateDismissed(true) },
                )
            }
        }
    }

    /**
     * Rotation, resizing and night mode no longer recreate this activity (see the manifest);
     * Compose follows the new configuration itself, system bars included ([PlatformThemeEffect]).
     * The window behind it is painted once at start, so a night-mode switch under the system theme
     * repaints it here.
     */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        applyStoredWindowTheme(systemBars = false)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        dropUnreadableExtras(intent)
        setIntent(intent)
        reopenAudioGateIfAsked(intent)
        externalAudioOpener.submit(intent.action, intent.dataString, intent.resolveType(contentResolver))
        consumeContinueAnalysis(intent)
        consumePlaylistShortcut(intent)
        takePlayRequest(intent)
    }

    /**
     * The pages are laid out edge to edge, which Android 15 enforces by itself. Below it the window stayed between
     * the platform theme's own bars: a grey status bar over the page, and with the app's light theme on a dark system
     * a black one with dark icons, the clock and the battery unreadable.
     *
     * Not androidx's `enableEdgeToEdge()`. That also leaves a listener in the window which, at every configuration
     * change (this activity handles rotation and the rest itself), sets the bar icons and the navigation scrim again
     * from the SYSTEM's light or dark mode, over what [applyStoredWindowTheme] and the theme effect set from the
     * app's own; and on Android 8 and 9 it paints the navigation bar near-white whatever the app's theme. Only the
     * layout and the two bar colours are set here, once, and nothing where the system already does it.
     */
    @Suppress("DEPRECATION")
    private fun layOutEdgeToEdge() {
        if (Build.VERSION.SDK_INT >= EDGE_TO_EDGE_ENFORCED_SDK) return
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = android.graphics.Color.TRANSPARENT
        // The navigation buttons can be tinted for a light page from Android 8 on. Below it they are always white,
        // and stand on a dark veil.
        window.navigationBarColor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            android.graphics.Color.TRANSPARENT
        } else {
            LEGACY_NAVIGATION_VEIL
        }
    }

    /**
     * This activity is the launcher's and any app may start it with extras of its own. A value of a class this app
     * does not have throws when it is read: before Android 13 at the first read of any extra, later when that value
     * is asked for. One such start ended the process, and the music with it; a file manager that attaches a value
     * of its own to "open with" is enough. Extras that cannot be read are dropped, and the start is a plain one.
     */
    private fun dropUnreadableExtras(intent: Intent?) {
        try {
            // Every value, not one key: from Android 13 a Bundle reads each value when it is asked for, and the
            // saved-state handle of the file opener asks for all of them.
            @Suppress("DEPRECATION")
            intent?.extras?.let { extras -> for (key in extras.keySet()) extras.get(key) }
        } catch (_: Throwable) {
            // An Error too: a parcel made to nest without end runs the stack out while it is read.
            intent?.replaceExtras(Bundle())
        }
    }

    /** The analysis notice's Continue: persisted at once, then the pass is started from the app. */
    private fun consumeContinueAnalysis(intent: Intent?) {
        if (intent?.action != IndexingService.ACTION_CONTINUE) return
        intent.action = Intent.ACTION_MAIN
        setIntent(intent)
        AppGraph.continueAutomaticIndexing()
    }

    /**
     * A pinned playlist shortcut (issue #32): the UI opens that playlist's page. The intent is
     * turned back into a plain launch so a later recreation does not open the page again.
     */
    private fun consumePlaylistShortcut(intent: Intent?) {
        if (intent?.action != ACTION_OPEN_PLAYLIST) return
        val playlistId = intent.getStringExtra(EXTRA_PLAYLIST_ID)
        intent.action = Intent.ACTION_MAIN
        intent.removeExtra(EXTRA_PLAYLIST_ID)
        setIntent(intent)
        if (!playlistId.isNullOrBlank()) PlaylistShortcutRequests.pending.value = playlistId
    }

    /**
     * Once per tile tap. A recreated activity skips this (onCreate checks the saved state) and a
     * launch from recents is ignored here: both replay the system's stored copy of the intent.
     */
    private fun takePlayRequest(intent: Intent?) {
        if (intent?.getBooleanExtra(PlaybackTileService.EXTRA_PLAY_ON_OPEN, false) != true) return
        intent.removeExtra(PlaybackTileService.EXTRA_PLAY_ON_OPEN)
        // From recents the old launch intent comes back with its extras.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        playOnResume = true
    }

    override fun onPause() {
        externalAudioOpener.setActive(false)
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        // Returning from the system settings page is a normal part of permission recovery.
        val wasGranted = audioPermissionGranted
        audioPermissionGranted = hasAudioPermission()
        // Widgets drawn without access send their controls to this activity; give them back.
        if (audioPermissionGranted && !wasGranted) refreshPlaybackWidgets(this)
        forgetGateDismissalOnceGranted()
        AppGraph.permissions.refresh()
        externalAudioOpener.setActive(true)
        // On screen the app may start the playback service in the foreground, which Android 14
        // refused the tile; the press is the tile's own, so the saved queue comes back as it would
        // have from the shade.
        if (playOnResume) {
            playOnResume = false
            PlaybackTileService.startPlayPress(this)
        }
    }

    /**
     * A widget control tapped without library access lands here to fix it. A gate skipped earlier
     * would otherwise show the empty library with no way to grant, so the tap brings the gate back.
     */
    private fun reopenAudioGateIfAsked(intent: Intent?) {
        if (intent?.getBooleanExtra(EXTRA_REQUEST_AUDIO_ACCESS, false) != true) return
        if (hasAudioPermission()) {
            // Granted while the process was gone: no resume here sees it flip, so the widgets that
            // still open the app are given back their controls now.
            refreshPlaybackWidgets(this)
        } else {
            setAudioGateDismissed(false)
        }
    }

    /**
     * "Not now" is an answer to one request. Once access has been granted (in the system's settings, since the
     * first page was skipped), it is forgotten: when the grant is lost again, revoked or reset by the system for an
     * app left unused, the next launch asks, where it used to open on an empty library with nothing said.
     */
    private fun forgetGateDismissalOnceGranted() {
        if (audioPermissionGranted && audioPermissionGateDismissed) setAudioGateDismissed(false)
    }

    private fun setAudioGateDismissed(dismissed: Boolean) {
        audioPermissionGateDismissed = dismissed
        getSharedPreferences(AUDIO_GATE_PREFERENCES, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_AUDIO_GATE_DISMISSED, dismissed)
            .apply()
    }
}

/**
 * Applies the persisted palette before Compose draws, avoiding a wrong-colour launch frame. Once
 * Compose runs, it owns the [systemBars].
 */
internal fun ComponentActivity.applyStoredWindowTheme(systemBars: Boolean = true) {
    val preferences = runCatching { getSharedPreferences(APP_SETTINGS_FILE, Context.MODE_PRIVATE) }.getOrNull()
    val stored = runCatching { preferences?.getString(APP_THEME_KEY, null) }.getOrNull()
    val pureBlack = runCatching { decodeAppearance(preferences?.getString(APP_APPEARANCE_KEY, null)).pureBlack }
        .getOrDefault(false)
    val dark = when (stored) {
        ThemeMode.DARK.name -> true
        ThemeMode.LIGHT.name -> false
        else -> resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
            Configuration.UI_MODE_NIGHT_YES
    }
    val floor = when {
        !dark -> 0xFFF1F1F4
        pureBlack -> 0xFF000000
        else -> 0xFF0B0B0B
    }
    window.setBackgroundDrawable(ColorDrawable(floor.toInt()))
    // With three-button navigation Android lays its own translucent scrim behind the buttons: a
    // darker band under the player's queue and a pale one under the light pages. The app keeps
    // its content clear of the bar and tints the buttons for the theme itself.
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) window.isNavigationBarContrastEnforced = false
    if (!systemBars) return
    WindowCompat.getInsetsController(window, window.decorView).apply {
        isAppearanceLightStatusBars = !dark
        isAppearanceLightNavigationBars = !dark
    }
}

/** Offers notification access only while a real SMART scan has progress worth surfacing. */
@Composable
private fun ContextualNotificationPermissionRequest(permissions: AppPermissions) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val pending by permissions.notificationPromptPending.collectAsState()
    val launcher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { permissions.refresh() }
    if (!pending) return

    AppAlertDialog(
        onDismissRequest = { permissions.resolveNotificationPrompt() },
        title = { Text(stringResource(Res.string.permission_notifications_title)) },
        text = { DialogText(stringResource(Res.string.permission_notifications_rationale)) },
        confirmButton = {
            TextButton(
                onClick = {
                    // Resolve first so an Activity recreation while the system sheet is open does
                    // not launch a second request. A denial is non-blocking and never re-prompted.
                    permissions.resolveNotificationPrompt(systemAsked = true)
                    launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
                },
            ) {
                Text(stringResource(Res.string.permission_continue))
            }
        },
        dismissButton = {
            TextButton(onClick = { permissions.resolveNotificationPrompt() }) {
                Text(stringResource(Res.string.permission_not_now))
            }
        },
    )
}

/** The media-read permission appropriate for this API level; the widgets check the same one. */
private val audioPermission: String
    get() = audioReadPermission(Build.VERSION.SDK_INT)

private fun Context.hasAudioPermission(): Boolean =
    checkSelfPermission(audioPermission) == PackageManager.PERMISSION_GRANTED

/** Permission gate with a durable recovery path after Android stops showing its dialog. */
@Composable
private fun AudioPermissionGate(
    permissions: AppPermissions,
    onGranted: () -> Unit,
    onContinueWithoutAccess: () -> Unit,
) {
    val activity = LocalContext.current as ComponentActivity
    val currentOnGranted by rememberUpdatedState(onGranted)
    // Whether the last refusal was only a dialog dismissed, kept across launches: "asked, not granted, no
    // rationale due" is all the system says of that and of a refusal for good alike, and read as the latter it
    // offered nothing but the settings at the next launch.
    val gate = remember(activity) { activity.getSharedPreferences(PERMISSION_GATE_PREFERENCES, Context.MODE_PRIVATE) }
    var permanentlyDenied by remember {
        mutableStateOf(
            permissions.audioLibraryStatus.value == AppPermissionStatus.DENIED &&
                !ActivityCompat.shouldShowRequestPermissionRationale(activity, audioPermission) &&
                !gate.getBoolean(KEY_LAST_REFUSAL_WAS_DISMISSAL, false),
        )
    }
    // Refusals with no rationale due that this gate has seen since it came up.
    val unexplained = remember { intArrayOf(0) }
    // What the request at hand was begun with: plain state, so an Activity recreated under the system's sheet
    // forgets it and the answer reads as "not for good", which only costs one more tap.
    val asked = remember { longArrayOf(0L, 0L) }
    // A request is out and not answered. A second tap before the system's sheet covers the page asked again: the
    // system answers a second request at once with a refusal, which read as "refused for good" and turned one
    // dismissed dialog into "blocked, open settings" for the session.
    val requesting = remember { booleanArrayOf(false) }
    val launcher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        requesting[0] = false
        permissions.refresh()
        if (granted) {
            gate.edit().remove(KEY_LAST_REFUSAL_WAS_DISMISSAL).apply()
            currentOnGranted()
        } else {
            val rationaleAfter = ActivityCompat.shouldShowRequestPermissionRationale(activity, audioPermission)
            permanentlyDenied = refusedForGood(
                rationaleBefore = asked[1] != 0L,
                rationaleAfter = rationaleAfter,
                answeredAfterMs = android.os.SystemClock.elapsedRealtime() - asked[0],
                unexplainedBefore = unexplained[0],
            )
            if (!rationaleAfter) unexplained[0]++
            // Kept by what this answer says of itself, without the count of answers before it: after two
            // dismissals the gate offers the settings for now, and the dialog again at the next launch.
            val dismissed = !rationaleAfter && !refusedForGood(
                rationaleBefore = asked[1] != 0L,
                rationaleAfter = false,
                answeredAfterMs = android.os.SystemClock.elapsedRealtime() - asked[0],
            )
            gate.edit().putBoolean(KEY_LAST_REFUSAL_WAS_DISMISSAL, dismissed).apply()
        }
    }

    // This page is always the light scheme. The window's bar icons were set for the stored theme: on a dark system
    // they were white over it, the clock, the battery and the navigation buttons unreadable.
    PlatformThemeEffect(darkTheme = false)
    MaterialTheme {
        Surface(modifier = Modifier.fillMaxSize()) {
            Column(
                // Clear of the bars: the window is edge to edge, and in landscape the text ran under the
                // navigation buttons at the side.
                // It scrolls where large text on a phone held sideways is taller than the screen, and is centred else.
                modifier = Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()).padding(24.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    text = stringResource(
                        if (permanentlyDenied) {
                            Res.string.permission_audio_settings_rationale
                        } else {
                            Res.string.permission_audio_rationale
                        },
                    ),
                    style = MaterialTheme.typography.bodyLarge,
                )
                Button(
                    onClick = {
                        if (permanentlyDenied) {
                            permissions.openAppSettings()
                        } else if (!requesting[0]) {
                            requesting[0] = true
                            // Persist before launching: the Activity may be recreated while the
                            // operating-system permission sheet owns the screen.
                            permissions.markAudioPermissionRequested()
                            asked[0] = android.os.SystemClock.elapsedRealtime()
                            asked[1] = if (ActivityCompat.shouldShowRequestPermissionRationale(activity, audioPermission)) 1L else 0L
                            launcher.launch(audioPermission)
                        }
                    },
                ) {
                    Text(
                        stringResource(
                            if (permanentlyDenied) {
                                Res.string.permission_open_settings
                            } else {
                                Res.string.permission_grant
                            },
                        ),
                    )
                }
                TextButton(onClick = onContinueWithoutAccess) {
                    Text(stringResource(Res.string.permission_not_now))
                }
            }
        }
    }
}

private const val AUDIO_GATE_PREFERENCES = "audio_permission_gate"
private const val KEY_AUDIO_GATE_DISMISSED = "dismissed"

/**
 * Whether a request that was not granted means the system will not show its dialog again, so that only the
 * settings page is left. "No rationale to show" alone does not say so: it is also what Android answers after a
 * dialog the listener merely dismissed (a tap outside it, Back), and the gate then sent them to the settings while
 * the dialog would still have come up. It is for good when a rationale was due before and is not any more (the
 * second refusal), or when the answer came back at once, with no dialog having been on screen.
 *
 * And when it is the second such answer in a row ([unexplainedBefore]): a system slow to refuse must not leave a
 * button that does nothing, and opening the settings is never wrong.
 */
internal fun refusedForGood(
    rationaleBefore: Boolean,
    rationaleAfter: Boolean,
    answeredAfterMs: Long,
    unexplainedBefore: Int = 0,
): Boolean = !rationaleAfter &&
    (rationaleBefore || answeredAfterMs in 0 until PERMISSION_DIALOG_SHOWN_MS || unexplainedBefore >= 1)

private const val PERMISSION_GATE_PREFERENCES = "latentjam-permission-gate"
private const val KEY_LAST_REFUSAL_WAS_DISMISSAL = "last-refusal-was-dismissal"

/** No one answers a dialog faster than this; an answer that fast was given without one. */
private const val PERMISSION_DIALOG_SHOWN_MS = 300L

/** Android 15: from here on the system lays every window out edge to edge by itself. */
private const val EDGE_TO_EDGE_ENFORCED_SDK = 35

/** What white navigation buttons stand on where they cannot be tinted (Android 7). */
private const val LEGACY_NAVIGATION_VEIL = 0x801B1B1B.toInt()
