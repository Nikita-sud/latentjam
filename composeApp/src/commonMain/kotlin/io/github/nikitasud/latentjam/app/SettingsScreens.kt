/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.app.generated.resources.intelligence_notifications_allowed
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_notifications_blocked
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_notifications_not_requested
import io.github.nikitasud.latentjam.app.generated.resources.permission_grant
import io.github.nikitasud.latentjam.library.SongSorting
import io.github.nikitasud.latentjam.smart.associateById
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.border
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.updateTransition
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.DragHandle
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.Dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.analysis_action_continue
import io.github.nikitasud.latentjam.app.generated.resources.analysis_action_pause
import io.github.nikitasud.latentjam.app.generated.resources.analysis_continues_now
import io.github.nikitasud.latentjam.app.generated.resources.analysis_pause_to_rebuild
import io.github.nikitasud.latentjam.app.generated.resources.analysis_paused_by_you
import io.github.nikitasud.latentjam.app.generated.resources.analysis_retry_continue_no
import io.github.nikitasud.latentjam.app.generated.resources.analysis_retry_continue_title
import io.github.nikitasud.latentjam.app.generated.resources.analysis_retry_continue_yes
import io.github.nikitasud.latentjam.app.generated.resources.analysis_stopped
import io.github.nikitasud.latentjam.app.generated.resources.analysis_too_large
import io.github.nikitasud.latentjam.app.generated.resources.action_back
import io.github.nikitasud.latentjam.app.generated.resources.library_empty
import io.github.nikitasud.latentjam.app.generated.resources.permission_audio_rationale
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_order
import io.github.nikitasud.latentjam.app.generated.resources.settings_opens_on_launch
import io.github.nikitasud.latentjam.app.generated.resources.settings_reorder_page
import io.github.nikitasud.latentjam.app.generated.resources.settings_backup_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_groups
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_summary_title
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_summary_extra
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_copy_count
import io.github.nikitasud.latentjam.app.generated.resources.action_cancel
import io.github.nikitasud.latentjam.app.generated.resources.snack_duplicates_dismissed
import io.github.nikitasud.latentjam.app.generated.resources.tag_problem_missing
import io.github.nikitasud.latentjam.app.generated.resources.unit_megabytes
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_kbps
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_reclaimable
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_merge_confirm_body
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_merge_all_confirm
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_delete_files
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_hide_files
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_hide_copy
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_recommended
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_not_duplicates
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_keep_selected
import io.github.nikitasud.latentjam.app.generated.resources.duplicates_keep_recommended
import io.github.nikitasud.latentjam.app.generated.resources.action_clear
import io.github.nikitasud.latentjam.app.generated.resources.action_close
import io.github.nikitasud.latentjam.app.generated.resources.action_remove_from_latentjam
import io.github.nikitasud.latentjam.app.generated.resources.action_retry
import io.github.nikitasud.latentjam.app.generated.resources.backup_export
import io.github.nikitasud.latentjam.app.generated.resources.backup_export_success
import io.github.nikitasud.latentjam.app.generated.resources.backup_destination_warning
import io.github.nikitasud.latentjam.app.generated.resources.backup_failed
import io.github.nikitasud.latentjam.app.generated.resources.backup_import
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_body
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_decisions_not_kept
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_partial
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_success
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_success_unmatched
import io.github.nikitasud.latentjam.app.generated.resources.backup_import_title
import io.github.nikitasud.latentjam.app.generated.resources.backup_invalid
import io.github.nikitasud.latentjam.app.generated.resources.backup_merge
import io.github.nikitasud.latentjam.app.generated.resources.backup_replace
import io.github.nikitasud.latentjam.app.generated.resources.backup_replace_warning
import io.github.nikitasud.latentjam.app.generated.resources.backup_section_duplicate_decisions
import io.github.nikitasud.latentjam.app.generated.resources.auto_playlist_favorites
import io.github.nikitasud.latentjam.app.generated.resources.count_tracks
import io.github.nikitasud.latentjam.app.generated.resources.engine_error_backend
import io.github.nikitasud.latentjam.app.generated.resources.engine_error_audio_unavailable
import io.github.nikitasud.latentjam.app.generated.resources.engine_error_model_unavailable
import io.github.nikitasud.latentjam.app.generated.resources.engine_error_not_indexed
import io.github.nikitasud.latentjam.app.generated.resources.engine_state_not_started
import io.github.nikitasud.latentjam.app.generated.resources.engine_state_ready
import io.github.nikitasud.latentjam.app.generated.resources.engine_state_starting
import io.github.nikitasud.latentjam.app.generated.resources.engine_state_unavailable
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_analysis_failed
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_analysis_progress
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_balanced
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_free
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_high
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_low
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_artist_variety_max
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_engine
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_fingerprints
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_how_it_works
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_how_title
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_indexed_of
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_include_novelty_mixes
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_include_novelty_mixes_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_learn_from_habits
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_learn_from_habits_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_smart_log_export
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_smart_log_export_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_smart_log_exported
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_smart_log_failed
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_library
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_manage_exclusions
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_manage_exclusions_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_excluded_artists
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_excluded_tracks
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_exclusions_clear
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_exclusions_empty
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_no_problems
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_notifications
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_notifications_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_problems
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_problems_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_queue_length
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_queue_length_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_rebuild
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_rebuild_body
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_rebuild_confirm
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_retry
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_section_recommendations
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_section_status
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_syncing
import io.github.nikitasud.latentjam.app.generated.resources.permission_audio_settings_rationale
import io.github.nikitasud.latentjam.app.generated.resources.permission_open_settings
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_history
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_history_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_history_confirm
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_searches
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_searches_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_clear_searches_confirm
import io.github.nikitasud.latentjam.app.generated.resources.privacy_data_clear_failed
import io.github.nikitasud.latentjam.app.generated.resources.privacy_delete_existing
import io.github.nikitasud.latentjam.app.generated.resources.privacy_disable_history_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_disable_searches_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_history_empty
import io.github.nikitasud.latentjam.app.generated.resources.privacy_history_listens
import io.github.nikitasud.latentjam.app.generated.resources.privacy_keep_existing
import io.github.nikitasud.latentjam.app.generated.resources.privacy_listening_history
import io.github.nikitasud.latentjam.app.generated.resources.privacy_local_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_recent_searches
import io.github.nikitasud.latentjam.app.generated.resources.privacy_remember_searches_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_save_history_body
import io.github.nikitasud.latentjam.app.generated.resources.privacy_setting_save_failed
import io.github.nikitasud.latentjam.app.generated.resources.settings_about
import io.github.nikitasud.latentjam.app.generated.resources.sync_clear_note
import io.github.nikitasud.latentjam.app.sync.SyncPrivacyNote
import io.github.nikitasud.latentjam.app.sync.SyncSection
import io.github.nikitasud.latentjam.app.generated.resources.settings_about_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_about_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_appearance
import io.github.nikitasud.latentjam.app.generated.resources.settings_appearance_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_last_visible
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_move_up
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_move_down
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_reset
import io.github.nikitasud.latentjam.app.generated.resources.settings_pages_reset_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_backup
import io.github.nikitasud.latentjam.app.generated.resources.settings_backup_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_dynamic
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_dynamic_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_smart
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_smart_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_theme
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_theme_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_sound
import io.github.nikitasud.latentjam.app.generated.resources.settings_sound_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_being_repaired
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_finish
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_forget
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_forget_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_forget_damaged_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_forget_title
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_saves
import io.github.nikitasud.latentjam.app.generated.resources.settings_interrupted_saves_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_intelligence
import io.github.nikitasud.latentjam.app.generated.resources.settings_library
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_count
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_import
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_import_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_loading
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_refresh
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_refresh_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_refreshing
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_restore_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_language
import io.github.nikitasud.latentjam.app.generated.resources.settings_language_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_aliases
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_aliases_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_models
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_models_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_libraries
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_libraries_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_runtime
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_runtime_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_text_model
import io.github.nikitasud.latentjam.app.generated.resources.settings_license_text_model_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_licenses
import io.github.nikitasud.latentjam.app.generated.resources.settings_licenses_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders_add
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders_failed
import io.github.nikitasud.latentjam.app.generated.resources.settings_lyrics_folders_remove
import io.github.nikitasud.latentjam.app.generated.resources.settings_audio_access
import io.github.nikitasud.latentjam.app.generated.resources.settings_audio_access_allowed
import io.github.nikitasud.latentjam.app.generated.resources.settings_audio_access_blocked
import io.github.nikitasud.latentjam.app.generated.resources.settings_audio_access_not_required
import io.github.nikitasud.latentjam.app.generated.resources.settings_audio_access_not_requested
import io.github.nikitasud.latentjam.app.generated.resources.settings_hidden_tracks
import io.github.nikitasud.latentjam.app.generated.resources.settings_hidden_tracks_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_duplicates
import io.github.nikitasud.latentjam.app.generated.resources.settings_duplicates_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_duplicates_empty
import io.github.nikitasud.latentjam.app.generated.resources.settings_duplicates_scanning
import io.github.nikitasud.latentjam.app.generated.resources.settings_hidden_tracks_empty
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_manage_failed
import io.github.nikitasud.latentjam.app.generated.resources.settings_playlist_relative_paths
import io.github.nikitasud.latentjam.app.generated.resources.settings_playlist_relative_paths_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_restore
import io.github.nikitasud.latentjam.app.generated.resources.settings_restore_all
import io.github.nikitasud.latentjam.app.generated.resources.settings_source_unnamed
import io.github.nikitasud.latentjam.app.generated.resources.settings_source_music_library
import io.github.nikitasud.latentjam.app.generated.resources.settings_sources
import io.github.nikitasud.latentjam.app.generated.resources.settings_sources_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_sources_empty
import io.github.nikitasud.latentjam.app.generated.resources.settings_open_source
import io.github.nikitasud.latentjam.app.generated.resources.settings_open_source_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_privacy
import io.github.nikitasud.latentjam.app.generated.resources.settings_privacy_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_report_issue
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_appearance
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_data_support
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_library
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_music
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_preferences
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_privacy
import io.github.nikitasud.latentjam.app.generated.resources.settings_smart_enabled
import io.github.nikitasud.latentjam.app.generated.resources.settings_smart_enabled_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_smart_engine
import io.github.nikitasud.latentjam.app.generated.resources.settings_smart_engine_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.snack_duplicates_merged
import io.github.nikitasud.latentjam.app.generated.resources.settings_notification_favorite
import io.github.nikitasud.latentjam.app.generated.resources.settings_notification_favorite_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_lock_screen_player
import io.github.nikitasud.latentjam.app.generated.resources.settings_lock_screen_player_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_lock_screen_player_subtitle_ready
import io.github.nikitasud.latentjam.app.generated.resources.settings_stats
import io.github.nikitasud.latentjam.app.generated.resources.settings_stats_subtitle
import io.github.nikitasud.latentjam.app.generated.resources.settings_start_page
import io.github.nikitasud.latentjam.app.generated.resources.settings_start_page_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_theme
import io.github.nikitasud.latentjam.app.generated.resources.settings_title
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header_dots
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header_menu
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header_neighbours
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header_pills
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_header_tabs
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_custom
import io.github.nikitasud.latentjam.app.generated.resources.settings_color_custom_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_accent_swatch
import io.github.nikitasud.latentjam.app.generated.resources.settings_pure_black
import io.github.nikitasud.latentjam.app.generated.resources.settings_pure_black_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_off
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_soft
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_normal
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_vivid
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_motion
import io.github.nikitasud.latentjam.app.generated.resources.settings_cloud_motion_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_player_background
import io.github.nikitasud.latentjam.app.generated.resources.settings_player_background_cloud
import io.github.nikitasud.latentjam.app.generated.resources.settings_player_background_cover
import io.github.nikitasud.latentjam.app.generated.resources.settings_shape
import io.github.nikitasud.latentjam.app.generated.resources.settings_shape_round
import io.github.nikitasud.latentjam.app.generated.resources.settings_shape_soft
import io.github.nikitasud.latentjam.app.generated.resources.settings_shape_sharp
import io.github.nikitasud.latentjam.app.generated.resources.settings_shape_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_mini_player
import io.github.nikitasud.latentjam.app.generated.resources.settings_mini_player_card
import io.github.nikitasud.latentjam.app.generated.resources.settings_mini_player_bar
import io.github.nikitasud.latentjam.app.generated.resources.settings_section_handling
import io.github.nikitasud.latentjam.app.generated.resources.settings_left_handed
import io.github.nikitasud.latentjam.app.generated.resources.settings_left_handed_body
import io.github.nikitasud.latentjam.app.generated.resources.settings_track_colors
import io.github.nikitasud.latentjam.app.generated.resources.settings_version
import io.github.nikitasud.latentjam.app.generated.resources.state_off
import io.github.nikitasud.latentjam.app.generated.resources.snack_removed_from_latentjam
import io.github.nikitasud.latentjam.app.generated.resources.snack_smart_exclusion_failed
import io.github.nikitasud.latentjam.app.generated.resources.tab_playlists
import io.github.nikitasud.latentjam.app.generated.resources.theme_dark
import io.github.nikitasud.latentjam.app.generated.resources.theme_light
import io.github.nikitasud.latentjam.app.generated.resources.theme_system
import io.github.nikitasud.latentjam.app.generated.resources.track_unknown_artist
import io.github.nikitasud.latentjam.app.generated.resources.track_untitled
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.RecentSearches
import io.github.nikitasud.latentjam.history.epochMillis
import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.playback.EqualizerController
import io.github.nikitasud.latentjam.smart.EngineError
import io.github.nikitasud.latentjam.smart.EngineState
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

private enum class SettingsPage {
    ROOT,
    APPEARANCE,
    PAGES,
    LIBRARY,
    SOURCES,
    LYRICS_FOLDERS,
    HIDDEN_TRACKS,
    DUPLICATES,
    STATS,
    EQUALIZER,
    INTELLIGENCE,
    INTELLIGENCE_PROBLEMS,
    SMART_EXCLUSIONS,
    PRIVACY,
    BACKUP,
    ABOUT,
    LICENSES,
}

private fun String.settingsStack(): List<SettingsPage> = split(ROUTE_SEPARATOR)
    .mapNotNull { name -> SettingsPage.entries.firstOrNull { it.name == name } }
    .ifEmpty { listOf(SettingsPage.ROOT) }

