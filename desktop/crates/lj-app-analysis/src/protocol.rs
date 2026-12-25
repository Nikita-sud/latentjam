// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the app and the analysis process say to each other: one JSON object per line, the app
//! writing to the process's standard input, the process to its standard output. A line that is
//! not one of these messages is ignored (a test harness prints its own lines there).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// One track of the library as the analysis needs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobTrack {
    /// The library's key for the track (its path key).
    pub id: String,
    /// The file, as `lj_core::pathcodec` writes a path (any byte sequence survives).
    pub path: String,
    /// The length the tags or the container give, in ms.
    pub duration_ms: Option<i64>,
    /// The file's size and modification time: together the file's revision.
    pub size: u64,
    pub mtime_ms: i64,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    /// Hidden in the library: its analysis is kept, but it is not analysed.
    pub hidden: bool,
}

/// The revision a file of `size` bytes modified at `mtime_ms` is analysed under (the iOS app's
/// rule for files of its own folder, `ios-import-v1:<size>:<mtime>`): a different size or time is
/// a different file, and its sound vector is made again.
pub fn source_revision(size: u64, mtime_ms: i64) -> String {
    format!("desktop-file-v1:{size}:{mtime_ms}")
}

impl JobTrack {
    /// The scanned track `t`.
    pub fn from_track(t: &lj_core::Track, hidden: bool) -> JobTrack {
        JobTrack {
            id: t.id.0.clone(),
            path: lj_core::pathcodec::encode(&t.path),
            duration_ms: (t.duration_ms > 0).then(|| t.duration_ms.min(i64::MAX as u64) as i64),
            size: t.file_size,
            mtime_ms: t.mtime_ms,
            title: Some(t.title.clone()).filter(|s| !s.trim().is_empty()),
            artists: t.artists.clone(),
            genre: t.genre.clone(),
            year: t.year,
            hidden,
        }
    }

    /// The file's path.
    pub fn file(&self) -> Option<PathBuf> {
        lj_core::pathcodec::decode(&self.path)
    }

    /// The track as lj-analysis takes it: the artist credit as playback shows it (the artists
    /// joined with ", "), the first artist as the primary one.
    pub fn to_analysis(&self) -> lj_analysis::library::Track {
        lj_analysis::library::Track {
            id: self.id.clone(),
            path: self.file(),
            duration_ms: self.duration_ms,
            source_revision: Some(source_revision(self.size, self.mtime_ms)),
            title: self.title.clone(),
            artist: (!self.artists.is_empty()).then(|| self.artists.join(", ")),
            artists: self.artists.clone(),
            genre: self.genre.clone(),
            year: self.year,
            original_year: None,
            language: None,
        }
    }
}

/// One analysis run over the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Where the analysis files are (the app's data folder).
    pub data_dir: String,
    /// Where the models are.
    pub models_dir: String,
    /// Every scanned track, hidden ones too.
    pub tracks: Vec<JobTrack>,
    /// Which tracks not in the list are gone (the scan's reach): their rows go; rows of tracks
    /// in a folder that was away for the scan, or outside every folder, stay.
    pub prune: lj_core::ScanReach,
    /// Tracks that were being analysed when an earlier analysis process ended unexpectedly: they
    /// are analysed first, one at a time, so the next such end names one file.
    pub alone: Vec<String>,
    /// Tracks given up on (id, reason): remembered as failed until their file changes.
    pub give_up: Vec<(String, String)>,
    /// Failed tracks to try again: their remembered failure is forgotten.
    pub retry: Vec<String>,
    /// Worker threads.
    pub workers: usize,
    /// Start paused.
    pub paused: bool,
    /// Start throttled (music plays, or the computer runs on its battery).
    pub throttled: bool,
    /// Save at least this often (ms); `None`: lj-analysis' default.
    pub save_every_ms: Option<u64>,
    /// How long a window of a track may run (ms), beside what the file's size adds
    /// ([`crate::limit`]).
    pub track_limit_ms: u64,
}

/// One song SMART waits for: analysed at once, whatever else goes on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct First {
    /// As in [`Job`].
    pub data_dir: String,
    pub models_dir: String,
    pub track: JobTrack,
    pub track_limit_ms: u64,
}

/// The rows of one song as the tables hold them, each float as its bits: a decimal could come
/// back as its neighbour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rows {
    pub audio: Vec<u32>,
    pub text: Option<Vec<u32>>,
    pub sem_text: Option<Vec<u32>>,
}

