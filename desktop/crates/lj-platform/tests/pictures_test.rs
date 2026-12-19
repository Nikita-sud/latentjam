// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The cover formats past JPEG and PNG: our own BMP and GIF decoders on synthetic pictures, and on
//! macOS and Windows the system's decoder on the same pictures (and a WebP), which must agree.

#[path = "pictures_support/mod.rs"]
mod support;

use lj_platform::pictures::{self, bmp, gif, Kind, Picture};
use support::{bmp as make_bmp, gif as make_gif, BmpPixels, GifImage};

const INPUT: usize = 16 << 20;

fn rgb_of(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect()
}

fn palette(n: usize, seed: u32) -> Vec<[u8; 3]> {
    let mut r = support::Rng(seed);
    (0..n)
        .map(|_| {
            let v = r.next();
            [v as u8, (v >> 8) as u8, (v >> 16) as u8]
        })
        .collect()
}

fn indices(n: usize, colours: usize, seed: u32) -> Vec<u8> {
    let mut r = support::Rng(seed);
    (0..n)
        .map(|_| (r.next() as usize % colours) as u8)
        .collect()
}

/// The BMPs of the tests, each with the RGBA it holds.
fn bmps() -> Vec<(&'static str, Vec<u8>, Picture)> {
    let mut out = Vec::new();
    let (w, h) = (13, 7);
    let rgba = pattern_opaque(w, h, 3);
    for top_down in [false, true] {
        out.push((
            "24-bit",
            make_bmp(w, h, BmpPixels::Rgb24(&rgba), top_down),
            picture(w, h, rgba.clone()),
        ));
    }
    let mut with_alpha = support::pattern(w, h, 5);
    for (i, p) in with_alpha.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        p[3] = [255, 0, 128, 255][i % 4];
    }
    out.push((
        "32-bit with alpha",
        make_bmp(w, h, BmpPixels::Rgba32(&with_alpha), true),
        picture(w, h, with_alpha),
    ));
    for bits in [1u16, 4, 8] {
        let colours = 1usize << bits;
        let table = palette(colours.min(200), 9 + u32::from(bits));
        let idx = indices(w * h, table.len(), 11);
        let want: Vec<u8> = idx
            .iter()
            .flat_map(|&i| {
                let [r, g, b] = table[usize::from(i)];
                [r, g, b, 255]
            })
            .collect();
        out.push((
            ["", "1-bit", "", "", "4-bit", "", "", "", "8-bit"][usize::from(bits)],
            make_bmp(
                w,
                h,
                BmpPixels::Indexed {
                    bits,
                    palette: &table,
                    indices: &idx,
                },
                false,
            ),
            picture(w, h, want),
        ));
    }
    // 5-6-5 keeps the top bits; the decoder scales them back to 0..=255.
    let coarse: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let s = |v: u8, bits: u32| {
                let max = (1u32 << bits) - 1;
                let q = u32::from(v) >> (8 - bits);
                ((q * 255 + max / 2) / max) as u8
            };
            [s(p[0], 5), s(p[1], 6), s(p[2], 5), 255]
        })
        .collect();
    out.push((
        "16-bit 5-6-5",
        make_bmp(w, h, BmpPixels::Rgb565(&rgba), false),
        picture(w, h, coarse),
    ));
    out
}

fn pattern_opaque(w: usize, h: usize, seed: u32) -> Vec<u8> {
    rgb_of(&support::pattern(w, h, seed))
}

fn picture(w: usize, h: usize, rgba: Vec<u8>) -> Picture {
    Picture {
        width: w as u32,
        height: h as u32,
        rgba,
    }
}