/** Every settings action is backed by a real app capability; there are no placeholder toggles. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsScreen(
    settings: AppSettings,
    equalizer: EqualizerController,
    engine: SimilarityEngine,
    history: ListeningHistory,
    recentSearches: RecentSearches,
    tracks: List<TrackDescriptor>,
    libraryReading: LibraryReading,
    libraryRefreshing: Boolean,
    hasHiddenTracks: Boolean,
    canImportAudio: Boolean,
    onRefreshLibrary: () -> Unit,
    /** A track was restored or a folder toggled: the library is read again, with no wait for the system's indexer. */
    onLibraryChanged: () -> Unit,
    onImportAudio: () -> Unit,
    onRetryIndexing: () -> Unit,
    onRetryTracks: (Collection<TrackId>) -> Unit,
    onRebuildAnalysis: suspend () -> Unit,
    onHideTrack: suspend (TrackDescriptor) -> Unit,
    onHideTracks: suspend (List<TrackDescriptor>) -> Unit,
    onDeleteTracks: (List<TrackDescriptor>) -> Unit,
    onDuplicateDataChanged: suspend () -> Unit,
    onBackupRestored: suspend () -> Unit,
    onClearListeningHistory: suspend () -> Unit,
    onClearRecentSearches: suspend () -> Unit,
    snackbarHostState: SnackbarHostState,
    interruptedSaves: List<InterruptedSave> = emptyList(),
    onFinishInterruptedSaves: () -> Unit = {},
    onForgetInterruptedSave: (InterruptedSave) -> Unit = {},
    accent: TrackAccent? = null,
    rootOpenProgress: () -> Float = { 1f },
    rootButtonBounds: Rect? = null,
    active: Boolean = true,
    /** A page to open on, as a route of [SettingsPage] names; null opens where it was left. */
    startRoute: String? = null,
    onClose: () -> Unit,
) {
    val library = remember { AppGraph.library }
    val permissions = remember { AppGraph.permissions }
    var savedStack by rememberSaveable { mutableStateOf(SettingsPage.ROOT.name) }
    LaunchedEffect(startRoute) {
        // A visit opened at a page ends there too: the gear opens Settings at its root again.
        savedStack = startRoute
            ?: if (savedStack == SETTINGS_ROUTE_EQUALIZER) SettingsPage.ROOT.name else savedStack
    }
    val stack = remember(savedStack) { savedStack.settingsStack() }
    val rootListState = rememberLazyListState()
    // Only navigation parents retain their scroll position. Retaining the whole page would
    // also revive old confirmation dialogs and busy flags after a cancelled operation.
    val libraryListState = rememberLazyListState()
    val intelligenceListState = rememberLazyListState()
    val aboutListState = rememberLazyListState()
    val reduceMotion = rememberReduceMotion()
    val layoutDirection = LocalLayoutDirection.current
    // Header and body share a clock, including when Back reverses a push before it settles.
    val pageTransition = updateTransition(targetState = stack, label = "settings-navigation")

    fun open(from: SettingsPage, next: SettingsPage) {
        val current = savedStack.settingsStack()
        // An outgoing row can finish a tap before recomposition removes its input tree.
        if (current.last() != from || next in current) return
        savedStack = (current + next).joinToString(ROUTE_SEPARATOR)
    }

    fun goBack() {
        val current = savedStack.settingsStack()
        if (current.size == 1) {
            onClose()
        } else {
            savedStack = current.dropLast(1).joinToString(ROUTE_SEPARATOR)
        }
    }

    PlatformBackHandler(enabled = active, onBack = ::goBack)
    VideoAudioImportReports(snackbarHostState)

    Box(modifier = Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface).browseCloud(accent)) {
        Scaffold(
            containerColor = Color.Transparent,
            // The artwork glow is painted by the parent; a transparent scaffold cannot infer
            // a contrasting content color from its own container.
            contentColor = MaterialTheme.colorScheme.onSurface,
            snackbarHost = { AppSnackbarHost(snackbarHostState, Modifier.navigationBarsPadding()) },
            // The pages run on under the navigation bar, as lists do under a transparent bar: each
            // pads its own end by [LocalScrollEndInset], so the last item still clears the bar.
            contentWindowInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
            topBar = {
                TopAppBar(
                    title = {
                        pageTransition.AnimatedContent(
                            contentKey = { it.last() },
                            transitionSpec = {
                                motionPageTransform(
                                    forward = targetState.size > initialState.size,
                                    reduceMotion = reduceMotion,
                                    layoutDirection = layoutDirection,
                                )
                            },
                            contentAlignment = Alignment.CenterStart,
                        ) { animatedStack ->
                            Text(
                                text = stringResource(animatedStack.last().titleResource()),
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.inactiveForMotion(
                                    animatedStack.last() != stack.last(),
                                ).graphicsLayer {
                                    val p = if (reduceMotion) 1f else
                                        navigationPhase(rootOpenProgress(), 0.2f, 0.9f)
                                    alpha = p
                                    val direction = if (layoutDirection == LayoutDirection.Ltr) 1f else -1f
                                    translationX = -16.dp.toPx() * direction * (1f - p)
                                },
                            )
                        }
                    },
                    navigationIcon = {
                        IconButton(onClick = ::goBack) {
                            if (stack.size == 1) {
                                SettingsBackIcon(rootOpenProgress, rootButtonBounds)
                            } else {
                                Icon(
                                    Icons.AutoMirrored.Rounded.ArrowBack,
                                    contentDescription = stringResource(Res.string.action_back),
                                )
                            }
                        }
                    },
                    colors = TopAppBarDefaults.topAppBarColors(containerColor = Color.Transparent),
                )
            },
        ) { padding ->
            val scrollEnd = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
            CompositionLocalProvider(LocalScrollEndInset provides scrollEnd) {
            Box(modifier = Modifier.fillMaxSize().padding(padding).navigationBarFade(MaterialTheme.colorScheme.surface).graphicsLayer {
                val p = if (reduceMotion) 1f else navigationPhase(rootOpenProgress(), 0.3f, 1f)
                alpha = p
                val direction = if (layoutDirection == LayoutDirection.Ltr) 1f else -1f
                translationX = -24.dp.toPx() * direction * (1f - p)
            }) {
                // Direction-aware: drilling in slides forward, backing out slides back — the axis
                // carries the navigation model, so depth is legible without reading the title.
                pageTransition.AnimatedContent(
                    modifier = Modifier.fillMaxSize(),
                    contentKey = { it.last() },
                    transitionSpec = {
                        motionPageTransform(
                            forward = targetState.size > initialState.size,
                            reduceMotion = reduceMotion,
                            layoutDirection = layoutDirection,
                        )
                    },
                ) { animatedStack ->
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .inactiveForMotion(animatedStack.last() != stack.last()),
                ) {
                when (animatedStack.last()) {
                    SettingsPage.ROOT -> SettingsRoot(
                        listState = rootListState,
                        onOpen = { open(SettingsPage.ROOT, it) },
                    )
                    SettingsPage.APPEARANCE -> AppearanceSettings(
                        settings = settings,
                        onOpenLanguageSettings = permissions::openLanguageSettings,
                    )
                    SettingsPage.PAGES -> PagesSettings(settings)
                    SettingsPage.LIBRARY -> LibrarySettings(
                        listState = libraryListState,
                        settings = settings,
                        trackCount = tracks.size,
                        libraryReading = libraryReading,
                        refreshing = libraryRefreshing,
                        hasHiddenTracks = hasHiddenTracks,
                        canImportAudio = canImportAudio,
                        permissions = permissions,
                        onRefreshLibrary = onRefreshLibrary,
                        onImportAudio = onImportAudio,
                        interruptedSaves = interruptedSaves,
                        onFinishInterruptedSaves = onFinishInterruptedSaves,
                        onForgetInterruptedSave = onForgetInterruptedSave,
                        onOpen = { open(SettingsPage.LIBRARY, it) },
                    )
                    SettingsPage.SOURCES -> SourcesSettings(
                        library = library,
                        onRefreshLibrary = onLibraryChanged,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.LYRICS_FOLDERS -> LyricsFoldersSettings(snackbarHostState)
                    SettingsPage.HIDDEN_TRACKS -> HiddenTracksSettings(
                        library = library,
                        onRefreshLibrary = onLibraryChanged,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.DUPLICATES -> DuplicatesSettings(
                        tracks = tracks,
                        libraryReading = libraryReading,
                        onRefreshLibrary = onLibraryChanged,
                        history = history,
                        settings = settings,
                        onHideTracks = onHideTracks,
                        onDeleteTracks = onDeleteTracks,
                        onDuplicateDataChanged = onDuplicateDataChanged,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.STATS -> ListeningStatsSettings(
                        accent = accent,
                        history = history,
                        tracks = tracks,
                        active = stack.last() == SettingsPage.STATS,
                    )
                    SettingsPage.EQUALIZER -> EqualizerSettings(equalizer, settings)
                    SettingsPage.INTELLIGENCE -> IntelligenceSettings(
                        listState = intelligenceListState,
                        settings = settings,
                        engine = engine,
                        tracks = tracks,
                        libraryReading = libraryReading,
                        onRefreshLibrary = onLibraryChanged,
                        onRetryIndexing = onRetryIndexing,
                        onRebuildAnalysis = onRebuildAnalysis,
                        permissions = permissions,
                        snackbarHostState = snackbarHostState,
                        onOpen = { open(SettingsPage.INTELLIGENCE, it) },
                    )
                    SettingsPage.INTELLIGENCE_PROBLEMS -> IntelligenceProblemsSettings(
                        engine = engine,
                        tracks = tracks,
                        libraryReading = libraryReading,
                        onRefreshLibrary = onLibraryChanged,
                        onRetryTracks = onRetryTracks,
                        onHideTrack = onHideTrack,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.SMART_EXCLUSIONS -> SmartExclusionsSettings(
                        library = library,
                        visibleTracks = tracks,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.PRIVACY -> PrivacySettings(
                        settings = settings,
                        history = history,
                        recentSearches = recentSearches,
                        onClearListeningHistory = onClearListeningHistory,
                        onClearRecentSearches = onClearRecentSearches,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.BACKUP -> BackupSettings(
                        settings = settings,
                        library = library,
                        onBackupRestored = onBackupRestored,
                        snackbarHostState = snackbarHostState,
                    )
                    SettingsPage.ABOUT -> AboutSettings(
                        listState = aboutListState,
                        snackbarHostState = snackbarHostState,
                        onOpenLicenses = { open(SettingsPage.ABOUT, SettingsPage.LICENSES) },
                    )
                    SettingsPage.LICENSES -> LicensesSettings()
                }
                }
                }
            }
            }
        }
    }
}

private fun SettingsPage.titleResource(): StringResource = when (this) {
    SettingsPage.ROOT -> Res.string.settings_title
    SettingsPage.APPEARANCE -> Res.string.settings_appearance
    SettingsPage.PAGES -> Res.string.settings_pages
    SettingsPage.LIBRARY -> Res.string.settings_library
    SettingsPage.SOURCES -> Res.string.settings_sources
    SettingsPage.LYRICS_FOLDERS -> Res.string.settings_lyrics_folders
    SettingsPage.HIDDEN_TRACKS -> Res.string.settings_hidden_tracks
    SettingsPage.DUPLICATES -> Res.string.settings_duplicates
    SettingsPage.STATS -> Res.string.settings_stats
    // The page holds the equalizer, volume normalisation and the transitions: it is named for all of them.
    SettingsPage.EQUALIZER -> Res.string.settings_sound
    SettingsPage.INTELLIGENCE -> Res.string.settings_intelligence
    SettingsPage.INTELLIGENCE_PROBLEMS -> Res.string.intelligence_problems
    SettingsPage.SMART_EXCLUSIONS -> Res.string.intelligence_manage_exclusions
    SettingsPage.PRIVACY -> Res.string.settings_privacy
    SettingsPage.BACKUP -> Res.string.settings_backup
    SettingsPage.ABOUT -> Res.string.settings_about
    SettingsPage.LICENSES -> Res.string.settings_licenses
}

@Composable
private fun SettingsRoot(
    listState: LazyListState,
    onOpen: (SettingsPage) -> Unit,
) {
    FadingLazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsCardSection(stringResource(Res.string.settings_section_preferences)) {
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_pages),
                    subtitle = stringResource(Res.string.settings_pages_subtitle),
                    onClick = { onOpen(SettingsPage.PAGES) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_appearance),
                    subtitle = stringResource(Res.string.settings_appearance_subtitle),
                    onClick = { onOpen(SettingsPage.APPEARANCE) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_sound),
                    subtitle = stringResource(Res.string.settings_sound_subtitle),
                    onClick = { onOpen(SettingsPage.EQUALIZER) },
                )
            }
        }
        item {
            SettingsCardSection(stringResource(Res.string.settings_section_music)) {
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_library),
                    subtitle = stringResource(Res.string.settings_library_subtitle),
                    onClick = { onOpen(SettingsPage.LIBRARY) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_smart_engine),
                    // Switched off, the row says so: it is where SMART is switched on again.
                    subtitle = stringResource(
                        if (LocalSmartEnabled.current) Res.string.settings_smart_engine_subtitle else Res.string.state_off,
                    ),
                    onClick = { onOpen(SettingsPage.INTELLIGENCE) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_stats),
                    subtitle = stringResource(Res.string.settings_stats_subtitle),
                    onClick = { onOpen(SettingsPage.STATS) },
                )
            }
        }
        item {
            SettingsCardSection(stringResource(Res.string.settings_section_data_support)) {
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_privacy),
                    subtitle = stringResource(Res.string.settings_privacy_subtitle),
                    onClick = { onOpen(SettingsPage.PRIVACY) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_backup),
                    subtitle = stringResource(Res.string.settings_backup_subtitle),
                    onClick = { onOpen(SettingsPage.BACKUP) },
                )
                SettingsRow(
                    horizontalPadding = 16.dp,
                    title = stringResource(Res.string.settings_about),
                    subtitle = stringResource(Res.string.settings_about_subtitle),
                    onClick = { onOpen(SettingsPage.ABOUT) },
                )
            }
        }
    }
}

@Composable
private fun AppearanceSettings(
    settings: AppSettings,
    onOpenLanguageSettings: () -> Unit,
) {
    val theme by settings.themeMode.collectAsState()
    val colorMode by settings.trackColorMode.collectAsState()
    val headerStyle by settings.pageHeaderStyle.collectAsState()
    val appearance by settings.appearance.collectAsState()
    fun update(change: Appearance.() -> Appearance) = settings.setAppearance(settings.appearance.value.change())

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_section_appearance)) {
                SettingsLabel(stringResource(Res.string.settings_theme))
                ChoiceChips(
                    values = ThemeMode.entries,
                    selected = theme,
                    label = { mode ->
                        stringResource(when (mode) {
                            ThemeMode.SYSTEM -> Res.string.theme_system
                            ThemeMode.LIGHT -> Res.string.theme_light
                            ThemeMode.DARK -> Res.string.theme_dark
                        })
                    },
                    onSelected = settings::setThemeMode,
                )
                // Black only means something on the dark scheme; a light theme hides the switch.
                if (theme != ThemeMode.LIGHT) {
                    AppearanceSwitchRow(
                        title = stringResource(Res.string.settings_pure_black),
                        body = stringResource(Res.string.settings_pure_black_body),
                        checked = appearance.pureBlack,
                        onCheckedChange = { on -> update { copy(pureBlack = on) } },
                    )
                }
                SettingsLabel(stringResource(Res.string.settings_page_header))
                ChoiceChips(
                    values = PageHeaderStyle.entries,
                    selected = headerStyle,
                    label = { style ->
                        stringResource(when (style) {
                            PageHeaderStyle.DOTS -> Res.string.settings_page_header_dots
                            PageHeaderStyle.NEIGHBOURS -> Res.string.settings_page_header_neighbours
                            PageHeaderStyle.TABS -> Res.string.settings_page_header_tabs
                            PageHeaderStyle.PILLS -> Res.string.settings_page_header_pills
                            PageHeaderStyle.MENU -> Res.string.settings_page_header_menu
                        })
                    },
                    onSelected = settings::setPageHeaderStyle,
                )
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_track_colors)) {
                ChoiceChips(
                    // Colours from the sound analysis are not offered while SMART is switched off, unless already chosen.
                    values = LocalSmartEnabled.current.let { smart ->
                        TrackColorMode.entries.filter { smart || it != TrackColorMode.SMART || colorMode == TrackColorMode.SMART }
                    },
                    selected = colorMode,
                    label = { mode ->
                        stringResource(when (mode) {
                            TrackColorMode.DYNAMIC -> Res.string.settings_color_dynamic
                            TrackColorMode.SMART -> Res.string.settings_color_smart
                            TrackColorMode.THEME -> Res.string.settings_color_theme
                            TrackColorMode.CUSTOM -> Res.string.settings_color_custom
                        })
                    },
                    onSelected = settings::setTrackColorMode,
                )
                if (colorMode == TrackColorMode.CUSTOM) {
                    AccentPalette(
                        selected = appearance.customAccent,
                        onSelect = { colour -> update { copy(customAccent = colour) } },
                    )
                }
                SettingsBody(
                    stringResource(
                        when (colorMode) {
                            TrackColorMode.DYNAMIC -> Res.string.settings_color_dynamic_body
                            TrackColorMode.SMART -> Res.string.settings_color_smart_body
                            TrackColorMode.THEME -> Res.string.settings_color_theme_body
                            TrackColorMode.CUSTOM -> Res.string.settings_color_custom_body
                        },
                    ),
                )
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_cloud)) {
                ChoiceChips(
                    values = CloudStrength.entries,
                    selected = appearance.cloud,
                    label = { strength ->
                        stringResource(when (strength) {
                            CloudStrength.OFF -> Res.string.settings_cloud_off
                            CloudStrength.SOFT -> Res.string.settings_cloud_soft
                            CloudStrength.NORMAL -> Res.string.settings_cloud_normal
                            CloudStrength.VIVID -> Res.string.settings_cloud_vivid
                        })
                    },
                    onSelected = { strength -> update { copy(cloud = strength) } },
                )
                if (appearance.cloud != CloudStrength.OFF) {
                    AppearanceSwitchRow(
                        title = stringResource(Res.string.settings_cloud_motion),
                        body = stringResource(Res.string.settings_cloud_motion_body),
                        checked = appearance.cloudMotion,
                        onCheckedChange = { on -> update { copy(cloudMotion = on) } },
                    )
                }
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_player_background)) {
                ChoiceChips(
                    values = PlayerBackground.entries,
                    selected = appearance.playerBackground,
                    label = { background ->
                        stringResource(when (background) {
                            PlayerBackground.CLOUD -> Res.string.settings_player_background_cloud
                            PlayerBackground.BLURRED_COVER -> Res.string.settings_player_background_cover
                        })
                    },
                    onSelected = { background -> update { copy(playerBackground = background) } },
                )
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_shape)) {
                ChoiceChips(
                    values = ShapeStyle.entries,
                    selected = appearance.shape,
                    label = { shape ->
                        stringResource(when (shape) {
                            ShapeStyle.ROUND -> Res.string.settings_shape_round
                            ShapeStyle.SOFT -> Res.string.settings_shape_soft
                            ShapeStyle.SHARP -> Res.string.settings_shape_sharp
                        })
                    },
                    onSelected = { shape -> update { copy(shape = shape) } },
                )
                SettingsBody(stringResource(Res.string.settings_shape_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_mini_player)) {
                ChoiceChips(
                    values = MiniPlayerStyle.entries,
                    selected = appearance.miniPlayer,
                    label = { style ->
                        stringResource(when (style) {
                            MiniPlayerStyle.CARD -> Res.string.settings_mini_player_card
                            MiniPlayerStyle.BAR -> Res.string.settings_mini_player_bar
                        })
                    },
                    onSelected = { style -> update { copy(miniPlayer = style) } },
                )
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_section_handling)) {
                AppearanceSwitchRow(
                    title = stringResource(Res.string.settings_left_handed),
                    body = stringResource(Res.string.settings_left_handed_body),
                    checked = appearance.leftHanded,
                    onCheckedChange = { on -> update { copy(leftHanded = on) } },
                )
                if (notificationFavoriteAvailable) {
                    val favorite by settings.notificationFavorite.collectAsState()
                    AppearanceSwitchRow(
                        title = stringResource(Res.string.settings_notification_favorite),
                        body = stringResource(Res.string.settings_notification_favorite_subtitle),
                        checked = favorite,
                        onCheckedChange = settings::setNotificationFavorite,
                    )
                }
                if (lockScreenPlayerAvailable) {
                    val lockPlayer by settings.lockScreenPlayer.collectAsState()
                    val lockPlayerDevice = rememberLockPlayerDevice(lockPlayer)
                    AppearanceSwitchRow(
                        title = stringResource(Res.string.settings_lock_screen_player),
                        body = stringResource(
                            if (lockPlayerDevice.access == LockPlayerAccess.Ready) {
                                Res.string.settings_lock_screen_player_subtitle_ready
                            } else {
                                Res.string.settings_lock_screen_player_subtitle
                            },
                        ),
                        checked = lockPlayer,
                        onCheckedChange = settings::setLockScreenPlayer,
                    )
                    LockPlayerAccessNotes(
                        device = lockPlayerDevice,
                        vendorNoteHidden = settings.lockPlayerVendorNoteHidden.collectAsState().value,
                        onHideVendorNote = { settings.setLockPlayerVendorNoteHidden(true) },
                        // Seen here, the launch notice would only repeat it.
                        onOverlayNoteShown = { settings.setLockPlayerOverlayNoticeShown(true) },
                    )
                }
            }
        }
        item {
            SettingsSection(title = null) {
                SettingsRow(
                    title = stringResource(Res.string.settings_language),
                    subtitle = stringResource(Res.string.settings_language_body),
                    onClick = onOpenLanguageSettings,
                )
            }
        }
    }
}

