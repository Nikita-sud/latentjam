// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Shared builders for the ported Kotlin tests: `TrackDescriptor(id = …, title = …)` becomes
// `TrackDescriptor { title: s("…"), ..d("id") }.arc()`.

#![allow(dead_code)]

use std::sync::Arc;

use lj_library::{Track, TrackDescriptor, TrackId};

/// A descriptor with nothing but its id.
pub fn d(id: &str) -> TrackDescriptor {
    TrackDescriptor::new(id)
}

/// `Some(text)`.
pub fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

pub trait Shared {
    fn arc(self) -> Track;
}

impl Shared for TrackDescriptor {
    fn arc(self) -> Track {
        Arc::new(self)
    }
}

pub fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

pub fn ids(tracks: &[Track]) -> Vec<String> {
    tracks.iter().map(|t| t.id.0.clone()).collect()
}

pub fn titles(tracks: &[Track]) -> Vec<Option<String>> {
    tracks.iter().map(|t| t.title.clone()).collect()
}

pub fn title_strs(tracks: &[Track]) -> Vec<String> {
    tracks
        .iter()
        .map(|t| t.title.clone().unwrap_or_default())
        .collect()
}

pub fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

pub fn track_ids(values: &[&str]) -> Vec<TrackId> {
    values.iter().map(|v| TrackId::new(*v)).collect()
}

/// An in-memory `PlaylistStore` whose state the test keeps a handle on (Kotlin's `FakeStore`).
#[derive(Clone, Default)]
pub struct MemStore {
    pub lines: Arc<std::sync::Mutex<Vec<String>>>,
    pub writes: Arc<std::sync::atomic::AtomicUsize>,
    pub fail_writes: Arc<std::sync::atomic::AtomicBool>,
    pub fail_reads: Arc<std::sync::atomic::AtomicBool>,
}

impl MemStore {
    pub fn with(lines: Vec<String>) -> MemStore {
        let store = MemStore::default();
        *store.lines.lock().unwrap() = lines;
        store
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    pub fn writes(&self) -> usize {
        self.writes.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_fail_writes(&self, fail: bool) {
        self.fail_writes
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn set_fail_reads(&self, fail: bool) {
        self.fail_reads
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }
}

impl lj_library::PlaylistStore for MemStore {
    fn read(&mut self) -> std::io::Result<Vec<String>> {
        if self.fail_reads.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(std::io::Error::other("transient read"));
        }
        Ok(self.lines())
    }

    fn write(&mut self, lines: &[String]) -> std::io::Result<()> {
        if self.fail_writes.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(std::io::Error::other("disk full"));
        }
        self.writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.lines.lock().unwrap() = lines.to_vec();
        Ok(())
    }
}

/// Kotlin's `Playlist(id, name, trackIds, createdAtMs)`.
pub fn playlist(id: &str, name: &str, tracks: &[&str], created_at_ms: i64) -> lj_library::Playlist {
    let mut p = lj_library::Playlist::new(id, name, strings(tracks));
    p.created_at_ms = created_at_ms;
    p
}
