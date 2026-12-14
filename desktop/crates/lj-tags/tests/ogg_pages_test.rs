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

// ---- write path ----

mod write {
    use lj_tags::checksums::ogg_crc;
    use lj_tags::ogg_pages::{self, OggRenumberer};
    use lj_tags::tag_io::Bytes;
    use lj_tags::tag_model::TagRefusal;
    use lj_tags::write_plan::{StreamError, StreamTransform};

    fn page_with(sequence: i32, payload: &[u8], serial: i32) -> Vec<u8> {
        ogg_pages::serialize(
            0,
            100 * i64::from(sequence),
            serial,
            sequence,
            &ogg_pages::lacing_of(payload.len()),
            payload,
        )
    }

    fn page(sequence: i32, payload: &[u8]) -> Vec<u8> {
        page_with(sequence, payload, 9)
    }

    fn refusal(result: Result<(), StreamError>) -> TagRefusal {
        match result {
            Err(StreamError::Refused(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn library_serialize_reads_back_with_a_valid_checksum() {
        let payload: Vec<u8> = (0..10u8).collect();
        let bytes = ogg_pages::serialize(0x02, 0, 7, 0, &ogg_pages::lacing_of(10), &payload);
        let read = ogg_pages::read_at(&Bytes(&bytes), 0).expect("a page");
        assert!(read.crc_valid);
        assert_eq!(7, read.serial);
        assert!(read.is_beginning());
        assert_eq!(bytes.len() as i64, read.size());
    }

    #[test]
    fn lacing_splits_packets_into_full_segments_and_a_closing_one() {
        assert_eq!(vec![0u8], ogg_pages::lacing_of(0));
        assert_eq!(vec![255u8, 0], ogg_pages::lacing_of(255));
        assert_eq!(vec![255u8, 45], ogg_pages::lacing_of(300));
    }

    #[test]
    fn library_layout_reassembles_across_pages() {
        let big: Vec<u8> = (0..600u32).map(|i| i as u8).collect();
        let small = vec![7u8; 5];
        let laid = ogg_pages::layout(&[big.clone(), small.clone()], 2).expect("two pages");
        let mut bytes = Vec::new();
        for (i, content) in laid.iter().enumerate() {
            bytes.extend(ogg_pages::serialize(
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
    fn layout_uses_exactly_the_page_count_or_refuses() {
        assert_eq!(None, ogg_pages::layout(&[vec![0u8; 10]], 2));
        let three = ogg_pages::layout(&[vec![0u8; 600]], 3).expect("three pages");
        assert_eq!(
            vec![1, 1, 1],
            three.iter().map(|p| p.lacing.len()).collect::<Vec<_>>()
        );
        assert_eq!(
            vec![false, true, true],
            three.iter().map(|p| p.continues).collect::<Vec<_>>()
        );
        assert_eq!(
            vec![false, false, true],
            three.iter().map(|p| p.completes_packet).collect::<Vec<_>>()
        );
        assert_eq!(None, ogg_pages::layout(&[vec![0u8; 70_000]], 1));
        assert_eq!(2, ogg_pages::minimum_pages(&[vec![0u8; 70_000]]));
    }

    #[test]
    fn renumberer_shifts_sequences_and_recomputes_checksums_across_chunks() {
        let mut input = page(5, &[1u8; 300]);
        input.extend(page(6, &[2u8; 10]));
        input.extend(page(7, &[]));
        let mut pass = OggRenumberer::new(9, 2).start();
        let mut sink: Vec<u8> = Vec::new();
        for chunk in input.chunks(7) {
            pass.process(chunk, &mut sink).expect("processed");
        }
        pass.finish(&mut sink).expect("finished");
        assert_eq!(input.len(), sink.len());
        let source = Bytes(&sink);
        let mut offset = 0i64;
        for expected in [7, 8, 9] {
            let read = ogg_pages::read_at(&source, offset).expect("a page");
            assert!(read.crc_valid);
            assert_eq!(expected, read.sequence);
            offset += read.size();
        }
    }

    #[test]
    fn renumberer_refuses_a_foreign_serial() {
        let mut input = page(5, &[0u8; 10]);
        input.extend(page_with(6, &[0u8; 10], 10));
        let mut pass = OggRenumberer::new(9, 1).start();
        let mut sink: Vec<u8> = Vec::new();
        assert_eq!(
            TagRefusal::OggMultipleStreams,
            refusal(pass.process(&input, &mut sink))
        );
    }

    #[test]
    fn renumberer_refuses_a_corrupt_source_page() {
        let mut input = page(5, &[0u8; 10]);
        input[30] ^= 1;
        let mut sink: Vec<u8> = Vec::new();
        assert_eq!(
            TagRefusal::OggBadPageCrc,
            refusal(OggRenumberer::new(9, 1).start().process(&input, &mut sink))
        );
    }

    #[test]
    fn renumberer_refuses_a_page_with_an_unknown_version() {
        let mut input = page(5, &[0u8; 10]);
        input[4] = 1;
        ogg_pages::put_le32(&mut input, 22, 0);
        let crc = ogg_crc(&input) as i32;
        ogg_pages::put_le32(&mut input, 22, crc);
        let mut sink: Vec<u8> = Vec::new();
        assert_eq!(
            TagRefusal::OggMalformedPages,
            refusal(OggRenumberer::new(9, 1).start().process(&input, &mut sink))
        );
    }

    #[test]
    fn renumberer_refuses_input_that_ends_mid_page() {
        let input = page(5, &[0u8; 10]);
        let mut pass = OggRenumberer::new(9, 1).start();
        let mut sink: Vec<u8> = Vec::new();
        pass.process(&input[..20], &mut sink).expect("held back");
        assert_eq!(
            TagRefusal::OggMalformedPages,
            refusal(pass.finish(&mut sink))
        );
    }
}