/** A setting that is on or off: the whole row toggles, the switch only shows the state. */
@Composable
private fun AppearanceSwitchRow(
    title: String,
    body: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth()
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(body, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        AppSwitch(checked = checked, onCheckedChange = null)
    }
}

/** The custom accent's ten colours; the chosen one wears a ring. */
@Composable
private fun AccentPalette(selected: Long, onSelect: (Long) -> Unit) {
    val ring = MaterialTheme.colorScheme.onSurface
    FlowRow(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 4.dp).selectableGroup(),
    ) {
        CUSTOM_ACCENT_PALETTE.forEachIndexed { index, colour ->
            val chosen = colour == selected
            val description = stringResource(Res.string.settings_accent_swatch, index + 1, CUSTOM_ACCENT_PALETTE.size)
            Box(
                modifier = Modifier.size(48.dp)
                    .selectable(selected = chosen, role = Role.RadioButton) { onSelect(colour) }
                    .semantics { contentDescription = description },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier.size(36.dp)
                        .then(if (chosen) Modifier.border(3.dp, ring, CircleShape) else Modifier)
                        .padding(if (chosen) 5.dp else 0.dp)
                        .background(Color(colour), CircleShape),
                )
            }
        }
    }
}

@Composable
private fun PagesSettings(settings: AppSettings) {
    val savedLayout by settings.pageLayout.collectAsState()
    val preferredStartPage by settings.startPage.collectAsState()
    val layout = remember(savedLayout) { savedLayout.normalized() }
    // While SMART is switched off the Map is no page: it cannot be the opening page, and it does not count as the page
    // that lets the last other one be hidden. The saved layout keeps it for the day SMART is on again.
    val smartEnabled = LocalSmartEnabled.current
    val visiblePages = remember(layout, smartEnabled) { layout.visiblePages.forSmart(smartEnabled) }
    // The page the app opens on, by the app's own rule: the chosen one while it is among the pages now shown.
    val startPage = resolveActiveBrowsePage(visiblePages, savedPageName = null, preferredStartPage = preferredStartPage)
    val reduceMotion = rememberReduceMotion()
    val listState = rememberLazyListState()
    var choosingStartPage by rememberSaveable { mutableStateOf(false) }

    ReorderableLazyList(
        identity = layout.order,
        canReorder = layout.order.size > 1,
        listState = listState,
        itemCount = layout.order.size,
        leadingItems = 1,
        onMove = { from, to ->
            val current = settings.pageLayout.value
            val next = current.reorderPageAfterDrop(layout.order, from, to)
            if (next != current) settings.setPageLayout(next)
        },
        draggedItem = { index, modifier ->
            PageOrderRow(settings, layout, visiblePages, layout.order[index], index, modifier)
        },
    ) { draggingIndex ->
        FadingLazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            item(key = "page-introduction") {
                SettingsBody(stringResource(Res.string.settings_pages_body))
                SettingsCardSection(stringResource(Res.string.settings_start_page)) {
                    SettingsRow(
                        title = stringResource(Res.string.settings_opens_on_launch),
                        subtitle = null,
                        value = stringResource(startPage.titleResource()),
                        horizontalPadding = 16.dp,
                        onClick = { choosingStartPage = true },
                    )
                }
                SettingsGroupTitle(stringResource(Res.string.settings_pages_order))
            }
            itemsIndexed(layout.order, key = { _, page -> page.name }) { position, page ->
                PageOrderRow(
                    settings, layout, visiblePages, page, position,
                    modifier = Modifier.animateItem(
                        fadeInSpec = null,
                        placementSpec = if (reduceMotion) null else tween(Motion.APPEAR_MS),
                        fadeOutSpec = null,
                    ).graphicsLayer { alpha = if (draggingIndex == position) 0f else 1f },
                )
            }
            item(key = "reset-pages") {
                SettingsSection(title = null) {
                    SettingsActionRow(
                        title = stringResource(Res.string.settings_pages_reset),
                        subtitle = stringResource(Res.string.settings_pages_reset_body),
                        enabled = layout != PageLayout() || preferredStartPage != StartPage.TRACKS,
                        onClick = {
                            settings.setPageLayout(PageLayout())
                            settings.setStartPage(StartPage.TRACKS)
                        },
                    )
                }
            }
        }
    }

    if (choosingStartPage) {
        AppAlertDialog(
            onDismissRequest = { choosingStartPage = false },
            title = { Text(stringResource(Res.string.settings_start_page)) },
            text = {
                Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                    SettingsBody(stringResource(Res.string.settings_start_page_body))
                    SingleChoiceRows(
                        values = visiblePages,
                        selected = startPage,
                        label = { stringResource(it.titleResource()) },
                        onSelected = {
                            settings.setStartPage(it)
                            choosingStartPage = false
                        },
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { choosingStartPage = false }) {
                    Text(stringResource(Res.string.action_close))
                }
            },
        )
    }
}

@Composable
private fun PageOrderRow(
    settings: AppSettings,
    layout: PageLayout,
    visiblePages: List<StartPage>,
    page: StartPage,
    position: Int,
    modifier: Modifier = Modifier,
) {
    val enabled = page in visiblePages
    // The Map is laid out from the analysis: its row cannot be switched while SMART is off.
    val needsSmart = page == StartPage.MAP && !LocalSmartEnabled.current
    val canDisable = !needsSmart && (!enabled || visiblePages.size > 1)
    val label = stringResource(page.titleResource())
    val moveUpLabel = stringResource(Res.string.settings_page_move_up, label)
    val moveDownLabel = stringResource(Res.string.settings_page_move_down, label)
    var menuOpen by remember(page) { mutableStateOf(false) }
    val shape = RoundedCornerShape(
        topStart = if (position == 0) 16.dp else 0.dp,
        topEnd = if (position == 0) 16.dp else 0.dp,
        bottomStart = if (position == layout.order.lastIndex) 16.dp else 0.dp,
        bottomEnd = if (position == layout.order.lastIndex) 16.dp else 0.dp,
    )
    Row(
        modifier = modifier.fillMaxWidth()
            .padding(horizontal = 20.dp)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .semantics {
                customActions = buildList {
                    if (position > 0) add(CustomAccessibilityAction(moveUpLabel) {
                        settings.setPageLayout(settings.pageLayout.value.movePage(page, -1)); true
                    })
                    if (position < layout.order.lastIndex) add(CustomAccessibilityAction(moveDownLabel) {
                        settings.setPageLayout(settings.pageLayout.value.movePage(page, 1)); true
                    })
                }
            }
            .toggleable(
                value = enabled,
                enabled = canDisable,
                role = Role.Switch,
                onValueChange = { show ->
                    settings.setPageLayout(settings.pageLayout.value.withPageEnabled(page, show))
                },
            )
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            IconButton(onClick = { menuOpen = true }, modifier = Modifier.size(48.dp)) {
                Icon(
                    imageVector = Icons.Rounded.DragHandle,
                    contentDescription = stringResource(Res.string.settings_reorder_page, label),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            AppDropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                AppMenuItem(
                    text = moveUpLabel,
                    icon = Icons.Rounded.ArrowUpward,
                    enabled = position > 0,
                    onClick = {
                        menuOpen = false
                        settings.setPageLayout(settings.pageLayout.value.movePage(page, -1))
                    },
                )
                AppMenuItem(
                    text = moveDownLabel,
                    icon = Icons.Rounded.ArrowDownward,
                    enabled = position < layout.order.lastIndex,
                    onClick = {
                        menuOpen = false
                        settings.setPageLayout(settings.pageLayout.value.movePage(page, 1))
                    },
                )
            }
        }
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyLarge,
                color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (!canDisable) {
                Text(
                    text = if (needsSmart) {
                        stringResource(Res.string.settings_smart_engine) + ": " + stringResource(Res.string.state_off)
                    } else {
                        stringResource(Res.string.settings_pages_last_visible)
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        AppSwitch(checked = enabled, enabled = canDisable, onCheckedChange = null)
    }
}

@Composable
private fun <T> SingleChoiceRows(
    values: List<T>,
    selected: T,
    label: @Composable (T) -> String,
    onSelected: (T) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth().selectableGroup()) {
        values.forEach { value ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .selectable(
                        selected = selected == value,
                        role = Role.RadioButton,
                        onClick = { onSelected(value) },
                    )
                    .padding(horizontal = 20.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AppRadioButton(
                    selected = selected == value,
                    onClick = null,
                )
                Text(
                    text = label(value),
                    style = MaterialTheme.typography.bodyLarge,
                    modifier = Modifier.padding(start = 12.dp),
                )
            }
        }
    }
}

@Composable
private fun <T> ChoiceChips(
    values: List<T>,
    selected: T,
    label: @Composable (T) -> String,
    onSelected: (T) -> Unit,
) {
    LazyRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        contentPadding = PaddingValues(horizontal = 20.dp),
    ) {
        items(values) { value ->
            AppChoiceChip(
                selected = selected == value,
                onClick = { onSelected(value) },
                label = label(value),
            )
        }
    }
}

@Composable
private fun LibrarySettings(
    listState: LazyListState,
    settings: AppSettings,
    trackCount: Int,
    libraryReading: LibraryReading,
    refreshing: Boolean,
    hasHiddenTracks: Boolean,
    canImportAudio: Boolean,
    permissions: AppPermissions,
    onRefreshLibrary: () -> Unit,
    onImportAudio: () -> Unit,
    interruptedSaves: List<InterruptedSave>,
    onFinishInterruptedSaves: () -> Unit,
    onForgetInterruptedSave: (InterruptedSave) -> Unit,
    onOpen: (SettingsPage) -> Unit,
) {
    val audioAccess by permissions.audioLibraryStatus.collectAsState()
    val relativePlaylistPaths by settings.relativePlaylistPaths.collectAsState()
    var forgetTarget by remember { mutableStateOf<InterruptedSave?>(null) }
    LaunchedEffect(permissions) { permissions.refresh() }

    FadingLazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.intelligence_section_status)) {
                StatRow(
                    label = stringResource(Res.string.settings_library_count),
                    value = libraryNotRead(libraryReading) ?: run {
                        pluralStringResource(Res.plurals.count_tracks, trackCount, trackCount)
                    },
                )
                StatRow(
                    label = stringResource(Res.string.settings_audio_access),
                    value = audioAccessLabel(audioAccess),
                )
                if (
                    audioAccess == AppPermissionStatus.DENIED ||
                    audioAccess == AppPermissionStatus.NOT_DETERMINED
                ) {
                    // The app's own page asks, or after a refusal for good names the way through the system's settings.
                    val asks = emptyLibraryOffersAccess(permissions.canRequestAudioAccess, audioAccess)
                    SettingsActionRow(
                        title = stringResource(if (asks) Res.string.permission_grant else Res.string.permission_open_settings),
                        subtitle = stringResource(
                            if (asks) Res.string.permission_audio_rationale else Res.string.permission_audio_settings_rationale,
                        ),
                        onClick = if (asks) permissions::requestAudioAccess else permissions::openAppSettings,
                    )
                }
            }
        }
        if (interruptedSaves.isNotEmpty()) {
            item {
                SettingsSection(stringResource(Res.string.settings_interrupted_saves)) {
                    SettingsBody(
                        pluralStringResource(
                            Res.plurals.settings_interrupted_saves_body,
                            interruptedSaves.size,
                            interruptedSaves.size,
                        ),
                    )
                    SettingsActionRow(
                        title = stringResource(Res.string.settings_interrupted_finish),
                        subtitle = null,
                        onClick = onFinishInterruptedSaves,
                    )
                    interruptedSaves.forEach { save ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    save.label ?: stringResource(Res.string.track_untitled),
                                    style = MaterialTheme.typography.bodyLarge.metadata(),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (save.missing) {
                                    Text(
                                        stringResource(Res.string.tag_problem_missing),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                if (save.underRepair) {
                                    Text(
                                        stringResource(Res.string.settings_interrupted_being_repaired),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            // A file under repair only after Finish failed: Finish is its way back.
                            if (save.forgettable) {
                                TextButton(onClick = { forgetTarget = save }) {
                                    Text(stringResource(Res.string.settings_interrupted_forget))
                                }
                            }
                        }
                    }
                }
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_section_library)) {
                SettingsActionRow(
                    title = stringResource(Res.string.settings_library_refresh),
                    subtitle = stringResource(
                        if (refreshing) {
                            Res.string.settings_library_refreshing
                        } else {
                            Res.string.settings_library_refresh_body
                        },
                    ),
                    // Not held back while the library has not been read yet: after a first scan that failed this row is
                    // the retry.
                    enabled = !refreshing,
                    onClick = onRefreshLibrary,
                )
                if (canImportAudio) {
                    SettingsActionRow(
                        title = stringResource(Res.string.settings_library_import),
                        subtitle = stringResource(Res.string.settings_library_import_body),
                        enabled = libraryReading == LibraryReading.DONE,
                        onClick = onImportAudio,
                    )
                }
                VideoAudioImportRow(enabled = libraryReading == LibraryReading.DONE)
                SettingsRow(
                    title = stringResource(Res.string.settings_sources),
                    subtitle = stringResource(Res.string.settings_sources_body),
                    onClick = { onOpen(SettingsPage.SOURCES) },
                )
                if (lyricsFoldersNeedGrants) {
                    SettingsRow(
                        title = stringResource(Res.string.settings_lyrics_folders),
                        subtitle = stringResource(Res.string.settings_lyrics_folders_body),
                        onClick = { onOpen(SettingsPage.LYRICS_FOLDERS) },
                    )
                }
                SettingsRow(
                    title = stringResource(Res.string.settings_hidden_tracks),
                    subtitle = stringResource(
                        if (hasHiddenTracks) {
                            Res.string.settings_hidden_tracks_body
                        } else {
                            Res.string.settings_hidden_tracks_empty
                        },
                    ),
                    onClick = { onOpen(SettingsPage.HIDDEN_TRACKS) },
                )
                // The finder compares tracks by the sound analysis: without it, it would call every track unique.
                if (LocalSmartEnabled.current) SettingsRow(
                    title = stringResource(Res.string.settings_duplicates),
                    subtitle = stringResource(Res.string.settings_duplicates_body),
                    onClick = { onOpen(SettingsPage.DUPLICATES) },
                )
            }
        }
        if (relativePlaylistPathsAvailable) {
            // Export and import live on each playlist; how an export names its tracks is a
            // standing choice, so it sits here beside the rest of the library's file handling.
            item {
                SettingsSection(stringResource(Res.string.tab_playlists)) {
                    SettingsSwitchRow(
                        title = stringResource(Res.string.settings_playlist_relative_paths),
                        subtitle = stringResource(Res.string.settings_playlist_relative_paths_body),
                        checked = relativePlaylistPaths,
                        enabled = true,
                        onCheckedChange = settings::setRelativePlaylistPaths,
                    )
                }
            }
        }
    }

    forgetTarget?.let { save ->
        AppAlertDialog(
            onDismissRequest = { forgetTarget = null },
            title = { Text(stringResource(Res.string.settings_interrupted_forget_title)) },
            text = {
                DialogText(
                    stringResource(
                        // Mid-replace the file holds part old bytes, part new: it may not play at all.
                        if (save.underRepair) {
                            Res.string.settings_interrupted_forget_damaged_body
                        } else {
                            Res.string.settings_interrupted_forget_body
                        },
                    ),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { forgetTarget = null; onForgetInterruptedSave(save) },
                    colors = if (save.underRepair) {
                        ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)
                    } else {
                        ButtonDefaults.textButtonColors()
                    },
                ) {
                    Text(stringResource(Res.string.settings_interrupted_forget))
                }
            },
            dismissButton = {
                TextButton(onClick = { forgetTarget = null }) { Text(stringResource(Res.string.action_cancel)) }
            },
        )
    }
}

