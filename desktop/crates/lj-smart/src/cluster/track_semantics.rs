// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `TrackSemantics.kt` (`core/smart/.../smart`): the output contract of the compact semantic head
//! (27 multi-label scores in `[0, 1]` over the stored 960-wide audio fingerprint). Region
//! discovery reads it to route meme, sound-effect and speech tracks out of the music worlds and
//! to name two sound-led genres. The head itself is not ported to the desktop; a caller without
//! it passes no semantics and discovery falls back to vectors and tags alone.

/// `SemanticLabel`: one score of the head, by its model output index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticLabel {
    Music,
    Speech,
    SoundEffects,
    Instrumental,
    NoveltyProxy,
    EnergyLow,
    EnergyHigh,
    MoodHappy,
    MoodFunny,
    MoodSad,
    MoodTender,
    MoodExciting,
    MoodAngry,
    MoodScary,
    GenreInternational,
    GenrePop,
    GenreRock,
    GenreElectronic,
    GenreFolk,
    GenreHipHop,
    GenreExperimental,
    GenreMetal,
    GenreJazzBlues,
    GenreClassical,
    GenreReggae,
    GenreCountry,
    GenreAmbientSoundtrack,
}

impl SemanticLabel {
    /// `modelIndex`: the label's position in the model output (its declaration order).
    pub fn model_index(self) -> usize {
        self as usize
    }

    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        use SemanticLabel::*;
        match self {
            Music => "MUSIC",
            Speech => "SPEECH",
            SoundEffects => "SOUND_EFFECTS",
            Instrumental => "INSTRUMENTAL",
            NoveltyProxy => "NOVELTY_PROXY",
            EnergyLow => "ENERGY_LOW",
            EnergyHigh => "ENERGY_HIGH",
            MoodHappy => "MOOD_HAPPY",
            MoodFunny => "MOOD_FUNNY",
            MoodSad => "MOOD_SAD",
            MoodTender => "MOOD_TENDER",
            MoodExciting => "MOOD_EXCITING",
            MoodAngry => "MOOD_ANGRY",
            MoodScary => "MOOD_SCARY",
            GenreInternational => "GENRE_INTERNATIONAL",
            GenrePop => "GENRE_POP",
            GenreRock => "GENRE_ROCK",
            GenreElectronic => "GENRE_ELECTRONIC",
            GenreFolk => "GENRE_FOLK",
            GenreHipHop => "GENRE_HIP_HOP",
            GenreExperimental => "GENRE_EXPERIMENTAL",
            GenreMetal => "GENRE_METAL",
            GenreJazzBlues => "GENRE_JAZZ_BLUES",
            GenreClassical => "GENRE_CLASSICAL",
            GenreReggae => "GENRE_REGGAE",
            GenreCountry => "GENRE_COUNTRY",
            GenreAmbientSoundtrack => "GENRE_AMBIENT_SOUNDTRACK",
        }
    }
}

/// `TrackSemantics`: one track's immutable multi-label prediction. Construction is strict: a
/// partially corrupt row must not route a track into the wrong world.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSemantics {
    scores: [f32; TrackSemantics::OUTPUT_SIZE],
}

impl TrackSemantics {
    /// `OUTPUT_SIZE`.
    pub const OUTPUT_SIZE: usize = 27;

    /// `fromModelOutput`: `None` unless there are exactly 27 finite scores within `[0, 1]`.
    pub fn from_model_output(output: &[f32]) -> Option<TrackSemantics> {
        if output.len() != Self::OUTPUT_SIZE {
            return None;
        }
        if output
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        {
            return None;
        }
        let mut scores = [0.0f32; Self::OUTPUT_SIZE];
        scores.copy_from_slice(output);
        Some(TrackSemantics { scores })
    }

    /// `probability`.
    pub fn probability(&self, label: SemanticLabel) -> f32 {
        self.scores[label.model_index()]
    }

    /// `copyScores`.
    pub fn copy_scores(&self) -> Vec<f32> {
        self.scores.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_label_is_index_26() {
        assert_eq!(26, SemanticLabel::GenreAmbientSoundtrack.model_index());
        assert_eq!(17, SemanticLabel::GenreElectronic.model_index());
    }

    #[test]
    fn malformed_rows_are_refused() {
        assert!(TrackSemantics::from_model_output(&[0.5; 26]).is_none());
        let mut row = [0.5f32; 27];
        row[3] = 1.5;
        assert!(TrackSemantics::from_model_output(&row).is_none());
        row[3] = f32::NAN;
        assert!(TrackSemantics::from_model_output(&row).is_none());
        row[3] = 0.25;
        let s = TrackSemantics::from_model_output(&row).unwrap();
        assert_eq!(0.25, s.probability(SemanticLabel::Instrumental));
    }
}
