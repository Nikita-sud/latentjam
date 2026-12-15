// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener-specific layer of the SMART chain, ported from Kotlin:
//!
//! | Rust | Kotlin |
//! |---|---|
//! | [model] | `smart/personal/PersonalModel.kt` (store, builder, jar, A-day clock) |
//! | [term] | `PersonalInputs`, `RecencyMode` (end of `PersonalModel.kt`), `smart/chain/PersonalTerm.kt` |
//! | [recency] | `smart/chain/RecencyRerank.kt` |
//! | [companion] | `smart/chain/CompanionMembership.kt` |
//! | [evidence] | `personalTrack` of `core/history/.../PersonalEvidence.kt` |
//! | [app] | `composeApp/.../PersonalHistory.kt` (`PersonalModelCache`), the pure parts of `EngineNextTrackChooser.kt` (`smartHistoryFor`, the personal inputs) and the playlist policy of `AppPageModels.kt` |
//! | [types] | minimal mirrors of `SmartHistoryEvent`, `TrackDescriptor`, `Playlist` |
//! | [fdlibm] | `StrictMath.pow`, which is Kotlin's `Double.pow` on the JVM the goldens ran on |
//!
//! The model reads the history's own [PersonalListen] (already ported in `lj-history`); time
//! zones are injected as a local-day function, as `lj-history::time` does.

pub mod app;
pub mod companion;
pub mod evidence;
pub mod fdlibm;
mod kt;
pub mod model;
pub mod recency;
pub mod term;
pub mod types;

pub use app::{
    chooser_personal_inputs, personal_library, smart_companion_memberships, smart_history_for,
    smart_history_from_recent, smart_personal_playlists, BuildFailure, CacheError,
    PersonalModelCache,
};
pub use companion::CompanionMembership;
pub use evidence::{personal_listen, personal_track, PersonalListen, PersonalStart};
pub use model::{utc_day, DayClock, JarStep, PersonalLink, PersonalModel, PersonalTrack};
pub use recency::RecencyRerank;
pub use term::{PersonalInputs, PersonalTerm, RecencyMode};
pub use types::{SmartHistoryEvent, SmartPlaylist, TrackDescriptor};