/** As [audioAccessLabel], in the words' plural form; [AppPermissionStatus.NOT_REQUIRED] shows no row. */
@Composable
private fun notificationsLabel(status: AppPermissionStatus): String = stringResource(
    when (status) {
        AppPermissionStatus.GRANTED, AppPermissionStatus.NOT_REQUIRED -> Res.string.intelligence_notifications_allowed
        AppPermissionStatus.DENIED -> Res.string.intelligence_notifications_blocked
        AppPermissionStatus.NOT_DETERMINED -> Res.string.intelligence_notifications_not_requested
    },
)

@Composable
private fun audioAccessLabel(status: AppPermissionStatus): String = stringResource(
    when (status) {
        AppPermissionStatus.GRANTED -> Res.string.settings_audio_access_allowed
        AppPermissionStatus.DENIED -> Res.string.settings_audio_access_blocked
        AppPermissionStatus.NOT_DETERMINED -> Res.string.settings_audio_access_not_requested
        AppPermissionStatus.NOT_REQUIRED -> Res.string.settings_audio_access_not_required
    },
)

@Composable
private fun SourcesSettings(
    library: MusicLibrary,
    onRefreshLibrary: () -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    var sources by remember { mutableStateOf<List<LibrarySource>?>(null) }
    var loadFailed by remember { mutableStateOf(false) }
    var changingSourceId by remember { mutableStateOf<String?>(null) }
    val failureMessage = stringResource(Res.string.settings_library_manage_failed)

    suspend fun loadSources() {
        try {
            sources = library.sources()
            loadFailed = false
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            loadFailed = true
        }
    }

    LaunchedEffect(library) { loadSources() }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_sources)) {
                SettingsBody(stringResource(Res.string.settings_sources_body))
                when {
                    sources == null && !loadFailed -> AppLinearProgress(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                    loadFailed -> SettingsActionRow(
                        title = stringResource(Res.string.action_retry),
                        subtitle = failureMessage,
                        onClick = {
                            sources = null
                            loadFailed = false
                            scope.launch { loadSources() }
                        },
                    )
                    sources.orEmpty().isEmpty() -> SettingsBody(
                        stringResource(Res.string.settings_sources_empty),
                    )
                }
            }
        }
        items(
            items = sources.orEmpty(),
            key = LibrarySource::id,
        ) { source ->
            SourceSwitchRow(
                source = source,
                enabled = changingSourceId == null && source.canToggle,
                onCheckedChange = { enabled ->
                    scope.launch {
                        snackbarHostState.showAfterBusy({ changingSourceId = if (it) source.id else null }, failureMessage) {
                            // To its end: left half-way, the folder was switched on storage and the library
                            // on screen was never read again.
                            runToTheEnd {
                                library.setSourceEnabled(source.id, enabled)
                                sources = library.sources()
                                onRefreshLibrary()
                            }
                            null
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun SourceSwitchRow(
    source: LibrarySource,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(
                value = source.enabled,
                enabled = enabled,
                role = Role.Switch,
                onValueChange = onCheckedChange,
            )
            .padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 16.dp)) {
            Text(
                text = when {
                    !source.name.isNullOrBlank() -> source.name.orEmpty()
                    source.id == IOS_MUSIC_LIBRARY_SOURCE_ID -> stringResource(
                        Res.string.settings_source_music_library,
                    )
                    else -> stringResource(Res.string.settings_source_unnamed)
                },
                style = MaterialTheme.typography.bodyLarge,
            )
            Text(
                text = pluralStringResource(
                    Res.plurals.count_tracks,
                    source.trackCount,
                    source.trackCount,
                ),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        AppSwitch(
            checked = source.enabled,
            enabled = enabled,
            onCheckedChange = null,
        )
    }
}

/**
 * Android 10+ only: the folders whose `.lrc` files the lyrics reader may open. Each is granted
 * once through the system folder picker; removing one gives its access back to the system.
 */
@Composable
private fun LyricsFoldersSettings(snackbarHostState: SnackbarHostState) {
    val scope = rememberCoroutineScope()
    val refusedMessage = stringResource(Res.string.settings_lyrics_folders_failed)
    val controls = rememberLyricsFolderControls(
        onRefused = { scope.launch { snackbarHostState.showSnackbar(refusedMessage) } },
    )

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_lyrics_folders)) {
                SettingsBody(stringResource(Res.string.settings_lyrics_folders_body))
                SettingsActionRow(
                    title = stringResource(Res.string.settings_lyrics_folders_add),
                    subtitle = null,
                    onClick = controls.add,
                )
            }
        }
        items(items = controls.folders, key = LyricsFolder::id) { folder ->
            LyricsFolderRow(folder = folder, onRemove = { controls.remove(folder) })
        }
    }
}

@Composable
private fun LyricsFolderRow(folder: LyricsFolder, onRemove: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = folder.label,
            style = MaterialTheme.typography.bodyLarge.metadata(),
            modifier = Modifier.weight(1f).padding(end = 12.dp),
        )
        TextButton(onClick = onRemove) {
            Text(stringResource(Res.string.settings_lyrics_folders_remove))
        }
    }
}

