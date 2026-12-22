// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What runs a pass: the models with lj-analysis' [`Analyzer`] in the app, a fake in the tests.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lj_analysis::library::{Library, Track};
use lj_analysis::scheduler::{load_knowledge, Analyzer, Models, Options, Progress};
use lj_analysis::text::ArtistKnowledge;

/// A pass under way.
pub trait Pass: Send {
    fn pause(&self);
    fn resume(&self);
    fn set_playback_active(&self, active: bool);
    fn cancel(&self);
    /// Takes a track no worker has begun out of the pass; whether it was there.
    fn take_out(&self, id: &str) -> bool;
    fn progress(&self) -> Progress;
    fn is_finished(&self) -> bool;
    fn wait(self: Box<Self>) -> Progress;
}

impl Pass for Analyzer {
    fn pause(&self) {
        Analyzer::pause(self)
    }
    fn resume(&self) {
        Analyzer::resume(self)
    }
    fn set_playback_active(&self, active: bool) {
        Analyzer::set_playback_active(self, active)
    }
    fn cancel(&self) {
        Analyzer::cancel(self)
    }
    fn take_out(&self, id: &str) -> bool {
        Analyzer::take_out(self, id)
    }
    fn progress(&self) -> Progress {
        Analyzer::progress(self)
    }
    fn is_finished(&self) -> bool {
        Analyzer::is_finished(self)
    }
    fn wait(self: Box<Self>) -> Progress {
        Analyzer::wait(*self)
    }
}

/// What makes the vectors.
pub trait Engine {
    /// The artist knowledge the text strings use (read once, kept).
    fn knowledge(&mut self, models_dir: &Path) -> Option<Arc<ArtistKnowledge>>;
    /// Whether the energy head ships (energies are work only then).
    fn has_head(&self, models_dir: &Path) -> bool;
    /// Whether a pass makes text vectors (a missing one is work then).
    fn makes_text(&self) -> bool {
        true
    }
    /// Loads what a pass needs, once; the error says why nothing can be analysed.
    fn prepare(&mut self, models_dir: &Path) -> Result<(), String>;
    /// Starts a pass (after [`prepare`](Self::prepare) succeeded).
    fn start(
        &mut self,
        library: Arc<Mutex<Library>>,
        tracks: Vec<Track>,
        opts: Options,
    ) -> Box<dyn Pass>;
}

/// The shipped models.
#[derive(Default)]
pub struct ModelEngine {
    knowledge: Option<(PathBuf, Option<Arc<ArtistKnowledge>>)>,
    models: Option<Models>,
}

impl Engine for ModelEngine {
    fn knowledge(&mut self, models_dir: &Path) -> Option<Arc<ArtistKnowledge>> {
        match &self.knowledge {
            Some((dir, k)) if dir == models_dir => k.clone(),
            _ => {
                let k = load_knowledge(models_dir);
                self.knowledge = Some((models_dir.to_path_buf(), k.clone()));
                k
            }
        }
    }

    fn has_head(&self, models_dir: &Path) -> bool {
        models_dir
            .join(lj_analysis::assets::SEMANTIC_HEAD)
            .is_file()
    }

    fn prepare(&mut self, models_dir: &Path) -> Result<(), String> {
        if self.models.is_some() {
            return Ok(());
        }
        let knowledge = self.knowledge(models_dir);
        let models =
            Models::load_with_knowledge(models_dir, knowledge).map_err(|e| e.to_string())?;
        self.models = Some(models);
        Ok(())
    }

    fn start(
        &mut self,
        library: Arc<Mutex<Library>>,
        tracks: Vec<Track>,
        opts: Options,
    ) -> Box<dyn Pass> {
        let models = self
            .models
            .clone()
            .expect("prepare() succeeded before start()");
        Box::new(Analyzer::start(library, models, tracks, opts))
    }
}
