// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → SMART's status and tools, as the phone's SMART engine page
//! (`IntelligenceSettings`, SettingsScreens.kt): the engine's status read when the section is
//! opened and whenever the SMART service reports a change (never on a timer), "Rebuild SMART
//! analysis" behind the phone's confirmation, and the export of SMART's impression log to a file
//! the listener chooses (the phone offers it in its debuggable builds only, and so does this one:
//! [`LOG_EXPORT_SHOWN`]).

use std::path::PathBuf;

use iced::Task;
use lj_history::smart_log::{FileSmartLogStore, SmartImpressionLog};

use super::extra::{Dialog, X};
use super::{App, Message};
use crate::strings as s;

/// "Export SMART log (test)" is drawn: the phone's `isDebuggableBuild()` (SettingsScreens.kt:2168).
pub const LOG_EXPORT_SHOWN: bool = cfg!(debug_assertions);

/// What the page knows.
#[derive(Default)]
pub struct SmartPage {
    /// The SMART service's status as last read.
    pub status: lj_smart_service::SmartStatus,
    /// A rebuild runs (`rebuilding`): the row is off until it is done.
    pub rebuilding: bool,
    /// An export is being written.
    pub exporting: bool,
}

#[derive(Debug, Clone)]
pub enum Sp {
    /// Read the SMART service's status again (the section opened, or the service changed).
    Status,
    /// "Rebuild SMART analysis": ask first.
    AskRebuild,
    /// The listener confirmed.
    Rebuild,
    /// The analysis files were deleted, or not.
    Rebuilt(Result<(), String>),
    /// "Export SMART log (test)": where to.
    Export,
    ExportTo(Option<PathBuf>),
    Exported(Result<(), String>),
    /// "Include novelty mixes" (SettingsScreens.kt:2182-2188).
    NoveltyMixes(bool),
}

fn sp(p: Sp) -> Message {
    Message::X(X::Smart(p))
}

/// The file name the export offers (`latentjam-smart-log-<epoch ms>.txt`, SettingsScreens.kt:2177).
pub fn suggested_log_name(now_ms: i64) -> String {
    format!("latentjam-smart-log-{now_ms}.txt")
}

/// The log as the export writes it (`exportSmartLogText`): a header, then every line.
pub fn log_text(data_dir: &std::path::Path) -> std::io::Result<String> {
    let log = SmartImpressionLog::new(FileSmartLogStore::in_directory(data_dir));
    lj_history::smart_recorder::export_text(&log)
}

/// The phone's rule for the Rebuild row (SettingsScreens.kt:2219-2224): off while a pass runs or a
/// rebuild is under way; while a pass runs it says to pause first.
pub fn rebuild_blocked(state: &lj_app_analysis::State) -> bool {
    use lj_app_analysis::State as A;
    matches!(
        state,
        A::Syncing | A::Loading | A::Running | A::Finishing | A::WaitingBattery
    )
}

impl App {
    pub(super) fn update_smart(&mut self, p: Sp) -> Task<Message> {
        match p {
            Sp::NoveltyMixes(on) => {
                self.settings.include_novelty_mixes = on;
                self.settings.save(&self.deps.dirs.data);
                // For You's key holds the switch: the page is built again.
                self.sync_foryou()
            }
            Sp::Status => {
                self.x.smart.status = self.deps.smart.status();
                Task::none()
            }
            Sp::AskRebuild => {
                if self.x.smart.rebuilding || rebuild_blocked(&self.x.analysis.state) {
                    return Task::none();
                }
                self.x.dialog = Some(Dialog::RebuildSmart);
                Task::none()
            }
            Sp::Rebuild => {
                self.x.dialog = None;
                if self.x.smart.rebuilding {
                    return Task::none();
                }
                self.x.smart.rebuilding = true;
                let analysis = self.deps.analysis.clone();
                let smart = self.deps.smart.clone();
                super::extra::run_blocking(
                    move || {
                        let r = analysis.rebuild().map_err(|e| e.to_string());
                        // After the files are gone (also when one could not be deleted): the
                        // engine reads the stores again as the new pass fills them.
                        smart.analysis_cleared();
                        r
                    },
                    |r| sp(Sp::Rebuilt(r)),
                )
            }
            Sp::Rebuilt(r) => {
                self.x.smart.rebuilding = false;
                self.x.smart.status = self.deps.smart.status();
                match r {
                    Ok(()) => Task::none(),
                    Err(e) => {
                        eprintln!("[smart] rebuild: {e}");
                        self.show_snack(s::manage_failed().to_string())
                    }
                }
            }
            Sp::Export => {
                if self.x.smart.exporting {
                    return Task::none();
                }
                let offered = suggested_log_name(self.clock.now_ms());
                super::chooser::ask(
                    async move {
                        lj_platform::save_file(
                            s::smart_log_export(),
                            &offered,
                            s::set_smart(),
                            &["txt"],
                        )
                        .await
                    },
                    |target| sp(Sp::ExportTo(target)),
                )
            }
            Sp::ExportTo(None) => Task::none(),
            Sp::ExportTo(Some(target)) => {
                self.x.smart.exporting = true;
                let dir = self.deps.dirs.data.clone();
                super::extra::run_blocking(
                    move || {
                        log_text(&dir)
                            .and_then(|text| lj_core::atomic_file::write(&target, text.as_bytes()))
                            .map_err(|e| e.to_string())
                    },
                    |r| sp(Sp::Exported(r)),
                )
            }
            Sp::Exported(r) => {
                self.x.smart.exporting = false;
                match r {
                    Ok(()) => self.tell_result(s::smart_log_exported().to_string()),
                    Err(e) => {
                        eprintln!("[smart] the log was not exported: {e}");
                        self.tell_result(s::smart_log_failed().to_string())
                    }
                }
            }
        }
    }
}