@Composable
private fun HiddenTracksSettings(
    library: MusicLibrary,
    onRefreshLibrary: () -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    var hiddenTracks by remember { mutableStateOf<List<TrackDescriptor>?>(null) }
    var loadFailed by remember { mutableStateOf(false) }
    var restoringTrackId by remember { mutableStateOf<String?>(null) }
    // Asked first, as "Clear exclusions" is: the row is the first on the page, above the track the listener came
    // to bring back, and what it undoes (every hidden track, every merged copy) comes back only from a backup.
    var confirmRestoreAll by remember { mutableStateOf(false) }
    val failureMessage = stringResource(Res.string.settings_library_manage_failed)

    suspend fun loadHiddenTracks() {
        try {
            hiddenTracks = library.hiddenTracks()
            loadFailed = false
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            loadFailed = true
        }
    }

    LaunchedEffect(library) { loadHiddenTracks() }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_hidden_tracks)) {
                SettingsBody(stringResource(Res.string.settings_hidden_tracks_body))
                when {
                    hiddenTracks == null && !loadFailed -> AppLinearProgress(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                    loadFailed -> SettingsActionRow(
                        title = stringResource(Res.string.action_retry),
                        subtitle = failureMessage,
                        onClick = {
                            hiddenTracks = null
                            loadFailed = false
                            scope.launch { loadHiddenTracks() }
                        },
                    )
                    hiddenTracks.orEmpty().isEmpty() -> SettingsBody(
                        stringResource(Res.string.settings_hidden_tracks_empty),
                    )
                    else -> SettingsActionRow(
                        title = stringResource(Res.string.settings_restore_all),
                        subtitle = stringResource(Res.string.settings_library_restore_body),
                        enabled = restoringTrackId == null,
                        onClick = { confirmRestoreAll = true },
                    )
                }
            }
            if (confirmRestoreAll) {
                ConfirmSettingsAction(
                    title = stringResource(Res.string.settings_restore_all),
                    body = stringResource(Res.string.settings_library_restore_body),
                    confirmLabel = stringResource(Res.string.settings_restore),
                    onConfirm = {
                        confirmRestoreAll = false
                        if (restoringTrackId == null) {
                            scope.launch {
                                snackbarHostState.showAfterBusy(
                                    { restoringTrackId = if (it) RESTORE_ALL_OPERATION_ID else null }, failureMessage,
                                ) {
                                    runToTheEnd {
                                        library.unhideAll()
                                        hiddenTracks = emptyList()
                                        onRefreshLibrary()
                                    }
                                    null
                                }
                            }
                        }
                    },
                    onDismiss = { confirmRestoreAll = false },
                )
            }
        }
        items(
            items = hiddenTracks.orEmpty(),
            key = { it.id.value },
        ) { track ->
            HiddenTrackRow(
                track = track,
                enabled = restoringTrackId == null,
                onRestore = {
                    scope.launch {
                        snackbarHostState.showAfterBusy({ restoringTrackId = if (it) track.id.value else null }, failureMessage) {
                            runToTheEnd {
                                library.unhide(track.id)
                                hiddenTracks = hiddenTracks.orEmpty().filterNot { it.id == track.id }
                                onRefreshLibrary()
                            }
                            null
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun HiddenTrackRow(
    track: TrackDescriptor,
    enabled: Boolean,
    onRestore: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                text = track.title ?: stringResource(Res.string.track_untitled),
                style = MaterialTheme.typography.bodyLarge.metadata(),
            )
            Text(
                text = track.artist ?: stringResource(Res.string.track_unknown_artist),
                style = MaterialTheme.typography.bodySmall.metadata(),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        TextButton(onClick = onRestore, enabled = enabled) {
            Text(stringResource(Res.string.settings_restore))
        }
    }
}

// --------------------------------------------------------------- intelligence

/** SMART's artist-variety setting: a slider over [ARTIST_VARIETY_PENALTIES], the current level named on the right. */
@Composable
private fun ArtistVarietyRow(level: Int, onLevel: (Int) -> Unit) {
    val names = listOf(
        Res.string.intelligence_artist_variety_free,
        Res.string.intelligence_artist_variety_low,
        Res.string.intelligence_artist_variety_balanced,
        Res.string.intelligence_artist_variety_high,
        Res.string.intelligence_artist_variety_max,
    )
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = stringResource(Res.string.intelligence_artist_variety),
                    style = MaterialTheme.typography.bodyLarge,
                )
                Text(
                    text = stringResource(Res.string.intelligence_artist_variety_body),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            // The value's box is as wide as the longest level name in this locale and font size, so moving the
            // slider never changes how the title and description wrap.
            Box(contentAlignment = Alignment.CenterEnd) {
                names.forEach { name ->
                    Text(
                        text = stringResource(name),
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.alpha(0f).clearAndSetSemantics {},
                    )
                }
                Text(
                    text = stringResource(names[sanitizeArtistVariety(level)]),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        AppSlider(
            value = sanitizeArtistVariety(level).toFloat(),
            onValueChange = { onLevel(it.roundToInt()) },
            valueRange = 0f..ARTIST_VARIETY_PENALTIES.lastIndex.toFloat(),
            steps = ARTIST_VARIETY_PENALTIES.size - 2,
            // Named, and valued by the level's own name: it read a percentage.
            modifier = Modifier.named(
                stringResource(Res.string.intelligence_artist_variety),
                stringResource(names[sanitizeArtistVariety(level)]),
            ),
        )
    }
}

@Composable
private fun IntelligenceSettings(
    listState: LazyListState,
    settings: AppSettings,
    engine: SimilarityEngine,
    tracks: List<TrackDescriptor>,
    libraryReading: LibraryReading,
    onRefreshLibrary: () -> Unit,
    onRetryIndexing: () -> Unit,
    onRebuildAnalysis: suspend () -> Unit,
    permissions: AppPermissions,
    snackbarHostState: SnackbarHostState,
    onOpen: (SettingsPage) -> Unit,
) {
    val libraryLoading = libraryReading != LibraryReading.DONE
    val scope = rememberCoroutineScope()
    val state by engine.state.collectAsState()
    val indexing by AppGraph.automaticIndexing.collectAsState()
    val queueLength by settings.smartQueueLength.collectAsState()
    val artistVariety by settings.artistVariety.collectAsState()
    val includeNoveltyMixes by settings.includeNoveltyMixes.collectAsState()
    val learnFromHabits by settings.learnFromHabits.collectAsState()
    val smartEnabled by settings.smartEnabled.collectAsState()
    val smartLogExported = stringResource(Res.string.intelligence_smart_log_exported)
    val smartLogFailed = stringResource(Res.string.intelligence_smart_log_failed)
    // Product checks only: the impression log as a text file the listener saves where they choose.
    val smartLogExchange = rememberLocalBackupFileExchange(
        exportMimeType = "text/plain",
        onExportResult = { result ->
            when (result) {
                is LocalBackupFileResult.Success -> scope.launch { snackbarHostState.showSnackbar(smartLogExported) }
                is LocalBackupFileResult.Failure -> scope.launch { snackbarHostState.showSnackbar(smartLogFailed) }
                LocalBackupFileResult.Cancelled -> Unit
            }
        },
        onImportResult = {},
    )
    val notificationStatus by permissions.notificationStatus.collectAsState()
    val ids = remember(tracks) { tracks.map(TrackDescriptor::id) }
    val indexingMatchesLibrary = indexing.trackIds == ids
    val synchronized = !libraryLoading &&
        (tracks.isEmpty() || (indexingMatchesLibrary && indexing.metadataReady))
    val fingerprintTarget = remember(tracks) { tracks.count { it.audioUri != null } }
    val indexed = if (synchronized) {
        ((state as? EngineState.Ready)?.indexedCount ?: 0).coerceIn(0, fingerprintTarget)
    } else {
        0
    }
    val actionableFailures = remember(indexing.failures, tracks) {
        actionableIndexingFailures(indexing.failures, tracks)
    }
    val failures = if (!libraryLoading && indexingMatchesLibrary) {
        actionableFailures
    } else {
        emptyMap()
    }
    val done = if (indexingMatchesLibrary) indexing.done.coerceIn(0, tracks.size) else 0
    val stall = rememberAnalysisStall(engine, indexing)
    // The request belongs to this composition; restoring its old busy flag cannot restore its job.
    var rebuilding by remember { mutableStateOf(false) }
    var confirmRebuild by rememberSaveable { mutableStateOf(false) }
    var confirmRetryContinue by rememberSaveable { mutableStateOf(false) }
    val operationFailed = stringResource(Res.string.settings_library_manage_failed)
    val userPaused by AppGraph.analysisUserPaused.collectAsState()
    // Stopped by the user's Pause: Continue is the way on, never "Retry".
    val pausedByUser = !indexing.running && indexingMatchesLibrary && !indexing.complete &&
        indexing.stopReason == AnalysisStopReason.USER
    val retry: () -> Unit = { if (userPaused) confirmRetryContinue = true else onRetryIndexing() }

    FadingLazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        // The master switch. Off, the app is a plain player: SMART is no play mode, nothing starts it, and the library
        // is not analysed, so nothing below applies and none of it is shown.
        item {
            SettingsSection(title = null) {
                SettingsSwitchRow(
                    title = stringResource(Res.string.settings_smart_enabled),
                    subtitle = stringResource(Res.string.settings_smart_enabled_body),
                    checked = smartEnabled,
                    enabled = true,
                    onCheckedChange = AppGraph::setSmartEnabled,
                )
            }
        }
        if (smartEnabled) item {
            SettingsSection(stringResource(Res.string.intelligence_section_status)) {
                StatRow(
                    stringResource(Res.string.intelligence_engine),
                    libraryNotRead(libraryReading) ?: if (!synchronized && indexing.running) {
                        stringResource(Res.string.intelligence_syncing)
                    } else {
                        describeEngineState(state)
                    },
                )
                StatRow(
                    label = stringResource(Res.string.intelligence_library),
                    value = libraryNotRead(libraryReading) ?: run {
                        pluralStringResource(Res.plurals.count_tracks, tracks.size, tracks.size)
                    },
                )
                StatRow(
                    label = stringResource(Res.string.intelligence_fingerprints),
                    value = libraryNotRead(libraryReading) ?: if (fingerprintTarget == 0) {
                        "—"
                    } else if (!synchronized) {
                        stringResource(Res.string.intelligence_syncing)
                    } else {
                        stringResource(Res.string.intelligence_indexed_of, indexed, fingerprintTarget)
                    },
                )
                if (libraryReading == LibraryReading.FAILED) LibraryReadFailed(onRefreshLibrary)
                // Shown once the pass has counted what is already analysed, never as a "0 of N" first.
                if (!libraryLoading && indexing.running && indexing.progressKnown && tracks.isNotEmpty()) {
                    AppLinearProgress(
                        progress = { done.toFloat() / tracks.size },
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                    )
                    val phase = indexing.phase
                    Text(
                        // A waiting pass shows why, with no ETA and no frozen progress claim.
                        text = if (phase != null) {
                            analysisPhaseText(phase)
                        } else {
                            stringResource(
                                Res.string.intelligence_analysis_progress,
                                done,
                                tracks.size,
                            )
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                    )
                    if (stall != null) {
                        Text(
                            text = analysisStallText(stall, tracks),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                            modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                        )
                    }
                    if (indexing.tooLarge) {
                        Text(
                            text = stringResource(Res.string.analysis_too_large),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                        )
                    }
                    // Only where it acts: an audio pass under the state table, not yet pausing.
                    if (indexing.pausable && phase != AnalysisPhase.PAUSING && !userPaused) {
                        OutlinedButton(
                            onClick = AppGraph::pauseAutomaticIndexing,
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                        ) {
                            Text(stringResource(Res.string.analysis_action_pause))
                        }
                    }
                }
                if (!libraryLoading && pausedByUser && tracks.isNotEmpty()) {
                    // The count only once the pass has counted: never "0 of N" right after a cold start while paused.
                    if (indexing.progressKnown) {
                        Text(
                            text = stringResource(Res.string.analysis_paused_by_you, done, tracks.size),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                        )
                    }
                    Button(
                        onClick = AppGraph::continueAutomaticIndexing,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                    ) {
                        Text(stringResource(Res.string.analysis_action_continue))
                    }
                } else if (!libraryLoading && !indexing.running && !indexing.complete && indexingMatchesLibrary) {
                    when (indexing.stopReason) {
                        AnalysisStopReason.EXCEPTION -> Res.string.analysis_stopped
                        AnalysisStopReason.SHOW_FAILED, AnalysisStopReason.TIMEOUT -> Res.string.analysis_continues_now
                        else -> null
                    }?.let { text ->
                        Text(
                            text = stringResource(text),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                        )
                    }
                }
                val needsRecovery = !libraryLoading && (
                    state is EngineState.Uninitialized ||
                        state is EngineState.Failed ||
                        (
                            tracks.isNotEmpty() &&
                                !indexing.running &&
                                // A pause is continued, not retried, unless failures are listed; a pass the
                                // 6 h cap or a refused start stopped continues by itself at the next app open.
                                when {
                                    pausedByUser -> failures.isNotEmpty()
                                    !indexing.complete && indexingMatchesLibrary &&
                                        (indexing.stopReason == AnalysisStopReason.TIMEOUT ||
                                            indexing.stopReason == AnalysisStopReason.SHOW_FAILED) -> failures.isNotEmpty()
                                    else -> !indexing.complete || failures.isNotEmpty()
                                }
                            )
                    )
                if (needsRecovery) {
                    OutlinedButton(
                        onClick = retry,
                        enabled = !indexing.running && state !is EngineState.Initializing,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                    ) {
                        Text(stringResource(Res.string.intelligence_retry))
                    }
                }
            }
        }
        if (smartEnabled) item {
            SettingsSection(stringResource(Res.string.intelligence_section_recommendations)) {
                SettingsLabel(stringResource(Res.string.intelligence_queue_length))
                ChoiceChips(
                    values = SMART_QUEUE_LENGTH_OPTIONS,
                    selected = queueLength,
                    label = { length ->
                        pluralStringResource(Res.plurals.count_tracks, length, length)
                    },
                    onSelected = settings::setSmartQueueLength,
                )
                SettingsBody(stringResource(Res.string.intelligence_queue_length_body))
                ArtistVarietyRow(level = artistVariety, onLevel = settings::setArtistVariety)
                SettingsSwitchRow(
                    title = stringResource(Res.string.intelligence_learn_from_habits),
                    subtitle = stringResource(Res.string.intelligence_learn_from_habits_body),
                    checked = learnFromHabits,
                    enabled = true,
                    onCheckedChange = settings::setLearnFromHabits,
                )
                SyncPrivacyNote()
                // Product-check tools: debuggable builds only.
                if (isDebuggableBuild()) {
                    SettingsRow(
                        title = stringResource(Res.string.intelligence_smart_log_export),
                        subtitle = stringResource(Res.string.intelligence_smart_log_export_body),
                        onClick = {
                            val log = AppGraph.smartImpressionLog
                            if (log == null || smartLogExchange.inProgress) return@SettingsRow
                            smartLogExchange.exportTo(
                                { _ -> exportSmartLogText(log) },
                                "latentjam-smart-log-${io.github.nikitasud.latentjam.history.epochMillis()}.txt",
                            )
                        },
                    )
                }
                SettingsSwitchRow(
                    title = stringResource(Res.string.intelligence_include_novelty_mixes),
                    subtitle = stringResource(Res.string.intelligence_include_novelty_mixes_body),
                    checked = includeNoveltyMixes,
                    enabled = true,
                    onCheckedChange = settings::setIncludeNoveltyMixes,
                )
                SettingsRow(
                    title = stringResource(Res.string.intelligence_manage_exclusions),
                    subtitle = stringResource(Res.string.intelligence_manage_exclusions_body),
                    onClick = { onOpen(SettingsPage.SMART_EXCLUSIONS) },
                )
            }
        }
        if (smartEnabled) item {
            SettingsSection(title = null) {
                SettingsRow(
                    title = stringResource(Res.string.intelligence_problems),
                    subtitle = if (failures.isEmpty() && stall != null) {
                        analysisStallText(stall, tracks)
                    } else if (failures.isEmpty()) {
                        stringResource(Res.string.intelligence_no_problems)
                    } else {
                        stringResource(Res.string.intelligence_analysis_failed, failures.size)
                    },
                    onClick = { onOpen(SettingsPage.INTELLIGENCE_PROBLEMS) },
                )
                if (notificationStatus != AppPermissionStatus.NOT_REQUIRED) {
                    SettingsActionRow(
                        title = stringResource(Res.string.intelligence_notifications),
                        subtitle = stringResource(Res.string.intelligence_notifications_body) +
                            " · " + notificationsLabel(notificationStatus),
                        onClick = permissions::openNotificationSettings,
                    )
                }
                SettingsActionRow(
                    title = stringResource(Res.string.intelligence_rebuild),
                    subtitle = if (indexing.running && indexing.phase != null && indexing.phase != AnalysisPhase.PAUSING) {
                        stringResource(Res.string.analysis_pause_to_rebuild)
                    } else {
                        stringResource(Res.string.intelligence_rebuild_body)
                    },
                    enabled = !indexing.running && !rebuilding,
                    destructive = true,
                    onClick = { confirmRebuild = true },
                )
            }
        }
        if (smartEnabled) item {
            SettingsSection(stringResource(Res.string.intelligence_how_title)) {
                SettingsBody(stringResource(Res.string.intelligence_how_it_works))
            }
        }
    }

    if (confirmRebuild) {
        ConfirmSettingsAction(
            title = stringResource(Res.string.intelligence_rebuild),
            body = stringResource(Res.string.intelligence_rebuild_confirm),
            confirmLabel = stringResource(Res.string.intelligence_rebuild),
            onConfirm = {
                confirmRebuild = false
                scope.launch {
                    // The flag is down before the failure is shown: the notice stays for seconds.
                    snackbarHostState.showAfterBusy({ rebuilding = it }, operationFailed) {
                        onRebuildAnalysis()
                        null
                    }
                }
            },
            onDismiss = { confirmRebuild = false },
        )
    }

    if (confirmRetryContinue) {
        AlertDialog(
            onDismissRequest = { confirmRetryContinue = false },
            title = { Text(stringResource(Res.string.analysis_retry_continue_title)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmRetryContinue = false
                        AppGraph.clearAnalysisPause()
                        onRetryIndexing()
                    },
                ) { Text(stringResource(Res.string.analysis_retry_continue_yes)) }
            },
            dismissButton = {
                TextButton(
                    onClick = {
                        confirmRetryContinue = false
                        onRetryIndexing()
                    },
                ) { Text(stringResource(Res.string.analysis_retry_continue_no)) }
            },
        )
    }
}

private fun actionableIndexingFailures(
    failures: Map<TrackId, EngineError>,
    tracks: List<TrackDescriptor>,
): Map<TrackId, EngineError> {
    val byId = tracks.associateById()
    return failures.filterNot { (id, error) ->
        // Music-library providers can expose playable protected items without a file URL. Their
        // metadata still participates in search, mixes and SMART ranking, so repeatedly presenting
        // them as a broken analysis is both unactionable and misleading.
        (error is EngineError.AudioUnavailable || error is EngineError.InvalidAudio) &&
            byId[id]?.audioUri == null
    }
}

/** What stands where a number of the library's would, until it is read; null once it is. */
@Composable
private fun libraryNotRead(reading: LibraryReading): String? = when (reading) {
    LibraryReading.UNDER_WAY -> stringResource(Res.string.settings_library_loading)
    LibraryReading.FAILED -> "—"
    LibraryReading.DONE -> null
}

/** The library could not be read and nothing reads it now: said, with the way to try again. */
@Composable
private fun LibraryReadFailed(onRetry: () -> Unit) {
    SettingsBody(stringResource(Res.string.settings_library_manage_failed))
    OutlinedButton(onClick = onRetry, modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp)) {
        Text(stringResource(Res.string.action_retry))
    }
}

@Composable
private fun IntelligenceProblemsSettings(
    engine: SimilarityEngine,
    tracks: List<TrackDescriptor>,
    libraryReading: LibraryReading,
    onRefreshLibrary: () -> Unit,
    /** D3: Retry clears only the failures it is pressed for. */
    onRetryTracks: (Collection<TrackId>) -> Unit,
    onHideTrack: suspend (TrackDescriptor) -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val libraryLoading = libraryReading != LibraryReading.DONE
    val scope = rememberCoroutineScope()
    val indexing by AppGraph.automaticIndexing.collectAsState()
    val ids = remember(tracks) { tracks.map(TrackDescriptor::id) }
    val actionableFailures = remember(indexing.failures, tracks) {
        actionableIndexingFailures(indexing.failures, tracks)
    }
    val failures = if (!libraryLoading && indexing.trackIds == ids) {
        actionableFailures
    } else {
        emptyMap()
    }
    val failureEntries = remember(failures) { failures.entries.toList() }
    val byId = remember(tracks) { tracks.associateById() }
    val stall = rememberAnalysisStall(engine, indexing)
    var removing by remember { mutableStateOf<TrackId?>(null) }
    val manageFailed = stringResource(Res.string.settings_library_manage_failed)
    val removedMessage = stringResource(Res.string.snack_removed_from_latentjam)
    val userPaused by AppGraph.analysisUserPaused.collectAsState()
    // While the user's Pause holds, Retry asks whether to continue too, as on the status page.
    var confirmRetry by remember { mutableStateOf<List<TrackId>?>(null) }
    val retry: (Collection<TrackId>) -> Unit = { ids -> if (userPaused) confirmRetry = ids.toList() else onRetryTracks(ids) }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.intelligence_problems)) {
                SettingsBody(stringResource(Res.string.intelligence_problems_body))
                // Issue #27: never a frozen bar alone; say what analysis has been waiting on.
                if (stall != null) SettingsBody(analysisStallText(stall, tracks))
                // A waiting or pausing pass says why, whether or not failures are listed.
                indexing.phase?.takeIf { indexing.running }?.let { SettingsBody(analysisPhaseText(it)) }
                if (libraryReading == LibraryReading.FAILED) {
                    LibraryReadFailed(onRefreshLibrary)
                } else if (libraryLoading || (indexing.running && failures.isEmpty())) {
                    AppLinearProgress(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                } else if (failures.isEmpty()) {
                    SettingsBody(stringResource(Res.string.intelligence_no_problems))
                } else {
                    SettingsActionRow(
                        title = stringResource(Res.string.intelligence_retry),
                        subtitle = stringResource(Res.string.intelligence_analysis_failed, failures.size),
                        enabled = !indexing.running && removing == null,
                        onClick = { retry(failures.keys) },
                    )
                }
            }
        }
        items(
            items = failureEntries,
            key = { it.key.value },
        ) { (id, error) ->
            val track = byId[id]
            IndexingProblemRow(
                title = track?.title ?: stringResource(Res.string.track_untitled),
                artist = track?.artist ?: stringResource(Res.string.track_unknown_artist),
                error = error.toUserMessage(),
                canRetry = !indexing.running && removing == null,
                onRetry = { retry(listOf(id)) },
                canRemove = track != null && removing == null,
                onRemove = {
                    val target = track ?: return@IndexingProblemRow
                    scope.launch {
                        snackbarHostState.showAfterBusy({ removing = if (it) id else null }, manageFailed) {
                            onHideTrack(target)
                            removedMessage
                        }
                    }
                },
            )
        }
    }

    confirmRetry?.let { ids ->
        AlertDialog(
            onDismissRequest = { confirmRetry = null },
            title = { Text(stringResource(Res.string.analysis_retry_continue_title)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmRetry = null
                        AppGraph.clearAnalysisPause()
                        onRetryTracks(ids)
                    },
                ) { Text(stringResource(Res.string.analysis_retry_continue_yes)) }
            },
            dismissButton = {
                TextButton(
                    onClick = {
                        confirmRetry = null
                        onRetryTracks(ids)
                    },
                ) { Text(stringResource(Res.string.analysis_retry_continue_no)) }
            },
        )
    }
}

/**
 * The duplicate report: tracks whose stored audio embeddings are near-identical are the same
 * recording, unless their tags or names say they are different parts of one work ([ReleaseParts]).
 * Runs from the SMART index — no network — so the scan is a background pass of dot products; only for
 * the few pairs the audio nearly matches but the lengths do not does it read their tags and, if need
 * be, decode them for their edge silence ([findAudioDuplicates], bounded). Every group names the copy worth keeping (lossless first, then bitrate, then what the listener already loves); the
 * listener can take that verdict for every group at once, override it per group, hide or delete
 * the rest, or declare a group two different recordings, which the finder remembers.
 */
