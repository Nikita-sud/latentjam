// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PicturesTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::pictures::{CoverTarget, FlacPicture, ImageInfo, ImageProbe};
use lj_tags::tag_model::CoverEdit;
use support::{encode_picture, jpeg, picture, png};

fn info(mime: &str, width: i32, height: i32, bits_per_pixel: i32) -> ImageInfo {
    ImageInfo {
        mime: mime.to_string(),
        width,
        height,
        bits_per_pixel,
    }
}

fn replace(bytes: Vec<u8>, mime: &str) -> CoverEdit {
    CoverEdit::Replace {
        bytes,
        mime: mime.to_string(),
    }
}

#[test]
fn probe_reads_png_dimensions_and_depth() {
    assert_eq!(
        Some(info(ImageProbe::PNG, 600, 400, 32)),
        ImageProbe::probe(&png(600, 400))
    );
}

#[test]
fn probe_reads_jpeg_dimensions_past_leading_segments() {
    assert_eq!(
        Some(info(ImageProbe::JPEG, 1000, 750, 24)),
        ImageProbe::probe(&jpeg(1000, 750))
    );
}

#[test]
fn probe_rejects_everything_else() {
    assert_eq!(None, ImageProbe::probe(&[0u8; 100]));
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&[0u8; 40]);
    assert_eq!(None, ImageProbe::probe(&gif));
    assert_eq!(None, ImageProbe::probe(&png(600, 400)[..20]));
}

#[test]
fn flac_picture_round_trips_byte_exactly() {
    let original = picture(3, "image/png", "Обложка", 600, 400, 32, 0, png(600, 400));
    let encoded = encode_picture(&original);
    let decoded = FlacPicture::decode(&encoded).expect("a picture");
    assert_eq!(3, decoded.kind);
    assert_eq!("image/png", decoded.mime);
    assert_eq!("Обложка", decoded.description);
    assert_eq!(600, decoded.width);
    assert_eq!(original.data, decoded.data);
    assert_eq!(encoded, encode_picture(&decoded));
}

#[test]
fn flac_picture_decode_rejects_lengths_past_the_end() {
    let encoded = encode_picture(&picture(3, "image/png", "", 1, 1, 32, 0, vec![0u8; 10]));
    assert_eq!(None, FlacPicture::decode(&encoded[..encoded.len() - 1]));
}

#[test]
fn front_cover_requires_the_declared_format() {
    let image = png(10, 20);
    let cover = FlacPicture::front_cover(&image, ImageProbe::PNG).expect("a cover");
    assert_eq!(FlacPicture::FRONT_COVER, cover.kind);
    assert_eq!(10, cover.width);
    assert_eq!(20, cover.height);
    assert_eq!(None, FlacPicture::front_cover(&image, ImageProbe::JPEG));
}

#[test]
fn cover_target_prefers_the_front_cover_then_other() {
    assert_eq!(Some(1), CoverTarget::index(&[4, 3, 3]));
    assert_eq!(Some(1), CoverTarget::index(&[4, 0, 5]));
    assert_eq!(Some(1), CoverTarget::index(&[0, 3]));
    assert_eq!(None, CoverTarget::index(&[4, 5]));
    assert_eq!(None, CoverTarget::index(&[]));
}

#[test]
fn replacement_needs_a_real_image_of_the_named_type() {
    assert!(CoverTarget::replacement(&replace(jpeg(5, 5), ImageProbe::JPEG)).is_some());
    assert_eq!(
        None,
        CoverTarget::replacement(&replace(jpeg(5, 5), ImageProbe::PNG))
    );
    assert_eq!(
        None,
        CoverTarget::replacement(&replace(vec![0u8; 50], ImageProbe::JPEG))
    );
}
