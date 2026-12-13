// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4BoxesTest.kt

#[path = "mp4_support/mod.rs"]
mod support;

use lj_tags::mp4_boxes;
use lj_tags::tag_io::Bytes;
use support::{
    be32, container, file, freeform, leaf, pair, put_be32, put_be64, samples, text, Opts,
};

fn items() -> Vec<Vec<u8>> {
    vec![
        text(b"\xA9nam", "Song"),
        pair(b"trkn", 3, 12, 8),
        freeform("ARTISTS", &["A", "B"]),
    ]
}

/// A box header using the 64-bit extended-size form (size32 == 1), with no payload following.
fn extended_size_header(kind: &[u8; 4], largesize: i64) -> Vec<u8> {
    let mut header = vec![0u8; 16];
    put_be32(&mut header, 0, 1);
    header[4..8].copy_from_slice(kind);
    put_be64(&mut header, 8, largesize);
    header
}

#[test]
fn top_level_tiles_the_file() {
    let f = file(Some(&items()), &Opts::default());
    let atoms = mp4_boxes::top_level(&Bytes(&f)).expect("atoms");
    let kinds: Vec<[u8; 4]> = atoms.iter().map(|a| a.kind).collect();
    assert_eq!(vec![*b"ftyp", *b"moov", *b"mdat"], kinds);
    assert_eq!(f.len() as i64, atoms.last().unwrap().end());
}

#[test]
fn top_level_rejects_sizes_past_the_end() {
    let f = file(Some(&items()), &Opts::default());
    assert_eq!(None, mp4_boxes::top_level(&Bytes(&f[..f.len() - 1])));
}

#[test]
fn moov_parses_and_serializes_byte_for_byte() {
    for iso in [true, false] {
        let o = Opts {
            free_after_ilst: 64,
            iso,
            ..Opts::default()
        };
        let moov = support::moov(&[1, 2], Some(&items()), &o);
        let tree = mp4_boxes::parse(&moov, false).expect("tree");
        assert_eq!(Some(moov.clone()), tree.serialize());
        let meta = tree
            .child(b"udta")
            .and_then(|u| u.child(b"meta"))
            .expect("meta");
        assert_eq!(if iso { 4 } else { 0 }, meta.prefix.len());
        let kinds: Vec<[u8; 4]> = meta
            .children
            .as_ref()
            .unwrap()
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(vec![*b"hdlr", *b"ilst", *b"free"], kinds);
    }
}

#[test]
fn ilst_items_are_containers_of_data_atoms() {
    let moov = support::moov(&[1], Some(&items()), &Opts::default());
    let tree = mp4_boxes::parse(&moov, false).expect("tree");
    let ilst = tree
        .child(b"udta")
        .and_then(|u| u.child(b"meta"))
        .and_then(|m| m.child(b"ilst"))
        .expect("ilst");
    let children = ilst.children.as_ref().unwrap();
    let kinds: Vec<[u8; 4]> = children.iter().map(|c| c.kind).collect();
    assert_eq!(vec![*b"\xA9nam", *b"trkn", *b"----"], kinds);
    let inner: Vec<[u8; 4]> = children[2]
        .children
        .as_ref()
        .unwrap()
        .iter()
        .map(|c| c.kind)
        .collect();
    assert_eq!(vec![*b"mean", *b"name", *b"data", *b"data"], inner);
}

#[test]
fn types_round_trip_through_latin1() {
    // Rust keeps a type as its four bytes, so there is no string form: the bytes read back unchanged.
    let bytes = [0xA9u8, b'n', b'a', b'm'];
    assert_eq!(Some(*b"\xA9nam"), mp4_boxes::type_of(&bytes, 0));
}

#[test]
fn parse_rejects_a_child_running_past_its_parent() {
    let bad = leaf(
        b"moov",
        &[be32(100), b"trak".to_vec(), vec![0; 10]].concat(),
    );
    assert_eq!(None, mp4_boxes::parse(&bad, false));
}

#[test]
fn chunk_offsets_point_at_the_samples() {
    let s = samples();
    for moov_first in [true, false] {
        let o = Opts {
            moov_first,
            ..Opts::default()
        };
        let f = file(Some(&items()), &o);
        let offsets = support::chunk_offsets(&f);
        assert_eq!(s[0], f[offsets[0] as usize]);
        assert_eq!(s[1000], f[offsets[1] as usize]);
    }
}

#[test]
fn top_level_rejects_an_overflowing_largesize() {
    // Padding pushes the evil box's offset past 15, so adding either magic largesize to that
    // offset overflows a signed 64-bit value and wraps negative.
    let padding = leaf(b"free", &[0; 8]);
    for largesize in [i64::MAX, 0x7FFF_FFFF_FFFF_FFF0] {
        let f = [padding.clone(), extended_size_header(b"evil", largesize)].concat();
        assert_eq!(None, mp4_boxes::top_level(&Bytes(&f)));
    }
}

#[test]
fn top_level_accepts_a_valid_largesize_box() {
    let b = extended_size_header(b"free", 16);
    let atoms = mp4_boxes::top_level(&Bytes(&b)).expect("atoms");
    assert_eq!(1, atoms.len());
    assert_eq!(*b"free", atoms[0].kind);
    assert_eq!(16, atoms[0].header_size);
    assert_eq!(16, atoms[0].size);
}

#[test]
fn parse_rejects_an_overflowing_largesize_inside_a_moov() {
    let padding = leaf(b"free", &[0; 8]);
    for largesize in [i64::MAX, 0x7FFF_FFFF_FFFF_FFF0] {
        let moov = leaf(
            b"moov",
            &[padding.clone(), extended_size_header(b"trak", largesize)].concat(),
        );
        assert_eq!(None, mp4_boxes::parse(&moov, false));
    }
}

#[test]
fn parse_rejects_a_nesting_chain_deeper_than_the_cap() {
    let mut b = leaf(b"free", &[]);
    for _ in 0..40 {
        b = container(b"trak", &[b]);
    }
    assert_eq!(None, mp4_boxes::parse(&b, false));
}