@Composable
private fun DuplicatesSettings(
    tracks: List<TrackDescriptor>,
    libraryReading: LibraryReading,
    onRefreshLibrary: () -> Unit,
    history: ListeningHistory,
    settings: AppSettings,
    onHideTracks: suspend (List<TrackDescriptor>) -> Unit,
    onDeleteTracks: (List<TrackDescriptor>) -> Unit,
    onDuplicateDataChanged: suspend () -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    var scanning by remember { mutableStateOf(true) }
    var scanProgress by remember { mutableStateOf(0f) }
    var groups by remember { mutableStateOf<List<DuplicateGroup>>(emptyList()) }
    var chosen by remember { mutableStateOf<Set<TrackId>>(emptySet()) }
    var busy by remember { mutableStateOf(false) }
    var scanFailed by remember { mutableStateOf(false) }
    var scanRevision by remember { mutableIntStateOf(0) }
    var scanGeneration by remember { mutableLongStateOf(0L) }
    var coverage by remember { mutableStateOf(DuplicateScanCoverage()) }
    // Only whether it runs: the whole state changes with every analysed chunk.
    val analysisRunning by remember { AppGraph.automaticIndexing.map { it.running } }
        .collectAsState(AppGraph.automaticIndexing.value.running)
    var analysisRanSinceScan by remember { mutableStateOf(false) }
    var pendingMerge by remember {
        mutableStateOf<List<Pair<DuplicateGroup, DuplicateCopy>>?>(null)
    }
    // Whether the open dialog came from the button for all groups, which may be down to one of them.
    var pendingRecommended by remember { mutableStateOf(false) }
    val manageFailed = stringResource(Res.string.settings_library_manage_failed)
    val removedMessage = stringResource(Res.string.snack_removed_from_latentjam)
    val mergedMessage = stringResource(Res.string.snack_duplicates_merged)
    val dismissedMessage = stringResource(Res.string.snack_duplicates_dismissed)

    LaunchedEffect(tracks, scanRevision, libraryReading) {
        // [tracks] is empty until the library is read: there is nothing to compare yet, and nothing to say of it.
        if (libraryReading != LibraryReading.DONE) return@LaunchedEffect
        val generation = scanGeneration + 1L
        scanGeneration = generation
        scanning = true
        scanProgress = 0f
        scanFailed = false
        // Results describe one exact library/index snapshot. Never leave old destructive actions
        // tappable while a replacement snapshot is being assembled.
        groups = emptyList()
        pendingMerge = null
        coverage = DuplicateScanCoverage()
        analysisRanSinceScan = AppGraph.automaticIndexing.value.running
        var showFailure = false
        try {
            var compared = DuplicateScanCoverage()
            val computed = withContext(Dispatchers.Default) {
                // Indexing may still be running; tracks without a vector sit this scan out, and the page says so.
                val vectors = AppGraph.engine.storedAudioRows(tracks)
                compared = DuplicateScanCoverage(tracks = tracks.size, analysed = vectors.size)
                val byId = tracks.associateById()
                val durations = tracks.associate { track -> track.id to track.durationMs }
                val dismissed = DuplicateDismissals.decode(settings.readDuplicateDismissalsPayload())
                // Where playback already measured a track's sound edges (normalization or smooth
                // transitions), the finder reuses them for free while the file is unchanged. Decoded
                // only when a pair needs it: most scans never do.
                val loudness by lazy { decodeTrackLoudness(settings.readTrackLoudnessPayload().orEmpty()) }
                val meter = AppGraph.loudnessMeter
                val facts = readCopyFacts(history, AppGraph.favorites, AppGraph.playlists)
                findAudioDuplicates(
                    vectors = vectors,
                    durationsMs = durations,
                    dismissed = dismissed,
                    readIds = { id -> byId[id]?.let { readTrackRecordingIds(it) } },
                    measureSoundMs = { id ->
                        val track = byId[id]
                        // The meter decodes one file at a time for the whole app: while music plays, its
                        // loudness and crossfade edges come first, and the finder keeps to stored edges.
                        if (track == null || meter == null || AppGraph.playback.state.value.isPlaying) null
                        else soundLengthMs(meter.measure(track)?.sound, track.durationMs)
                    },
                    knownSoundMs = { id ->
                        val track = byId[id]
                        loudness[id.value]
                            ?.takeIf { track != null && it.audioIdentity == track.loudnessAudioIdentity() }
                            ?.let { soundLengthMs(it.measurement.sound, track?.durationMs) }
                    },
                    parts = ReleaseParts(tracks),
                    onProgress = { scanProgress = it },
                ).map { group -> facts.describe(group.mapNotNull(byId::get)) }.filter { it.copies.size > 1 }
            }
            if (scanGeneration == generation) {
                groups = computed
                chosen = picksAfterScan(chosen, computed)
                coverage = compared
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            if (scanGeneration == generation) {
                groups = emptyList()
                scanFailed = true
                showFailure = true
            }
        } finally {
            // A cancelled predecessor must not hide a newer scan's progress indicator.
            if (scanGeneration == generation) scanning = false
        }
        if (showFailure && scanGeneration == generation) {
            snackbarHostState.showSnackbar(manageFailed)
        }
    }

    // The analysis ended with tracks this page had not compared: once more, never at every analysed track, and not
    // under an open dialog or a running merge. The picks stay, as they do over every scan.
    val deciding = pendingMerge != null || busy || duplicateMergeRunning
    LaunchedEffect(analysisRunning, coverage, deciding) {
        if (analysisRunning) analysisRanSinceScan = true
        if (coverage.scanAgain(analysisRanSinceScan, analysisRunning, deciding)) scanRevision += 1
    }

    fun survivorOf(group: DuplicateGroup): DuplicateCopy =
        chosenSurvivor(group, chosen)

    // The listener may refuse to delete the files: the groups stay listed then, and what their copies had has moved.
    suspend fun describeAnew(merges: List<Pair<DuplicateGroup, DuplicateCopy>>) {
        try {
            val facts = withContext(Dispatchers.Default) {
                readCopyFacts(AppGraph.history, AppGraph.favorites, AppGraph.playlists)
            }
            groups = groups.describedAnew(merges.mapTo(HashSet()) { it.first.key }, facts)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // The next scan of the page reads them.
        }
    }

    fun finishMerge(merges: List<Pair<DuplicateGroup, DuplicateCopy>>, delete: Boolean) {
        if (busy || duplicateMergeRunning) return
        busy = true
        duplicateMergeRunning = true
        scope.launchAtOnce {
            // The screen unlocks before the snackbar shows: showSnackbar suspends for the
            // message's whole lifetime, and the next merge must not wait for it.
            var message: String? = null
            try {
                // To its end, like hiding and restoring, but for the prompt to delete files.
                val leftAlone = AppGraph.folderSync.first {
                    mergeDuplicatesToTheEnd(
                        merges = merges,
                        deleteFiles = delete,
                        playlists = AppGraph.playlists,
                        favorites = AppGraph.favorites,
                        history = AppGraph.history,
                        onHideTracks = onHideTracks,
                        onDeleteTracks = onDeleteTracks,
                        onDataChanged = onDuplicateDataChanged,
                        onListensMoved = AppGraph::noteHistoryImported,
                        onCopiesMerged = { merged ->
                            // Each on its own: where the copies went is remembered whatever becomes of the mark.
                            runCatching { carrySmartExclusions(AppGraph.smartExclusions, merged) }
                            DuplicateMerges.rememberIn(settings, merged, deleting = delete)
                            AppGraph.folderSync.sync.renamedLocked(merged)
                        },
                        favoriteTimes = AppGraph.favoriteTimes,
                        onCopiesStay = { DuplicateMerges.stayedIn(settings, it) },
                        edits = AppGraph.libraryEdits,
                    )
                }
                if (!delete) {
                    val mergedKeys = merges.mapTo(HashSet()) { it.first.key } - leftAlone.mapTo(HashSet()) { it.key }
                    groups = groups.filterNot { it.key in mergedKeys }
                    message = mergedMessage
                } else {
                    describeAnew(merges)
                }
                // Their kept file could not be read, or is one of the copies: nothing of them was touched.
                if (leftAlone.isNotEmpty()) message = manageFailed
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                // Native deletion can reject unsupported/stale URIs or a request larger than
                // the platform permits. Report it without crashing after reference updates.
                message = manageFailed
                describeAnew(merges)
            } finally {
                busy = false
                duplicateMergeRunning = false
            }
            message?.let { snackbarHostState.showSnackbar(it) }
        }
    }

    fun dismissGroup(group: DuplicateGroup) {
        if (busy) return
        busy = true
        scope.launch {
            val message = try {
                // The verdict file is re-read and re-encoded whole; keep that off the UI thread.
                withContext(Dispatchers.Default) {
                    DuplicateDismissals.rememberIn(settings, group.copies.map { it.track.id })
                }
                groups = groups.filterNot { it.key == group.key }
                dismissedMessage
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                manageFailed
            } finally {
                busy = false
            }
            snackbarHostState.showSnackbar(message)
        }
    }

    fun hideCopy(group: DuplicateGroup, copy: DuplicateCopy) {
        if (busy) return
        busy = true
        scope.launch {
            val message = try {
                onHideTracks(listOf(copy.track))
                val remaining = group.copies.filterNot { it.track.id == copy.track.id }
                groups = groups.mapNotNull { candidate ->
                    when {
                        candidate.key != group.key -> candidate
                        remaining.size > 1 -> DuplicateGroup(remaining, recommendedCopy(remaining))
                        else -> null
                    }
                }
                removedMessage
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                manageFailed
            } finally {
                busy = false
            }
            snackbarHostState.showSnackbar(message)
        }
    }

    val extraCopies = groups.sumOf { it.copies.size - 1 }
    val reclaimable = groups.sumOf { it.reclaimableBytes(survivorOf(it).track.id) }
    val recommendedGroups = remember(groups, chosen) { recommendedMerges(groups, chosen) }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item(key = "duplicates-intro") {
            SettingsSection(title = null) {
                SettingsBody(stringResource(Res.string.settings_duplicates_body))
                when (duplicatesView(libraryReading, scanning, scanFailed, tracks.size, groups.size, coverage)) {
                    DuplicatesView.SCANNING -> {
                        SettingsBody(stringResource(Res.string.settings_duplicates_scanning))
                        AppLinearProgress(
                            progress = { scanProgress },
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 20.dp, vertical = 12.dp),
                        )
                    }
                    DuplicatesView.FAILED -> {
                        SettingsBody(manageFailed)
                        OutlinedButton(
                            onClick = {
                                if (libraryReading == LibraryReading.FAILED) onRefreshLibrary() else scanRevision += 1
                            },
                            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                        ) {
                            Text(stringResource(Res.string.action_retry))
                        }
                    }
                    DuplicatesView.NO_SONGS -> {
                        val permissions = remember { AppGraph.permissions }
                        val access by permissions.audioLibraryStatus.collectAsState()
                        // As on the empty library's own page: without access nothing was looked at.
                        val barred = emptyLibraryOffersAccess(permissions.canRequestAudioAccess, access)
                        SettingsBody(
                            stringResource(if (barred) Res.string.permission_audio_rationale else Res.string.library_empty),
                        )
                    }
                    DuplicatesView.NONE -> {
                        SettingsBody(stringResource(Res.string.settings_duplicates_empty))
                    }
                    DuplicatesView.NONE_SO_FAR -> DuplicateCoverageNote(coverage)
                    DuplicatesView.GROUPS -> {
                        if (coverage.partial) DuplicateCoverageNote(coverage)
                        Surface(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                            color = MaterialTheme.colorScheme.surfaceContainer,
                            shape = RoundedCornerShape(16.dp.corner()),
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 18.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = stringResource(
                                            Res.string.duplicates_summary_title,
                                            groups.size,
                                            stringResource(Res.string.unit_megabytes, megabytesLabel(reclaimable)),
                                        ),
                                        style = MaterialTheme.typography.titleSmall,
                                    )
                                    Text(
                                        text = stringResource(Res.string.duplicates_summary_extra, extraCopies),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                FilledTonalButton(
                                    // A group where another copy was picked is left to its own button.
                                    onClick = {
                                        pendingRecommended = true
                                        pendingMerge = recommendedGroups
                                    },
                                    enabled = !busy && !duplicateMergeRunning && recommendedGroups.isNotEmpty(),
                                    modifier = Modifier.widthIn(max = 150.dp).heightIn(min = 48.dp),
                                ) {
                                    Text(stringResource(Res.string.duplicates_keep_recommended))
                                }
                            }
                        }
                        SettingsGroupTitle(stringResource(Res.string.duplicates_groups))
                    }
                }
            }
        }
        items(items = groups, key = { "duplicate-group-${it.key}" }) { group ->
            DuplicateGroupCard(
                group = group,
                survivor = survivorOf(group),
                enabled = !busy && !duplicateMergeRunning,
                onChoose = { id -> chosen = picksAfterChoosing(chosen, group, id) },
                onKeep = { survivor ->
                    pendingRecommended = false
                    pendingMerge = listOf(group to survivor)
                },
                onDismiss = { dismissGroup(group) },
                onHideCopy = { copy -> hideCopy(group, copy) },
            )
        }
    }

    pendingMerge?.let { merges ->
        val otherCopies = merges.sumOf { (group, _) -> group.copies.size - 1 }
        // Deleting files is the irreversible choice, so every dialog starts from the safe one;
        // a listener who wants files gone says so each time.
        var deleteFiles by remember(merges) { mutableStateOf(false) }
        val canDeleteFiles = canDeleteDuplicateFiles(merges)
        AppAlertDialog(
            onDismissRequest = { pendingMerge = null },
            title = { Text(stringResource(Res.string.settings_duplicates)) },
            text = {
                Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                    if (merges.size > 1) {
                        Text(
                            text = stringResource(Res.string.duplicates_merge_all_confirm, merges.size),
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.padding(bottom = 8.dp),
                        )
                    }
                    Text(
                        text = pluralStringResource(Res.plurals.duplicates_merge_confirm_body, otherCopies, otherCopies),
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(bottom = 8.dp),
                    )
                    listOf(
                        false to Res.string.duplicates_hide_files,
                        true to Res.string.duplicates_delete_files,
                    ).filter { (delete, _) -> !delete || canDeleteFiles }.forEach { (delete, label) ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .selectable(
                                    selected = deleteFiles == delete,
                                    role = Role.RadioButton,
                                    onClick = { deleteFiles = delete },
                                ),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            AppRadioButton(selected = deleteFiles == delete, onClick = null)
                            Text(
                                text = stringResource(label),
                                style = MaterialTheme.typography.bodyMedium,
                                modifier = Modifier.padding(start = 8.dp),
                            )
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingMerge = null
                        finishMerge(merges, deleteFiles)
                    },
                ) {
                    Text(
                        stringResource(
                            if (pendingRecommended) {
                                Res.string.duplicates_keep_recommended
                            } else {
                                Res.string.duplicates_keep_selected
                            },
                        ),
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingMerge = null }) {
                    Text(stringResource(Res.string.action_cancel))
                }
            },
        )
    }
}

/** Says how many tracks the duplicate scan could compare, where it could not compare them all. */
@Composable
private fun DuplicateCoverageNote(coverage: DuplicateScanCoverage) {
    SettingsBody(stringResource(Res.string.intelligence_analysis_progress, coverage.analysed, coverage.tracks))
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DuplicateGroupCard(
    group: DuplicateGroup,
    survivor: DuplicateCopy,
    enabled: Boolean,
    onChoose: (TrackId) -> Unit,
    onKeep: (DuplicateCopy) -> Unit,
    onDismiss: () -> Unit,
    onHideCopy: (DuplicateCopy) -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 6.dp),
        shape = RoundedCornerShape(16.dp.corner()),
        color = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Column(modifier = Modifier.padding(horizontal = 18.dp, vertical = 16.dp)) {
            // Long names and paths run instead of ending in "…": telling copies apart needs all of them.
            MarqueeText(
                text = survivor.track.title ?: stringResource(Res.string.track_untitled),
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            MarqueeText(
                text = listOfNotNull(
                    survivor.track.artist,
                    stringResource(Res.string.duplicates_copy_count, group.copies.size),
                    stringResource(
                        Res.string.duplicates_reclaimable,
                        stringResource(
                            Res.string.unit_megabytes,
                            megabytesLabel(group.reclaimableBytes(survivor.track.id)),
                        ),
                    ),
                ).let { joinBidiWrapped(it) },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.fillMaxWidth().padding(top = 2.dp, bottom = 8.dp),
            )
            group.copies.forEachIndexed { index, copy ->
                if (index > 0) AppDivider()
                DuplicateCopyRow(
                    copy = copy,
                    selected = copy.track.id == survivor.track.id,
                    recommended = copy.track.id == group.recommended.track.id,
                    enabled = enabled,
                    onSelect = { onChoose(copy.track.id) },
                    onHide = { onHideCopy(copy) },
                )
            }
            FlowRow(
                modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                TextButton(onClick = onDismiss, enabled = enabled) {
                    Text(stringResource(Res.string.duplicates_not_duplicates))
                }
                Button(onClick = { onKeep(survivor) }, enabled = enabled) {
                    Text(stringResource(Res.string.duplicates_keep_selected))
                }
            }
        }
    }
}