/// The GIFs of the tests, each with the RGBA of its first image.
fn gifs() -> Vec<(&'static str, Vec<u8>, Picture)> {
    let mut out = Vec::new();
    let four = palette(4, 21);
    let idx = indices(6 * 5, 4, 22);
    let plain = GifImage {
        left: 0,
        top: 0,
        w: 6,
        h: 5,
        indices: &idx,
        local: None,
        interlaced: false,
        transparent: None,
    };
    let screen = (6, 5);
    out.push((
        "plain",
        make_gif(screen, Some(&four), &[plain]),
        picture(
            6,
            5,
            support::gif_expected(screen, Some(&four), &first(&idx, 6, 5)),
        ),
    ));

    // Interlaced, over a larger screen, with a transparent index and a local table, then a
    // second frame the decoders must leave out.
    let local = palette(16, 31);
    let tall = indices(9 * 21, 16, 32);
    let image = GifImage {
        left: 3,
        top: 2,
        w: 9,
        h: 21,
        indices: &tall,
        local: Some(&local),
        interlaced: true,
        transparent: Some(5),
    };
    let second_idx = vec![1u8; 4];
    let second = GifImage {
        left: 0,
        top: 0,
        w: 2,
        h: 2,
        indices: &second_idx,
        local: None,
        interlaced: false,
        transparent: None,
    };
    let screen = (14, 25);
    let want = support::gif_expected(screen, Some(&four), &image);
    out.push((
        "interlaced, offset, transparent, local table",
        make_gif(screen, Some(&four), &[image, second]),
        picture(14, 25, want),
    ));

    // 256 colours of noise: the code table fills and is cleared several times, so every code
    // width from 9 to 12 bits is read.
    let full = palette(256, 41);
    let noise = indices(120 * 90, 256, 42);
    let screen = (120, 90);
    let want = support::gif_expected(screen, Some(&full), &first(&noise, 120, 90));
    out.push((
        "256 colours of noise",
        make_gif(screen, Some(&full), &[first(&noise, 120, 90)]),
        picture(120, 90, want),
    ));

    // Long runs of one colour: long strings in the table.
    let runs: Vec<u8> = (0..200 * 40).map(|i| ((i / 333) % 4) as u8).collect();
    let screen = (200, 40);
    let want = support::gif_expected(screen, Some(&four), &first(&runs, 200, 40));
    out.push((
        "long runs",
        make_gif(screen, Some(&four), &[first(&runs, 200, 40)]),
        picture(200, 40, want),
    ));
    out
}

fn first(indices: &[u8], w: u16, h: u16) -> GifImage<'_> {
    GifImage {
        left: 0,
        top: 0,
        w,
        h,
        indices,
        local: None,
        interlaced: false,
        transparent: None,
    }
}