/// From the app to the analysis process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToWorker {
    /// Analyse this (a job under way is cancelled first).
    Job(Box<Job>),
    /// Analyse this song now: beside a job under way, paused or not, or with none. A newer one
    /// takes the place of one that has not begun.
    First(Box<First>),
    /// Hold before the next 10-s window, or go on.
    Pause { on: bool },
    /// Narrow to one worker with a rest between windows, or widen again.
    Throttle { on: bool },
    /// Stop the job; the process waits for the next one.
    Cancel,
    /// Save what the job did so far, and say with [`FromWorker::Saved`] whether that worked.
    Save,
}

/// From the analysis process to the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromWorker {
    /// The library and the store were reconciled: `total` tracks to show, `analysed` of them
    /// have a sound vector, `failed` are remembered as failed, `to_do` need the model.
    Planned {
        total: usize,
        analysed: usize,
        failed: Vec<String>,
        to_do: usize,
        /// Rows dropped for changed or removed files.
        dropped: usize,
    },
    /// The models are being loaded (only when there is work).
    Loading,
    /// A worker starts decoding this track (written before the decoder reads a byte).
    Started { id: String },
    /// A worker is done with this track.
    Finished { id: String },
    /// This track runs past its limit; what is done is saved. The process cannot end a decoder
    /// that hangs: the app ends the process.
    Overdue { id: String },
    /// The song of a [`ToWorker::First`] is done: its rows, or why it failed, or neither (not
    /// begun, or the job was cancelled). `counted`: it was one of the job's tracks to do, and the
    /// job's [`Progress`](Self::Progress) counts it.
    First {
        id: String,
        rows: Option<Rows>,
        failed: Option<String>,
        counted: bool,
    },
    /// Counts of the pass so far.
    Progress {
        indexed: usize,
        failed: Vec<(String, String)>,
        /// Text vectors or energies are being made after the sound vectors.
        finishing: bool,
    },
    /// Something the app may want to log (a save that failed, the store unreadable).
    Note { text: String },
    /// The models could not be loaded: nothing will be analysed with this installation.
    ModelsFailed { error: String },
    /// The job ended; `cancelled` when it was stopped before its end. `complete`: another run over
    /// the same library would find nothing to do. Not so when files could not be read (their drive
    /// is away), the results could not be saved or the stored ones could not be read.
    /// `saved`: false where that is what is wrong, and the results are in this process alone.
    Done {
        cancelled: bool,
        complete: bool,
        saved: bool,
    },
    /// The answer to a [`ToWorker::Save`]: whether all that was analysed is on the disk.
    Saved { ok: bool },
    /// The process is not the build the app was started from (the program was replaced while
    /// the app ran: an update): it does nothing and ends. Its first and only message.
    OtherBuild { worker: String, app: String },
}

/// The app's [`build_identity`], given to the analysis process it starts. A process started
/// without it (by an app older than the check, or by hand) is not the app's either.
pub const APP_BUILD_ENV: &str = "LATENTJAM_ANALYSIS_APP_BUILD";

/// Which build of the program `exe` is: the version, and the file's size and modification time
/// when they can be read (two builds of one version differ there; a program replaced on disk
/// while a copy of it runs, as an update does, has a new file). Read once by the app, when it
/// makes its backend, and once by the process, at its start.
pub fn build_identity(exe: Option<&std::path::Path>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let stamp = exe.and_then(|e| std::fs::metadata(e).ok()).map(|m| {
        let mtime = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        format!("{}:{mtime}", m.len())
    });
    match stamp {
        Some(stamp) => format!("{version} {stamp}"),
        None => version.to_string(),
    }
}

/// Whether the process (`worker`, its own [`build_identity`]) may serve the app that started it
/// (`app`: the [`APP_BUILD_ENV`] it was given). The versions must be equal, and the files' too
/// where both could be read.
pub fn same_build(app: Option<&str>, worker: &str) -> bool {
    let Some(app) = app else {
        return false;
    };
    let (app_version, app_stamp) = app
        .split_once(' ')
        .map_or((app, None), |(v, s)| (v, Some(s)));
    let (own_version, own_stamp) = worker
        .split_once(' ')
        .map_or((worker, None), |(v, s)| (v, Some(s)));
    app_version == own_version
        && match (app_stamp, own_stamp) {
            (Some(a), Some(o)) => a == o,
            _ => true,
        }
}