@Composable
private fun DuplicateCopyRow(
    copy: DuplicateCopy,
    selected: Boolean,
    recommended: Boolean,
    enabled: Boolean,
    onSelect: () -> Unit,
    onHide: () -> Unit,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val facts = listOfNotNull(
        copy.format,
        copy.bitrateKbps?.let { stringResource(Res.string.duplicates_kbps, it) },
        copy.track.sizeBytes?.let { stringResource(Res.string.unit_megabytes, megabytesLabel(it)) },
    )
    // The facts line is what tells two copies of one recording apart; when the source has none,
    // the file name or folder is the next most telling thing.
    val headline = facts.takeIf { it.isNotEmpty() }?.let { joinBidiWrapped(it) }
        ?: bidiWrap(
            copy.track.fileName
                ?: copy.track.folderPath
                ?: copy.track.title
                ?: stringResource(Res.string.track_untitled),
        )
    // The whole path on its own line: the folder is usually what tells two copies apart.
    val path = listOfNotNull(
        copy.track.folderPath?.trimEnd('/')?.takeIf { it.isNotEmpty() },
        copy.track.fileName?.takeIf { facts.isNotEmpty() },
    ).takeIf { it.isNotEmpty() }?.joinToString("/")?.let { bidiWrap(it) }
    val details = listOfNotNull(
        copy.track.album,
        copy.plays.takeIf { it > 0 }?.let {
            pluralStringResource(Res.plurals.privacy_history_listens, it, it)
        },
        "♥".takeIf { copy.favorite },
    ).let { joinBidiWrapped(it) }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .selectable(
                selected = selected,
                enabled = enabled,
                role = Role.RadioButton,
                onClick = onSelect,
            )
            .heightIn(min = 48.dp)
            .padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AppRadioButton(selected = selected, onClick = null, enabled = enabled)
        Column(modifier = Modifier.weight(1f).padding(start = 4.dp, end = 4.dp)) {
            MarqueeText(
                text = headline,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.fillMaxWidth(),
            )
            if (path != null) {
                MarqueeText(
                    text = path,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (details.isNotEmpty()) {
                MarqueeText(
                    text = details,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (recommended) {
                Text(
                    text = stringResource(Res.string.duplicates_recommended),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
        }
        Box {
            IconButton(onClick = { menuOpen = true }, enabled = enabled) {
                Icon(
                    imageVector = Icons.Rounded.MoreVert,
                    contentDescription = stringResource(Res.string.duplicates_hide_copy),
                )
            }
            AppDropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                AppMenuItem(
                    text = stringResource(Res.string.duplicates_hide_copy),
                    icon = Icons.Outlined.VisibilityOff,
                    onClick = {
                        menuOpen = false
                        onHide()
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun IndexingProblemRow(
    title: String,
    artist: String,
    error: String,
    canRetry: Boolean,
    onRetry: () -> Unit,
    canRemove: Boolean,
    onRemove: () -> Unit,
) {
    // The actions sit under the text, so the title keeps the row's width in every language.
    Column(modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 10.dp, bottom = 4.dp)) {
        Text(title, style = MaterialTheme.typography.bodyLarge.metadata())
        Text(
            text = joinBidiWrapped(listOf(artist, error)),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        // Wraps under a large font or a long translation; TalkBack reads the title just before them.
        FlowRow(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            TextButton(onClick = onRetry, enabled = canRetry) {
                Text(stringResource(Res.string.action_retry))
            }
            TextButton(onClick = onRemove, enabled = canRemove) {
                Text(stringResource(Res.string.action_remove_from_latentjam))
            }
        }
    }
}

@Composable
private fun SmartExclusionsSettings(
    library: MusicLibrary,
    visibleTracks: List<TrackDescriptor>,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    val exclusions = remember { AppGraph.smartExclusions }
    val state by exclusions.state.collectAsState()
    var allTracks by remember(visibleTracks) { mutableStateOf(visibleTracks) }
    var changingKey by remember { mutableStateOf<String?>(null) }
    var confirmClear by rememberSaveable { mutableStateOf(false) }
    var loadFailed by remember { mutableStateOf(false) }
    val updateFailed = stringResource(Res.string.snack_smart_exclusion_failed)

    suspend fun loadTracks() {
        try {
            exclusions.load()
            // Also those of a folder that is switched off, and copies that stand back for another.
            allTracks = withContext(Dispatchers.Default) {
                (visibleTracks + library.hiddenTracks() + library.allKnownTracks() + library.shadowedTracks())
                    .distinctBy(TrackDescriptor::id)
            }
            loadFailed = false
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            // A corrupt exclusions file or a failing media query must offer a retry on this screen
            // instead of escaping the effect: an uncaught throwable there kills the whole app.
            loadFailed = true
        }
    }

    LaunchedEffect(library, visibleTracks) { loadTracks() }
    val byId = remember(allTracks) { allTracks.associateById() }

    fun update(key: String, action: suspend () -> Unit) {
        scope.launch {
            snackbarHostState.showAfterBusy({ changingKey = if (it) key else null }, updateFailed) {
                action()
                null
            }
        }
    }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.intelligence_manage_exclusions)) {
                SettingsBody(stringResource(Res.string.intelligence_manage_exclusions_body))
                when {
                    loadFailed -> SettingsActionRow(
                        title = stringResource(Res.string.action_retry),
                        subtitle = updateFailed,
                        onClick = {
                            loadFailed = false
                            scope.launch { loadTracks() }
                        },
                    )
                    state.trackIds.isEmpty() && state.artists.isEmpty() -> SettingsBody(
                        stringResource(Res.string.intelligence_exclusions_empty),
                    )
                    else -> SettingsActionRow(
                        title = stringResource(Res.string.intelligence_exclusions_clear),
                        subtitle = null,
                        enabled = changingKey == null,
                        destructive = true,
                        onClick = { confirmClear = true },
                    )
                }
            }
        }
        if (state.trackIds.isNotEmpty()) {
            item {
                SettingsSection(stringResource(Res.string.intelligence_excluded_tracks)) { }
            }
            // Prefixed: a track id is a bare number on Android, and an artist can be named one ("311").
            items(state.trackIds.sortedBy { SongSorting.sortKey(byId[it]?.title) }, key = { "track:${it.value}" }) { id ->
                val track = byId[id]
                ExclusionRow(
                    title = track?.title ?: stringResource(Res.string.track_untitled),
                    subtitle = track?.artist ?: stringResource(Res.string.track_unknown_artist),
                    enabled = changingKey == null,
                    onRestore = { update("track:${id.value}") { exclusions.includeTrack(id) } },
                )
            }
        }
        if (state.artists.isNotEmpty()) {
            item {
                SettingsSection(stringResource(Res.string.intelligence_excluded_artists)) { }
            }
            items(state.artists.sortedBy(SongSorting::sortKey), key = { "artist:$it" }) { artist ->
                ExclusionRow(
                    title = artist,
                    subtitle = null,
                    enabled = changingKey == null,
                    onRestore = { update("artist:$artist") { exclusions.includeArtist(artist) } },
                )
            }
        }
    }

    if (confirmClear) {
        ConfirmSettingsAction(
            title = stringResource(Res.string.intelligence_exclusions_clear),
            body = stringResource(Res.string.intelligence_manage_exclusions_body),
            onConfirm = {
                confirmClear = false
                update("all") { exclusions.clear() }
            },
            onDismiss = { confirmClear = false },
        )
    }
}

@Composable
private fun ExclusionRow(
    title: String,
    subtitle: String?,
    enabled: Boolean,
    onRestore: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge.metadata())
            subtitle?.let {
                Text(
                    text = it,
                    style = MaterialTheme.typography.bodySmall.metadata(),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        TextButton(onClick = onRestore, enabled = enabled) {
            Text(stringResource(Res.string.settings_restore))
        }
    }
}

// ------------------------------------------------------------------- backup

/** The name of a backup section, as the restore dialog lists it. */
private val LocalBackupSection.label: StringResource
    get() = when (this) {
        LocalBackupSection.SETTINGS -> Res.string.settings_title
        LocalBackupSection.PLAYLISTS -> Res.string.tab_playlists
        LocalBackupSection.FAVORITES -> Res.string.auto_playlist_favorites
        LocalBackupSection.LISTENING_HISTORY -> Res.string.privacy_listening_history
        LocalBackupSection.RECENT_SEARCHES -> Res.string.privacy_recent_searches
        LocalBackupSection.HIDDEN_TRACKS -> Res.string.settings_hidden_tracks
        LocalBackupSection.SMART_EXCLUSIONS -> Res.string.intelligence_manage_exclusions
        LocalBackupSection.DUPLICATE_DECISIONS -> Res.string.backup_section_duplicate_decisions
    }

@Composable
private fun BackupSettings(
    settings: AppSettings,
    library: MusicLibrary,
    onBackupRestored: suspend () -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    val service = remember(settings, library) {
        LocalBackupService(
            settings = settings,
            playlists = AppGraph.playlists,
            history = AppGraph.history,
            recentSearches = AppGraph.recentSearches,
            library = library,
            smartExclusions = AppGraph.smartExclusions,
            favorites = AppGraph.favorites,
            // The restore runs off the main thread; the switch is applied where the Settings toggle applies it.
            applySmartEnabled = { enabled -> withContext(Dispatchers.Main) { AppGraph.setSmartEnabled(enabled) } },
            captureOutputLevels = { AppGraph.equalizerOrNull?.exportOutputLevels() },
            restoreOutputLevels = { levels -> AppGraph.equalizerOrNull?.restoreOutputLevels(levels) },
        )
    }
    // The export job is composition-scoped, and a recreated screen must never inherit a busy flag
    // from work that was cancelled with the old screen. A restore outlives the screen it started
    // from (see restore) and the service serializes restores, so this flag may safely start clear.
    var busy by remember { mutableStateOf(false) }
    var pendingImport by remember { mutableStateOf<LocalBackupSnapshot?>(null) }
    var selectedSections by remember { mutableStateOf(LocalBackupSections()) }
    var confirmReplace by remember { mutableStateOf(false) }
    val exportSuccess = stringResource(Res.string.backup_export_success)
    val importSuccess = stringResource(Res.string.backup_import_success)
    val failedMessage = stringResource(Res.string.backup_failed)
    val invalidMessage = stringResource(Res.string.backup_invalid)
    val partialMessage = stringResource(Res.string.backup_import_partial)

    fun show(message: String) {
        scope.launch { snackbarHostState.showSnackbar(message) }
    }

    val exchange = rememberLocalBackupFileExchange(
        importsBackup = true,
        onExportResult = { result ->
            busy = false
            when (result) {
                is LocalBackupFileResult.Success -> show(exportSuccess)
                LocalBackupFileResult.Cancelled -> Unit
                is LocalBackupFileResult.Failure -> show(failedMessage)
            }
        },
        onImportResult = { result ->
            busy = false
            when (result) {
                is LocalBackupFileResult.Success -> {
                    selectedSections = LocalBackupSections()
                    pendingImport = result.value.documents.first().backup
                    if (pendingImport == null) show(invalidMessage)
                }
                LocalBackupFileResult.Cancelled -> Unit
                is LocalBackupFileResult.Failure -> show(failedMessage)
            }
        },
    )
    val controlsBusy = busy || exchange.inProgress

    fun restore(mode: LocalBackupRestoreMode) {
        val backup = pendingImport ?: return
        pendingImport = null
        confirmReplace = false
        busy = true
        scope.launch {
            // This scope dies with the screen, and a restore cancelled after it applied some
            // sections would leave them applied with no outcome message: the listener would never
            // learn that playlists or history were rewritten. A restore is one durable operation,
            // so it and its report run to completion even when Back or a dismiss closes the screen.
            withContext(NonCancellable) {
                // Lowered once, by this restore, before its message: lowered again when the message leaves, it
                // took the flag from an export or another restore started while the message was up.
                var lowered = false
                try {
                    val outcome = localBackupRestoreOutcome(
                        try {
                            Result.success(withContext(Dispatchers.Default) { AppGraph.restoring(mode) { service.restore(backup, mode, selectedSections) } })
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (failure: Throwable) {
                            Result.failure(failure)
                        },
                    )
                    // A restore that stopped part-way still wrote the sections before the failure;
                    // the app shows them as after a complete one, and the message says it stopped.
                    if (outcome.reloadApp) onBackupRestored()
                    val message = when (outcome.message) {
                        LocalBackupRestoreMessage.RESTORED -> importSuccess
                        LocalBackupRestoreMessage.RESTORED_UNMATCHED -> org.jetbrains.compose.resources.getPluralString(
                            Res.plurals.backup_import_success_unmatched,
                            outcome.unmatchedTrackReferences,
                            outcome.unmatchedTrackReferences,
                        )
                        LocalBackupRestoreMessage.PARTIAL -> partialMessage
                        LocalBackupRestoreMessage.FAILED -> failedMessage
                        LocalBackupRestoreMessage.NO_MUSIC ->
                            failedMessage + "\n" + org.jetbrains.compose.resources.getString(Res.string.library_empty)
                        LocalBackupRestoreMessage.INVALID -> invalidMessage
                    }
                    val notKept = outcome.duplicateDecisionsNotKept
                    // "Merge: Playlists, Favorites": what a replace kept of this device's, in the words of the dialog
                    // where the listener chose between the two.
                    val merged = outcome.sectionsMergedInstead.map { org.jetbrains.compose.resources.getString(it.label) }
                    val mergedNote = if (merged.isEmpty()) {
                        ""
                    } else {
                        "\n" + org.jetbrains.compose.resources.getString(Res.string.backup_merge) + ": " + merged.joinToString(", ")
                    }
                    // The flag goes down before the message comes up (see showAfterBusy): showSnackbar returns only
                    // when the message has left, and until then the progress bar ran over a finished restore.
                    busy = false
                    lowered = true
                    snackbarHostState.showSnackbar(
                        if (notKept == 0) {
                            message + mergedNote
                        } else {
                            message + mergedNote + "\n" + org.jetbrains.compose.resources.getPluralString(
                                Res.plurals.backup_import_decisions_not_kept,
                                notKept,
                                notKept,
                            )
                        },
                    )
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Throwable) {
                    if (!lowered) {
                        busy = false
                        lowered = true
                        snackbarHostState.showSnackbar(failedMessage)
                    }
                } finally {
                    if (!lowered) busy = false
                }
            }
        }
    }

    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_backup)) {
                SettingsBody(stringResource(Res.string.settings_backup_body))
                SettingsBody(stringResource(Res.string.backup_destination_warning))
                if (controlsBusy) {
                    AppLinearProgress(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                    )
                }
                SettingsActionRow(
                    title = stringResource(Res.string.backup_export),
                    subtitle = null,
                    enabled = !controlsBusy,
                    onClick = {
                        busy = true
                        scope.launch {
                            try {
                                val backup = withContext(Dispatchers.Default) { AppGraph.editingLibrary { service.capture() } }
                                exchange.export(
                                    { _, out -> LocalBackupCodec.write(backup, out) },
                                    "latentjam-backup-${epochMillis()}",
                                )
                            } catch (cancelled: CancellationException) {
                                busy = false
                                throw cancelled
                            } catch (_: Throwable) {
                                busy = false
                                snackbarHostState.showSnackbar(failedMessage)
                            }
                        }
                    },
                )
                SettingsActionRow(
                    title = stringResource(Res.string.backup_import),
                    subtitle = null,
                    enabled = !controlsBusy,
                    onClick = {
                        busy = true
                        exchange.import()
                    },
                )
            }
        }
        item { SyncSection(snackbarHostState) }
        item {
            ListenBrainzImportSection(settings = settings, library = library, snackbarHostState = snackbarHostState)
        }
    }

    if (pendingImport != null && !confirmReplace) {
        AppAlertDialog(
            onDismissRequest = { pendingImport = null },
            title = { Text(stringResource(Res.string.backup_import_title)) },
            text = {
                Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                    Text(stringResource(Res.string.backup_import_body))
                    BackupSectionChoice(
                        label = stringResource(Res.string.settings_title),
                        checked = selectedSections.settings,
                        onCheckedChange = { selectedSections = selectedSections.copy(settings = it) },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.tab_playlists),
                        checked = selectedSections.playlists,
                        onCheckedChange = { selectedSections = selectedSections.copy(playlists = it) },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.auto_playlist_favorites),
                        checked = selectedSections.favorites,
                        onCheckedChange = { selectedSections = selectedSections.copy(favorites = it) },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.privacy_listening_history),
                        checked = selectedSections.listeningHistory,
                        onCheckedChange = {
                            selectedSections = selectedSections.copy(listeningHistory = it)
                        },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.privacy_recent_searches),
                        checked = selectedSections.recentSearches,
                        onCheckedChange = {
                            selectedSections = selectedSections.copy(recentSearches = it)
                        },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.settings_hidden_tracks),
                        checked = selectedSections.hiddenTracks,
                        onCheckedChange = {
                            selectedSections = selectedSections.copy(hiddenTracks = it)
                        },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.intelligence_manage_exclusions),
                        checked = selectedSections.smartExclusions,
                        onCheckedChange = {
                            selectedSections = selectedSections.copy(smartExclusions = it)
                        },
                    )
                    BackupSectionChoice(
                        label = stringResource(Res.string.backup_section_duplicate_decisions),
                        checked = selectedSections.duplicateDecisions,
                        onCheckedChange = {
                            selectedSections = selectedSections.copy(duplicateDecisions = it)
                        },
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = { restore(LocalBackupRestoreMode.MERGE) },
                    enabled = selectedSections.hasAnySelection(),
                ) {
                    Text(stringResource(Res.string.backup_merge))
                }
            },
            dismissButton = {
                Row {
                    TextButton(onClick = { pendingImport = null }) {
                        Text(stringResource(Res.string.action_cancel))
                    }
                    TextButton(
                        onClick = { confirmReplace = true },
                        enabled = selectedSections.hasAnySelection(),
                    ) {
                        Text(
                            text = stringResource(Res.string.backup_replace),
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            },
        )
    }
    if (pendingImport != null && confirmReplace) {
        ConfirmSettingsAction(
            title = stringResource(Res.string.backup_replace),
            body = stringResource(Res.string.backup_replace_warning),
            confirmLabel = stringResource(Res.string.backup_replace),
            onConfirm = { restore(LocalBackupRestoreMode.REPLACE) },
            onDismiss = { confirmReplace = false },
        )
    }
}

@Composable
private fun BackupSectionChoice(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(
                value = checked,
                role = Role.Checkbox,
                onValueChange = onCheckedChange,
            )
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AppCheckbox(checked = checked, onCheckedChange = null)
        Text(label, modifier = Modifier.padding(start = 8.dp))
    }
}

private fun LocalBackupSections.hasAnySelection(): Boolean =
    settings || playlists || listeningHistory || recentSearches || hiddenTracks || smartExclusions ||
        favorites || duplicateDecisions

// --------------------------------------------------------------- privacy

private enum class PrivacyRecording { LISTENING, SEARCHES }

/**
 * Runs [block] to its end even when the caller is cancelled meanwhile. Clearing the listening history is several
 * writes (the log, SMART's log, the For You journal) started from a screen whose scope dies with it: leaving the
 * screen in the middle left the log deleted on disk and still read from memory, and the rest never cleared.
 */
