// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggPagesTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::ogg_pages;
use lj_tags::tag_io::Bytes;
use support::ogg::{lacing_of, layout, serialize};

fn page(sequence: i32, payload: &[u8]) -> Vec<u8> {
    serialize(
        0,
        100 * i64::from(sequence),
        9,
        sequence,
        &lacing_of(payload.len()),
        payload,
    )
}

#[test]
fn serialized_pages_read_back_with_a_valid_checksum() {
    let payload: Vec<u8> = (0..10u8).collect();
    let bytes = serialize(0x02, 0, 7, 0, &lacing_of(10), &payload);
    let read = ogg_pages::read_at(&Bytes(&bytes), 0).expect("a page");
    assert!(read.crc_valid);
    assert_eq!(7, read.serial);
    assert_eq!(0, read.sequence);
    assert!(read.is_beginning());
    assert!(!read.continues());
    assert_eq!(bytes.len() as i64, read.size());
}

#[test]
fn a_flipped_payload_byte_breaks_the_checksum() {
    let mut bytes = page(1, &[3u8; 40]);
    bytes[35] ^= 1;
    assert!(
        !ogg_pages::read_at(&Bytes(&bytes), 0)
            .expect("a page")
            .crc_valid
    );
}

#[test]
fn read_at_rejects_what_is_not_a_page() {
    assert_eq!(None, ogg_pages::read_at(&Bytes(&[0u8; 100]), 0));
    let cut = page(1, &[0u8; 40]);
    assert_eq!(None, ogg_pages::read_at(&Bytes(&cut[..50]), 0));
}

#[test]
fn packets_reassemble_across_pages() {
    let big: Vec<u8> = (0..600u32).map(|i| i as u8).collect();
    let small = vec![7u8; 5];
    let laid = layout(&[big.clone(), small.clone()], 2).expect("two pages");
    let mut bytes = Vec::new();
    for (i, content) in laid.iter().enumerate() {
        bytes.extend(serialize(
            u8::from(content.continues),
            0,
            9,
            i as i32,
            &content.lacing,
            &content.payload,
        ));
    }
    let source = Bytes(&bytes);
    let first = ogg_pages::read_at(&source, 0).expect("first page");
    let second = ogg_pages::read_at(&source, first.size()).expect("second page");
    assert!(second.continues());
    let (packets, closed) = ogg_pages::packets(&[first, second]).expect("packets");
    assert!(closed);
    assert_eq!(big, packets[0]);
    assert_eq!(small, packets[1]);
}

#[test]
fn packets_refuse_a_continuation_with_nothing_to_continue() {
    let bytes = serialize(1, 0, 9, 0, &lacing_of(3), &[0u8; 3]);
    let read = ogg_pages::read_at(&Bytes(&bytes), 0).expect("a page");
    assert_eq!(None, ogg_pages::packets(&[read]));
}
