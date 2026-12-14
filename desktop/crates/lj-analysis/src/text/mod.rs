// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The trusted-text side of the analysis: the string built from a track's tags
//! (`TextEncoder.metadataString`), its tokenizer and the text encoder with the phone's pooling
//! (`TextEncoder.android.kt`), and the artist knowledge that adds language and decade.

pub mod entities;
pub mod knowledge;
pub mod language;
pub mod tokenizer;

use std::sync::Arc;

use lj_infer::{Model, Options, Session, TensorView};

pub use entities::EntityIndex;
pub use knowledge::{ArtistFacts, ArtistKnowledge, KnowledgePack};
pub use language::{foreign_entity, language_word};
pub use tokenizer::Tokenizer;

use crate::unicode::kotlin_is_blank;
use crate::Error;

/// Width of a text vector.
pub const TEXT_DIM: usize = 384;

/// Input length, `[CLS]` and `[SEP]` included: the longest the encoder was trained on.
pub const MAX_TOKENS: usize = 48;

/// The store version of the text vectors (`TEXT_INDEX_VERSION`, SmartQueueInputs.kt:11); must match
/// the asset `text_encoder_version.txt`.
pub const TEXT_INDEX_VERSION: &str = "student-s256x3m-emb4-int8-trusted-v1";

/// The trusted string the encoder embeds: `"genre; artist; year; language"`, blanks dropped, the
/// pack's decade (`"1980s"`) when no year is known. Field order and separator are the model's
/// contract (TextEncoder.kt:62-87). `include_artist = false` is engine B's semantic text.
#[allow(clippy::too_many_arguments)]
pub fn metadata_string(
    genre: Option<&str>,
    artist: Option<&str>,
    title: Option<&str>,
    year: Option<i32>,
    original_year: Option<i32>,
    language: Option<&str>,
    artist_language: Option<&str>,
    artist_decade: Option<i32>,
    include_artist: bool,
) -> String {
    let known_year = original_year.filter(|&y| y > 0).or(year.filter(|&y| y > 0));
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if let Some(g) = genre.filter(|g| !kotlin_is_blank(g)) {
        parts.push(g.to_string());
    }
    if let Some(a) = artist.filter(|a| include_artist && !kotlin_is_blank(a)) {
        parts.push(a.to_string());
    }
    if let Some(y) = known_year {
        parts.push(y.to_string());
    }
    if let Some(w) = language_word(language, title, artist, artist_language) {
        parts.push(w.to_string());
    }
    if let Some(d) = artist_decade.filter(|_| known_year.is_none()) {
        parts.push(format!("{d}s"));
    }
    parts.join("; ")
}

/// The text encoder and its tokenizer: one model shared by every thread, a session per
/// [`TextSession`].
pub struct TextEncoder {
    model: Arc<Model>,
    tokenizer: Tokenizer,
}

impl TextEncoder {
    /// From the model's bytes and the vocabulary's text (`text_encoder.onnx`, `text_vocab.txt`).
    pub fn new(model: &[u8], vocab: &str) -> Result<TextEncoder, Error> {
        let tokenizer = Tokenizer::new(Tokenizer::parse_vocab(vocab), MAX_TOKENS)
            .ok_or_else(|| Error::Model("text vocabulary lacks [UNK], [CLS] or [SEP]".into()))?;
        let model =
            Model::from_bytes(model).map_err(|e| Error::Model(format!("text encoder: {e}")))?;
        Ok(TextEncoder {
            model: Arc::new(model),
            tokenizer,
        })
    }

    /// The tokenizer the encoder reads with.
    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }

    /// A session for one thread.
    pub fn session(&self) -> TextSession<'_> {
        TextSession {
            encoder: self,
            session: Session::new(&self.model, Options::default()),
        }
    }
}

/// One thread's text encoder.
pub struct TextSession<'a> {
    encoder: &'a TextEncoder,
    session: Session<'a>,
}

impl TextSession<'_> {
    /// The 384-d unit vector of `metadata`, or `None` for blank input or a failed run, as the
    /// phone's `OnnxTextEncoder.encode` (TextEncoder.android.kt:59-96).
    pub fn encode(&mut self, metadata: &str) -> Option<Vec<f32>> {
        if kotlin_is_blank(metadata) {
            return None;
        }
        let ids: Vec<i64> = self
            .encoder
            .tokenizer
            .encode(metadata)
            .into_iter()
            .map(i64::from)
            .collect();
        let n = ids.len();
        // Batch of one, no padding: every token attends, every segment is 0.
        let mask = vec![1i64; n];
        let types = vec![0i64; n];
        let shape = [1, n];
        let out = self
            .session
            .run(&[
                ("input_ids", TensorView::i64(&shape, &ids)),
                ("attention_mask", TensorView::i64(&shape, &mask)),
                ("token_type_ids", TensorView::i64(&shape, &types)),
            ])
            .ok()?;
        let (_, first) = out.into_iter().next()?;
        if first.shape != [1, n, TEXT_DIM] {
            return None;
        }
        let tokens = first.as_f32()?;
        Some(mean_pool_normalize(tokens, n))
    }
}

/// Mean over tokens, then L2: the phone's arithmetic (TextEncoder.android.kt:99-114): float sums in
/// token order, a float reciprocal, a double sum of squares, a float norm.
pub fn mean_pool_normalize(tokens: &[f32], count: usize) -> Vec<f32> {
    let mut pooled = vec![0f32; TEXT_DIM];
    for t in 0..count {
        let token = &tokens[t * TEXT_DIM..(t + 1) * TEXT_DIM];
        for d in 0..TEXT_DIM {
            pooled[d] += token[d];
        }
    }
    let inverse = 1f32 / count as f32;
    let mut sum_sq = 0f64;
    for p in pooled.iter_mut() {
        *p *= inverse;
        sum_sq += f64::from(*p) * f64::from(*p);
    }
    let norm = sum_sq.sqrt() as f32;
    if norm > 1e-12f32 {
        for v in pooled.iter_mut() {
            *v /= norm;
        }
    }
    pooled
}

#[cfg(test)]
mod tests;