/// One message as a line (without the line break).
pub fn encode<T: Serialize>(message: &T) -> String {
    serde_json::to_string(message).unwrap_or_default()
}

/// A line as a message; `None` for anything else.
pub fn decode<T: for<'de> Deserialize<'de>>(line: &str) -> Option<T> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_a_line_and_other_lines_are_ignored() {
        let job = Job {
            data_dir: "/d".into(),
            models_dir: "/m".into(),
            tracks: vec![JobTrack {
                id: "k".into(),
                path: lj_core::pathcodec::encode(std::path::Path::new("/music/a\nb.flac")),
                duration_ms: Some(1),
                size: 2,
                mtime_ms: 3,
                title: Some("T".into()),
                artists: vec!["A".into()],
                genre: None,
                year: Some(1999),
                hidden: false,
            }],
            prune: true.into(),
            alone: vec!["k".into()],
            give_up: vec![("x".into(), "why".into())],
            retry: vec!["y".into()],
            workers: 2,
            paused: false,
            throttled: true,
            save_every_ms: None,
            track_limit_ms: 90_000,
        };
        let line = encode(&ToWorker::Job(Box::new(job.clone())));
        assert!(!line.contains('\n'));
        assert_eq!(
            decode::<ToWorker>(&line),
            Some(ToWorker::Job(Box::new(job)))
        );
        assert_eq!(decode::<FromWorker>("running 1 test"), None);
        let done = FromWorker::Done {
            cancelled: false,
            complete: true,
            saved: true,
        };
        assert_eq!(decode::<FromWorker>(&encode(&done)), Some(done));
    }

    #[test]
    fn only_the_same_build_serves_the_app() {
        let v = env!("CARGO_PKG_VERSION");
        let own = format!("{v} 100:5");
        assert!(same_build(Some(&own), &own));
        // Another file of the same version (a program replaced while the app ran).
        assert!(!same_build(Some(&format!("{v} 100:6")), &own));
        assert!(!same_build(Some(&format!("{v} 101:5")), &own));
        // Another version.
        assert!(!same_build(Some("0.0.1 100:5"), &own));
        assert!(!same_build(Some("0.0.1"), v));
        // An app older than the check says nothing.
        assert!(!same_build(None, &own));
        // A file one of the two could not read: the version decides.
        assert!(same_build(Some(v), &own));
        assert!(same_build(Some(&own), v));
    }

    #[test]
    fn a_build_is_its_version_and_its_file() {
        let dir =
            std::env::temp_dir().join(format!("lj-app-analysis-build-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("program");
        std::fs::write(&exe, b"one").unwrap();
        let first = build_identity(Some(&exe));
        assert!(
            first.starts_with(&format!("{} 3:", env!("CARGO_PKG_VERSION"))),
            "{first}"
        );
        assert_eq!(build_identity(Some(&exe)), first);
        // Replaced by a new file, as an update does.
        std::fs::write(dir.join("new"), b"other").unwrap();
        std::fs::rename(dir.join("new"), &exe).unwrap();
        assert!(!same_build(Some(&first), &build_identity(Some(&exe))));
        assert_eq!(build_identity(None), env!("CARGO_PKG_VERSION"));
        assert_eq!(
            build_identity(Some(&dir.join("missing"))),
            env!("CARGO_PKG_VERSION")
        );
        let _ = std::fs::remove_dir_all(&dir);
        let refusal = FromWorker::OtherBuild {
            worker: "b".into(),
            app: "a".into(),
        };
        assert_eq!(decode::<FromWorker>(&encode(&refusal)), Some(refusal));
    }

    #[test]
    fn a_track_carries_its_file_revision() {
        let t = lj_core::Track {
            id: lj_core::track_key(std::path::Path::new("/m/a.mp3")),
            path: "/m/a.mp3".into(),
            title: "A".into(),
            artists: vec!["X".into(), "Y".into()],
            credit: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            original_year: None,
            genre: Some("Pop".into()),
            duration_ms: 0,
            file_size: 10,
            mtime_ms: 20,
            added_ms: 20,
        };
        let a = JobTrack::from_track(&t, false).to_analysis();
        assert_eq!(a.source_revision.as_deref(), Some("desktop-file-v1:10:20"));
        assert_eq!(a.duration_ms, None);
        assert_eq!(a.artist.as_deref(), Some("X, Y"));
        assert_eq!(a.path.as_deref(), Some(std::path::Path::new("/m/a.mp3")));
    }
}