#[test]
fn the_formats_are_told_by_their_first_bytes() {
    let (_, b, _) = &bmps()[0];
    assert_eq!(Some(Kind::Bmp), pictures::sniff(b));
    let (_, g, _) = &gifs()[0];
    assert_eq!(Some(Kind::Gif), pictures::sniff(g));
    assert_eq!(
        Some(Kind::WebP),
        pictures::sniff(&support::webp_solid(2, 2, [1, 2, 3, 255]))
    );
    let mut heic = vec![0, 0, 0, 24];
    heic.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
    assert_eq!(Some(Kind::Heif), pictures::sniff(&heic));
    let mut brand_later = vec![0, 0, 0, 20];
    brand_later.extend_from_slice(b"ftypisom\0\0\0\0msf1");
    assert_eq!(Some(Kind::Heif), pictures::sniff(&brand_later));
    let mut m4a = vec![0, 0, 0, 20];
    m4a.extend_from_slice(b"ftypM4A \0\0\0\0isom");
    assert_eq!(None, pictures::sniff(&m4a));
    assert_eq!(None, pictures::sniff(b"\xFF\xD8\xFF\xE0"));
    assert_eq!(None, pictures::sniff(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(None, pictures::sniff(b""));
}

#[test]
fn our_bmp_decoder_reads_every_depth_it_names() {
    for (name, file, want) in bmps() {
        assert_eq!(Some(want), bmp::decode(&file), "{name}");
    }
}

#[test]
fn our_gif_decoder_reads_the_first_image() {
    for (name, file, want) in gifs() {
        assert_eq!(Some(want), gif::decode(&file), "{name}");
    }
}

/// What Windows needs to place WIC's first GIF image on the picture: the layout from the headers,
/// and the image put back where it was cut from.
#[test]
fn a_gif_first_image_is_placed_on_its_screen() {
    let (_, file, want) = gifs().swap_remove(1);
    let layout = gif::layout(&file).expect("a layout");
    assert_eq!(
        gif::Layout {
            width: 14,
            height: 25,
            left: 3,
            top: 2,
            image_width: 9,
            image_height: 21,
        },
        layout
    );
    let mut image = Vec::new();
    for y in 2..23 {
        image.extend_from_slice(&want.rgba[(y * 14 + 3) * 4..(y * 14 + 12) * 4]);
    }
    assert_eq!(Some(want), gif::place(&layout, &image));
    assert_eq!(None, gif::place(&layout, &image[4..]));
    // An image reaching past the screen is cut at its edge.
    let wide = gif::Layout {
        width: 4,
        height: 2,
        left: 2,
        top: 1,
        image_width: 3,
        image_height: 2,
    };
    let got = gif::place(&wide, &[9u8; 24]).expect("placed");
    let alpha: Vec<u8> = got.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    assert_eq!(alpha, [0, 0, 0, 0, 0, 0, 9, 9]);
}

#[test]
fn our_gif_decoder_keeps_the_rows_a_cut_gif_has() {
    let (_, file, want) = gifs().swap_remove(2);
    // The file ends halfway through the LZW data, inside a sub-block.
    let cut = &file[..file.len() / 2];
    let got = gif::decode(cut).expect("a picture");
    assert_eq!((want.width, want.height), (got.width, got.height));
    // The leading rows are there, the last ones are left transparent.
    let row = want.width as usize * 4;
    assert_eq!(want.rgba[..row * 10], got.rgba[..row * 10]);
    assert!(got.rgba[got.rgba.len() - row..]
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[3] == 0));
    // The cover is no picture, though, whichever decoder this system has (pictures/whole.rs).
    assert!(pictures::whole::cut_short(cut));
    assert_eq!(None, pictures::decode(cut, INPUT));
}

#[test]
fn too_many_pixels_are_refused_before_they_are_made() {
    // A GIF screen and image of 65535 × 65535 (4 G pixels) with a tiny body.
    let table = palette(4, 1);
    let idx = vec![0u8; 4];
    let mut file = make_gif((2, 2), Some(&table), &[first(&idx, 2, 2)]);
    file[6..10].copy_from_slice(&[0xFF; 4]);
    assert_eq!(None, gif::decode(&file));
    // A BMP claiming 100 000 × 100 000.
    let (_, mut b, _) = bmps().swap_remove(0);
    b[18..22].copy_from_slice(&100_000i32.to_le_bytes());
    b[22..26].copy_from_slice(&100_000i32.to_le_bytes());
    assert_eq!(None, bmp::decode(&b));
    // More input than the caller allows.
    let (_, small, _) = bmps().swap_remove(0);
    assert_eq!(None, pictures::decode(&small, small.len() - 1));
    assert!(pictures::fits(1, pictures::MAX_PIXELS));
    assert!(!pictures::fits(2, pictures::MAX_PIXELS));
    assert!(!pictures::fits(0, 1));
}

#[test]
fn what_is_not_ours_is_left_alone() {
    // JPEG and PNG are the window's own decoder's.
    assert_eq!(
        None,
        pictures::decode(b"\xFF\xD8\xFF\xE0\0\x10JFIF\0", INPUT)
    );
    assert_eq!(
        None,
        pictures::decode(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR", INPUT)
    );
    assert_eq!(None, pictures::decode(b"BM", INPUT));
    assert_eq!(None, pictures::decode(b"GIF89a", INPUT));
}

/// What [`pictures::decode`] gives on this system for the BMPs and GIFs: the system's decoder on
/// macOS and Windows, ours elsewhere; either way the pictures must come out as built.
#[test]
fn the_systems_decoder_agrees_on_bmp_and_gif() {
    for (name, file, want) in bmps().into_iter().chain(gifs()) {
        let got = pictures::decode(&file, INPUT).unwrap_or_else(|| panic!("{name}: no picture"));
        assert_eq!((want.width, want.height), (got.width, got.height), "{name}");
        let opaque = got.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        if cfg!(windows) && name == "32-bit with alpha" && opaque {
            // WIC may read a V5 bitmap's alpha mask or not; its colours must still be right.
            assert_close(name, &rgb_of(&want.rgba), &got.rgba);
        } else {
            assert_close(name, &want.rgba, &got.rgba);
        }
    }
}

/// A solid lossless WebP decodes on macOS (ImageIO has WebP since macOS 11) and, where its codec
/// is installed, on Windows; on Linux there is no WebP decoder and it is `None`.
#[test]
fn a_webp_decodes_where_the_system_has_webp() {
    let colour = [200, 30, 90, 255];
    let file = support::webp_solid(5, 3, colour);
    let got = pictures::decode(&file, INPUT);
    if cfg!(target_os = "macos") {
        let got = got.expect("ImageIO reads WebP");
        assert_eq!((5, 3), (got.width, got.height));
        assert_close("WebP", &colour.repeat(15), &got.rgba);
    } else if cfg!(target_os = "windows") {
        // Windows Server (CI) may have no WebP codec: then nothing, never a wrong picture.
        if let Some(got) = got {
            assert_eq!((5, 3), (got.width, got.height));
            assert_close("WebP", &colour.repeat(15), &got.rgba);
        }
    } else {
        assert_eq!(None, got);
    }
}

/// Colours may move by a step or two through a system's colour management; transparency is
/// compared as covered or not (a system may keep the colour of a transparent pixel).
fn assert_close(name: &str, want: &[u8], got: &[u8]) {
    assert_eq!(want.len(), got.len(), "{name}");
    for (i, (w, g)) in want
        .as_chunks::<4>()
        .0
        .iter()
        .zip(got.as_chunks::<4>().0.iter())
        .enumerate()
    {
        if w[3] == 0 {
            assert_eq!(0, g[3], "{name}: pixel {i} should be transparent, is {g:?}");
            continue;
        }
        let near = w.iter().zip(g).all(|(a, b)| a.abs_diff(*b) <= 2);
        // Half-covered pixels lose precision through premultiplied alpha.
        let loose = w[3] < 255 && w[3] == g[3];
        assert!(near || loose, "{name}: pixel {i} is {g:?}, want {w:?}");
    }
}

/// What a cover keeps: the phone's 2048 on the longer side (AndroidTrackArtwork.kt:39), at most
/// 16 MiB of RGBA; a larger picture is decoded at the size that fits, up to the phone's 100 000
/// (AndroidTrackArtwork.kt:225), past which it is refused unread.
#[test]
fn a_large_picture_is_scaled_to_the_phones_ceiling() {
    assert_eq!(pictures::MAX_EDGE, 2048);
    assert_eq!(pictures::MAX_DECODED_BYTES, 16 << 20);
    assert_eq!(pictures::scaled_size(2048, 2048), Some((2048, 2048)));
    assert_eq!(pictures::scaled_size(13, 7), Some((13, 7)));
    assert_eq!(pictures::scaled_size(4096, 4096), Some((2048, 2048)));
    assert_eq!(pictures::scaled_size(3000, 1500), Some((2048, 1024)));
    assert_eq!(pictures::scaled_size(100_000, 1), Some((2048, 1)));
    assert_eq!(pictures::scaled_size(100_001, 1), None);
    assert_eq!(pictures::scaled_size(0, 1), None);

    // A BMP 3000 × 40: the system's decoder gives it scaled; ours keeps it whole (it is far
    // under the pixel bound); either way at most 16 MiB.
    let (w, h) = (3000, 40);
    let file = make_bmp(w, h, BmpPixels::Rgb24(&pattern_opaque(w, h, 9)), false);
    let got = pictures::decode(&file, INPUT).expect("a picture");
    let scaled = pictures::decode_scaled(&file, INPUT);
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        assert_eq!((got.width, got.height), (2048, 27));
        let scaled = scaled.expect("the system scales any picture it reads");
        assert_eq!((scaled.width, scaled.height), (2048, 27));
    } else {
        assert_eq!((got.width, got.height), (3000, 40));
        assert_eq!(scaled, None, "no system decoder to ask");
    }
    // A header past the phone's limit is refused unread, whatever decodes it.
    let mut far = file.clone();
    far[18..22].copy_from_slice(&200_000i32.to_le_bytes());
    assert_eq!(None, pictures::decode(&far, INPUT));
    assert_eq!(None, pictures::decode_scaled(&far, INPUT));
    assert_eq!(None, pictures::decode_scaled(&file, file.len() - 1));
}

/// A PNG cut short, by far less than the 1032 to 1 that `png::too_little_data` knows, gives no
/// picture rather than one with blank rows: the system decoders would give the missing rows grey,
/// black or empty (pictures/whole.rs). The PNG is our own writer's, so its data is about as large
/// as its pixels and a cut of a few bytes leaves almost all of them.
#[test]
fn a_cut_picture_is_no_picture_through_the_systems_decoder() {
    let (w, h) = (3000usize, 40usize);
    let picture = picture(w, h, support::pattern(w, h, 4));
    let png = pictures::png::encode(&picture).expect("a PNG");
    assert!(!pictures::whole::cut_short(&png));
    let whole = pictures::decode_scaled(&png, INPUT);
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        let whole = whole.expect("the system reads the whole PNG");
        assert_eq!((whole.width, whole.height), (2048, 27));
    } else {
        assert_eq!(whole, None, "no system decoder to ask");
    }
    // Cut inside its data, inside its check sum, and just before IEND.
    for cut in [png.len() / 2, png.len() - 14, png.len() - 12] {
        assert!(!pictures::png::too_little_data(&png[..cut]));
        assert!(pictures::whole::cut_short(&png[..cut]), "cut at {cut}");
        assert_eq!(
            pictures::decode_scaled(&png[..cut], INPUT),
            None,
            "cut at {cut}"
        );
    }
}