internal suspend fun runToTheEnd(block: suspend () -> Unit): Unit = withContext(NonCancellable) { block() }

/**
 * Whether a merge of duplicates is at work. It outlives the page it was started on ([mergeDuplicatesToTheEnd]),
 * so the page's own flag does not know of it when the page is opened again: a second merge of the same copies
 * would run beside the first.
 */
private var duplicateMergeRunning by mutableStateOf(false)

@Composable
private fun PrivacySettings(
    settings: AppSettings,
    history: ListeningHistory,
    recentSearches: RecentSearches,
    onClearListeningHistory: suspend () -> Unit,
    onClearRecentSearches: suspend () -> Unit,
    snackbarHostState: SnackbarHostState,
) {
    val scope = rememberCoroutineScope()
    val saveListeningHistory by settings.saveListeningHistory.collectAsState()
    val rememberSearches by settings.rememberSearches.collectAsState()
    // The playback recorder advances this revision as soon as a finished session reaches the log.
    // Settings are an overlay over a queue that keeps playing, so without it the counters below
    // would only ever show what the log held when the screen opened.
    val historyRevision by AppGraph.historyRevision.collectAsState()
    var listens by remember { mutableStateOf<HistoryCount?>(null) }
    var searches by remember { mutableStateOf<Int?>(null) }
    var changingHistory by remember { mutableStateOf(false) }
    var changingSearches by remember { mutableStateOf(false) }
    var clearingHistory by remember { mutableStateOf(false) }
    var clearingSearches by remember { mutableStateOf(false) }
    var confirmHistory by rememberSaveable { mutableStateOf(false) }
    var confirmSearches by rememberSaveable { mutableStateOf(false) }
    var confirmDisable by rememberSaveable { mutableStateOf<PrivacyRecording?>(null) }
    val settingSaveFailed = stringResource(Res.string.privacy_setting_save_failed)
    val dataClearFailed = stringResource(Res.string.privacy_data_clear_failed)

    LaunchedEffect(history, recentSearches, historyRevision) {
        val loadedListens = try {
            HistoryCount(history.stats().values)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            // Keep the last successfully displayed count. In particular, do not turn an unreadable
            // history file into a misleading zero that enables destructive-looking controls.
            println("Privacy settings: could not load listening history count: $failure")
            null
        }
        if (loadedListens != null) listens = loadedListens

        val loadedSearches = try {
            recentSearches.recent(Int.MAX_VALUE).size
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            println("Privacy settings: could not load recent-search count: $failure")
            null
        }
        if (loadedSearches != null) searches = loadedSearches
    }

    suspend fun persist(block: suspend () -> Result<Unit>): Boolean {
        val result = try {
            block()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            Result.failure(failure)
        }
        // Launched, not awaited: the callers lower their busy flag when this returns, and a message that is
        // waited for keeps the switch disabled until it has left the screen.
        if (result.isFailure) scope.launch { snackbarHostState.showSnackbar(settingSaveFailed) }
        return result.isSuccess
    }

    suspend fun clear(block: suspend () -> Unit): Boolean = try {
        block()
        true
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        scope.launch { snackbarHostState.showSnackbar(dataClearFailed) }
        false
    }

    fun setHistoryRecording(enabled: Boolean, deleteExisting: Boolean = false) {
        scope.launch {
            changingHistory = true
            try {
                if (persist { settings.setSaveListeningHistory(enabled) } && deleteExisting) {
                    // After a clearing that failed in part the log may be empty all the same: the count is read.
                    listens = if (clear { runToTheEnd(onClearListeningHistory) }) HistoryCount.NONE else HistoryCount(history.statsOrNone().values)
                }
            } finally {
                changingHistory = false
            }
        }
    }

    fun setSearchRecording(enabled: Boolean, deleteExisting: Boolean = false) {
        scope.launch {
            changingSearches = true
            try {
                if (persist { settings.setRememberSearches(enabled) } && deleteExisting) {
                    if (clear(onClearRecentSearches)) searches = 0
                }
            } finally {
                changingSearches = false
            }
        }
    }

    fun clearHistory() {
        scope.launch {
            clearingHistory = true
            try {
                listens = if (clear { runToTheEnd(onClearListeningHistory) }) HistoryCount.NONE else HistoryCount(history.statsOrNone().values)
            } finally {
                clearingHistory = false
            }
        }
    }

    fun clearSearches() {
        scope.launch {
            clearingSearches = true
            try {
                if (clear(onClearRecentSearches)) searches = 0
            } finally {
                clearingSearches = false
            }
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        FadingLazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            item {
                SettingsSection(stringResource(Res.string.settings_section_privacy)) {
                    SettingsBody(stringResource(Res.string.privacy_local_body))
                    SyncPrivacyNote()
                }
            }
            item {
                SettingsSection(stringResource(Res.string.privacy_listening_history)) {
                    SettingsSwitchRow(
                        title = stringResource(Res.string.privacy_listening_history),
                        subtitle = stringResource(Res.string.privacy_save_history_body),
                        checked = saveListeningHistory,
                        enabled = listens != null && !changingHistory && !clearingHistory,
                        onCheckedChange = { enabled ->
                            if (!enabled && listens?.isEmpty == false) {
                                confirmDisable = PrivacyRecording.LISTENING
                            } else {
                                setHistoryRecording(enabled)
                            }
                        },
                    )
                    StatRow(
                        label = stringResource(Res.string.privacy_listening_history),
                        value = listens?.let { count ->
                            if (count.isEmpty) {
                                stringResource(Res.string.privacy_history_empty)
                            } else {
                                pluralStringResource(Res.plurals.privacy_history_listens, count.listens, count.listens)
                            }
                        } ?: "…",
                    )
                    SettingsActionRow(
                        title = stringResource(Res.string.privacy_clear_history),
                        subtitle = stringResource(Res.string.privacy_clear_history_body),
                        enabled = listens?.isEmpty == false && !clearingHistory,
                        destructive = true,
                        onClick = { confirmHistory = true },
                    )
                }
            }
            item {
                SettingsSection(stringResource(Res.string.privacy_recent_searches)) {
                    SettingsSwitchRow(
                        title = stringResource(Res.string.privacy_recent_searches),
                        subtitle = stringResource(Res.string.privacy_remember_searches_body),
                        checked = rememberSearches,
                        enabled = searches != null && !changingSearches && !clearingSearches,
                        onCheckedChange = { enabled ->
                            if (!enabled && (searches ?: 0) > 0) {
                                confirmDisable = PrivacyRecording.SEARCHES
                            } else {
                                setSearchRecording(enabled)
                            }
                        },
                    )
                    StatRow(
                        label = stringResource(Res.string.privacy_recent_searches),
                        value = searches?.toString() ?: "…",
                    )
                    SettingsActionRow(
                        title = stringResource(Res.string.privacy_clear_searches),
                        subtitle = stringResource(Res.string.privacy_clear_searches_body),
                        enabled = (searches ?: 0) > 0 && !clearingSearches,
                        destructive = true,
                        onClick = { confirmSearches = true },
                    )
                }
            }
        }

        if (confirmHistory) {
            ConfirmSettingsAction(
                title = stringResource(Res.string.privacy_clear_history),
                body = stringResource(Res.string.privacy_clear_history_confirm) + clearedHereOnlyNote(),
                onConfirm = {
                    confirmHistory = false
                    clearHistory()
                },
                onDismiss = { confirmHistory = false },
            )
        }
        if (confirmSearches) {
            ConfirmSettingsAction(
                title = stringResource(Res.string.privacy_clear_searches),
                body = stringResource(Res.string.privacy_clear_searches_confirm),
                onConfirm = {
                    confirmSearches = false
                    clearSearches()
                },
                onDismiss = { confirmSearches = false },
            )
        }
        confirmDisable?.let { target ->
            ConfirmDisableRecording(
                title = stringResource(
                    if (target == PrivacyRecording.LISTENING) {
                        Res.string.privacy_listening_history
                    } else {
                        Res.string.privacy_recent_searches
                    },
                ),
                body = stringResource(
                    if (target == PrivacyRecording.LISTENING) {
                        Res.string.privacy_disable_history_body
                    } else {
                        Res.string.privacy_disable_searches_body
                    },
                ) + if (target == PrivacyRecording.LISTENING) clearedHereOnlyNote() else "",
                onKeepExisting = {
                    confirmDisable = null
                    if (target == PrivacyRecording.LISTENING) {
                        setHistoryRecording(enabled = false)
                    } else {
                        setSearchRecording(enabled = false)
                    }
                },
                onDeleteExisting = {
                    confirmDisable = null
                    if (target == PrivacyRecording.LISTENING) {
                        setHistoryRecording(enabled = false, deleteExisting = true)
                    } else {
                        setSearchRecording(enabled = false, deleteExisting = true)
                    }
                },
                onDismiss = { confirmDisable = null },
            )
        }
    }
}

@Composable
private fun SettingsSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    /** Extra start inset for a setting nested under the one above it. */
    nestedIndent: Dp = 0.dp,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(
                value = checked,
                enabled = enabled,
                role = Role.Switch,
                onValueChange = onCheckedChange,
            )
            .padding(start = 20.dp + nestedIndent, end = 20.dp, top = 14.dp, bottom = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 16.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else 0.38f),
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                    alpha = if (enabled) 1f else 0.38f,
                ),
            )
        }
        AppSwitch(checked = checked, enabled = enabled, onCheckedChange = null)
    }
}

/** What a question about deleting the history adds while sync is on: the other devices keep theirs. */
@Composable
private fun clearedHereOnlyNote(): String =
    if (AppGraph.folderSync.place.chosen.value != null) "\n\n" + stringResource(Res.string.sync_clear_note) else ""

@Composable
private fun ConfirmDisableRecording(
    title: String,
    body: String,
    onKeepExisting: () -> Unit,
    onDeleteExisting: () -> Unit,
    onDismiss: () -> Unit,
) {
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { DialogText(body) },
        confirmButton = {
            TextButton(onClick = onDeleteExisting) {
                Text(
                    text = stringResource(Res.string.privacy_delete_existing),
                    color = MaterialTheme.colorScheme.error,
                )
            }
        },
        dismissButton = {
            Row {
                TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) }
                TextButton(onClick = onKeepExisting) {
                    Text(stringResource(Res.string.privacy_keep_existing))
                }
            }
        },
    )
}

@Composable
private fun ConfirmSettingsAction(
    title: String,
    body: String,
    confirmLabel: String? = null,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { DialogText(body) },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(confirmLabel ?: stringResource(Res.string.action_clear))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) }
        },
    )
}

// --------------------------------------------------------------- about

/**
 * Opens [address] through [open]. A device without a browser (none installed, or switched off) refuses it with an
 * exception; [showInstead] is then given the address itself, which can still be read and typed elsewhere.
 */
internal fun openLink(address: String, open: (String) -> Unit, showInstead: (String) -> Unit) {
    try {
        open(address)
    } catch (_: Exception) {
        showInstead(address)
    }
}

@Composable
private fun AboutSettings(listState: LazyListState, snackbarHostState: SnackbarHostState, onOpenLicenses: () -> Unit) {
    val uriHandler = LocalUriHandler.current
    val scope = rememberCoroutineScope()
    fun open(address: String) = openLink(address, uriHandler::openUri) { scope.launch { snackbarHostState.showSnackbar(it) } }
    val version = rememberAppVersion()
    FadingLazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(title = null) {
                // With sync on, "nothing leaves this device" is not so; the note says what does.
                if (AppGraph.folderSync.place.chosen.collectAsState().value == null) SettingsBody(stringResource(Res.string.settings_about_body))
                SyncPrivacyNote()
                version?.let {
                    StatRow(stringResource(Res.string.settings_version), it)
                }
            }
        }
        item {
            SettingsSection(title = null) {
                SettingsRow(
                    title = stringResource(Res.string.settings_licenses),
                    subtitle = stringResource(Res.string.settings_licenses_body),
                    onClick = onOpenLicenses,
                )
                SettingsActionRow(
                    title = stringResource(Res.string.settings_open_source),
                    subtitle = stringResource(Res.string.settings_open_source_body),
                    onClick = { open(SOURCE_URL) },
                )
                SettingsActionRow(
                    title = stringResource(Res.string.settings_report_issue),
                    subtitle = null,
                    onClick = { open(ISSUES_URL) },
                )
            }
        }
    }
}

@Composable
private fun LicensesSettings() {
    FadingLazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            SettingsSection(stringResource(Res.string.settings_license)) {
                SettingsBody(stringResource(Res.string.settings_license_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_license_models)) {
                SettingsBody(stringResource(Res.string.settings_license_models_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_license_text_model)) {
                SettingsBody(stringResource(Res.string.settings_license_text_model_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_license_runtime)) {
                SettingsBody(stringResource(Res.string.settings_license_runtime_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_license_aliases)) {
                SettingsBody(stringResource(Res.string.settings_license_aliases_body))
            }
        }
        item {
            SettingsSection(stringResource(Res.string.settings_license_libraries)) {
                SettingsBody(stringResource(Res.string.settings_license_libraries_body))
            }
        }
    }
}

// -------------------------------------------------------------------- pieces

@Composable
private fun SettingsGroupTitle(title: String) {
    Text(
        text = title.uppercaseForDisplay(),
        style = MaterialTheme.typography.labelSmall,
        letterSpacing = 0.4.sp,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.semantics { heading() }
            .padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 8.dp),
    )
}

@Composable
private fun SettingsCardSection(title: String, content: @Composable () -> Unit) {
    Column(modifier = Modifier.fillMaxWidth()) {
        SettingsGroupTitle(title)
        Surface(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 4.dp),
            shape = RoundedCornerShape(16.dp.corner()),
            color = MaterialTheme.colorScheme.surfaceContainer,
        ) {
            Column { content() }
        }
    }
}

@Composable
internal fun SettingsSection(title: String?, content: @Composable () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = if (title == null) 12.dp else 0.dp, bottom = 12.dp),
    ) {
        title?.let {
            Text(
                text = it,
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier
                    .semantics { heading() }
                    .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 8.dp),
            )
        }
        content()
    }
}

@Composable
private fun SettingsLabel(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodyLarge,
        modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
    )
}

@Composable
internal fun SettingsBody(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 20.dp, vertical = 6.dp),
    )
}

@Composable
private fun SettingsRow(
    title: String,
    subtitle: String?,
    onClick: () -> Unit,
    value: String? = null,
    horizontalPadding: Dp = 20.dp,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = horizontalPadding, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            subtitle?.let {
                Text(
                    text = it,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
        }
        value?.let {
            Text(
                text = it,
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 12.dp, end = 8.dp).widthIn(max = 140.dp),
            )
        }
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
internal fun SettingsActionRow(
    title: String,
    subtitle: String?,
    onClick: () -> Unit,
    enabled: Boolean = true,
    destructive: Boolean = false,
) {
    val titleColor = when {
        !enabled -> MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f)
        destructive -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.onSurface
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, color = titleColor)
            subtitle?.let {
                Text(
                    text = it,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(
                        alpha = if (enabled) 1f else 0.5f,
                    ),
                )
            }
        }
    }
}

@Composable
private fun StatRow(label: String, value: String) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { }
            .padding(horizontal = 20.dp, vertical = 6.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(0.42f),
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodyMedium,
            textAlign = TextAlign.End,
            modifier = Modifier.weight(0.58f),
        )
    }
}

@Composable
internal fun describeEngineState(state: EngineState): String = when (state) {
    is EngineState.Uninitialized -> stringResource(Res.string.engine_state_not_started)
    is EngineState.Initializing -> stringResource(Res.string.engine_state_starting)
    is EngineState.Ready -> stringResource(Res.string.engine_state_ready)
    is EngineState.Failed -> stringResource(
        Res.string.engine_state_unavailable,
        state.error.toUserMessage(),
    )
}

@Composable
private fun EngineError.toUserMessage(): String = when (this) {
    EngineError.ModelUnavailable -> stringResource(Res.string.engine_error_model_unavailable)
    EngineError.NotIndexed -> stringResource(Res.string.engine_error_not_indexed)
    is EngineError.AudioUnavailable -> stringResource(Res.string.engine_error_audio_unavailable)
    is EngineError.InvalidAudio -> stringResource(Res.string.engine_error_audio_unavailable)
    is EngineError.BackendFailure -> stringResource(Res.string.engine_error_backend)
}

private const val ROUTE_SEPARATOR = "|"

/** Settings opened straight at the equalizer; Back goes back to where it was opened from. */
internal const val SETTINGS_ROUTE_EQUALIZER = "EQUALIZER"

private const val IOS_MUSIC_LIBRARY_SOURCE_ID = "ios:music"
private const val RESTORE_ALL_OPERATION_ID = "restore-all"
private const val SOURCE_URL = "https://github.com/Nikita-sud/latentjam"
private const val ISSUES_URL = "$SOURCE_URL/issues"
