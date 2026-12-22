// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use lj_audio::{AppDecoders, OwnTagReader};
use lj_core::{DecoderFactory, TagReader};

/// An audiobook's `.m4b` is an `.m4a` under another name: it opens, and its length is read.
#[test]
fn an_m4b_plays_as_an_m4a_does() {
    let data = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lj-analysis/tests/decoders/aac-lc.m4a"
    );
    let dir = std::env::temp_dir().join(format!("lj-m4b-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let book = dir.join("book.m4b");
    std::fs::copy(data, &book).unwrap();
    assert!(AppDecoders.open(&book).is_ok());
    assert!(OwnTagReader.read(&book).unwrap().duration_ms > 0);
    std::fs::remove_dir_all(&dir).unwrap();
}
