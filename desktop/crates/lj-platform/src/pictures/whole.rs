// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One question about a JPEG or a PNG, answered from its structure alone: does the file reach
//! its end, or was it cut short?
//!
//! The decoders do not all refuse a cut picture. Tried on this project's own synthetic files cut
//! in half: macOS' ImageIO gives a cut JPEG's missing rows grey and a cut PNG's black, Windows'
//! WIC gives them empty, and the `image` crate's JPEG decoder gives them grey (its PNG decoder
//! refuses). A cover with a blank lower part is worse than the placeholder, so a picture whose
//! structure ends early is refused before any decoder is asked.
//!
//! - PNG: the chain of chunks, each its length, type, body and check sum, must reach `IEND`
//!   with every chunk wholly inside the file.
//! - JPEG: the chain of markers must reach `EOI`. A segment's length covers its body (an
//!   embedded thumbnail in an APP segment is skipped whole); after each scan header the
//!   compressed data is read up to the next marker, which in that data is a `0xFF` followed by
//!   neither `0x00` (a stuffed `0xFF`) nor a restart marker (`0xD0`–`0xD7`), so a progressive
//!   JPEG's later scans are found as any other segment.
//!
//! What a whole file may carry is never refused: bytes after `IEND` or `EOI` (a second picture of
//! an MPO, an editor's leftovers) are not looked at, and what the walk does not understand (no
//! `0xFF` where a marker belongs, a segment length below its own two bytes) is left to the
//! decoder, which judges damage better. Only a chain that runs past the last byte is "cut". A
//! JPEG written without its `EOI` is counted as cut: from its bytes it cannot be told from one
//! cut right after its last scan.
//!
//! The walk reads the bytes in place and allocates nothing; the one part that is not a jump is
//! the search for markers through compressed data, a single pass over it.

/// Whether `bytes` is a PNG or a JPEG that ends before its structure does. `false` for a whole
/// one and for anything that is not a PNG or a JPEG: that is for the decoder to judge.
pub fn cut_short(bytes: &[u8]) -> bool {
    if let Some(rest) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        return png_cut(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xD8]) {
        return jpeg_cut(rest);
    }
    false
}

/// The chunks after a PNG's signature: whether the chain stops before `IEND`.
fn png_cut(rest: &[u8]) -> bool {
    let mut at = 0usize;
    loop {
        // Length, type, then (after the body) the check sum: twelve bytes around every body.
        let Some(head) = rest.get(at..at + 8) else {
            return true;
        };
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(end) = at.checked_add(12).and_then(|e| e.checked_add(length)) else {
            return true;
        };
        if end > rest.len() {
            return true;
        }
        if &head[4..8] == b"IEND" {
            return false;
        }
        at = end;
    }
}

/// The markers after a JPEG's start of image: whether the chain stops before `EOI`.
fn jpeg_cut(rest: &[u8]) -> bool {
    let mut at = 0usize;
    loop {
        // A marker: one 0xFF or more (the extra ones are fill the format allows), then its code.
        match rest.get(at) {
            None => return true,
            Some(0xFF) => {}
            // Not a marker where one belongs: damage, not a cut, for the decoder to judge.
            Some(_) => return false,
        }
        while rest.get(at) == Some(&0xFF) {
            at += 1;
        }
        let Some(&code) = rest.get(at) else {
            return true;
        };
        at += 1;
        match code {
            // End of image: everything after it is not this picture's.
            0xD9 => return false,
            // The markers that stand alone, without a length: restart, TEM, and a stray start of
            // image (which decoders pass over). 0x00 here is a stuffed byte out of place.
            0xD0..=0xD8 | 0x01 | 0x00 => {}
            _ => {
                let Some(length) = rest.get(at..at + 2) else {
                    return true;
                };
                let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
                if length < 2 {
                    return false;
                }
                at += length;
                if at > rest.len() {
                    return true;
                }
                if code == 0xDA {
                    // Start of scan: its compressed data runs up to the next real marker.
                    match next_marker(rest, at) {
                        Some(next) => at = next,
                        None => return true,
                    }
                }
            }
        }
    }
}

/// Where the first marker at or after `from` begins in a scan's compressed data: a `0xFF` that is
/// neither stuffing (`0xFF 0x00`) nor a restart marker, both of which belong to the data. A run of
/// `0xFF` is fill before the marker that ends it. `None` when the data runs to the end.
fn next_marker(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        at += bytes.get(at..)?.iter().position(|&b| b == 0xFF)?;
        let mut code = at + 1;
        while bytes.get(code) == Some(&0xFF) {
            code += 1;
        }
        match *bytes.get(code)? {
            0x00 | 0xD0..=0xD7 => at = code + 1,
            _ => return Some(at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ----- PNG -----

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut c = (body.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        // The check sum is not read by the walk.
        c.extend_from_slice(&[0; 4]);
        c
    }

    fn png(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        for c in chunks {
            p.extend_from_slice(c);
        }
        p
    }

    fn whole_png() -> Vec<u8> {
        png(&[
            chunk(b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0, 0, 0]),
            chunk(b"tEXt", b"Comment\0a note"),
            chunk(b"IDAT", &[0x55; 40]),
            chunk(b"IDAT", &[0x66; 3]),
            chunk(b"IEND", &[]),
        ])
    }

    #[test]
    fn a_whole_png_is_whole() {
        assert!(!cut_short(&whole_png()));
        // Bytes after IEND are not the picture's.
        let mut trailing = whole_png();
        trailing.extend_from_slice(b"some editor's leftovers \x00\x00\x00\xFF");
        assert!(!cut_short(&trailing));
        // Even what looks like a broken chunk after it.
        let mut odd = whole_png();
        odd.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, b'I', b'D']);
        assert!(!cut_short(&odd));
        // An animated PNG's extra chunks are chunks like any other.
        let apng = png(&[
            chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]),
            chunk(b"acTL", &[0; 8]),
            chunk(b"fcTL", &[0; 26]),
            chunk(b"IDAT", &[1; 5]),
            chunk(b"fdAT", &[2; 9]),
            chunk(b"IEND", &[]),
        ]);
        assert!(!cut_short(&apng));
    }

    #[test]
    fn a_png_cut_anywhere_is_cut() {
        let whole = whole_png();
        // Every length short of the whole file, past the signature, is a cut one: inside a
        // chunk's header, its body, its check sum, or between chunks before IEND.
        for len in 8..whole.len() {
            assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
        }
        // No IEND at all, the chain otherwise whole.
        let no_end = png(&[chunk(b"IHDR", &[0; 13]), chunk(b"IDAT", &[0; 4])]);
        assert!(cut_short(&no_end));
        // A length that reaches past the file (or past any address).
        let mut huge = png(&[chunk(b"IHDR", &[0; 13])]);
        huge.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, b'I', b'D', b'A', b'T', 1, 2, 3]);
        assert!(cut_short(&huge));
    }

    // ----- JPEG -----

    fn segment(code: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, code];
        s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(body);
        s
    }

    /// A baseline-shaped JPEG: SOI, APP0, DQT, SOF0, DHT, one scan of `data`, EOI. Its tables are
    /// placeholders: the walk reads structure, not meaning.
    fn jpeg(scans: &[&[u8]]) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8];
        j.extend(segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        j.extend(segment(0xDB, &[0; 65]));
        j.extend(segment(0xC0, &[8, 0, 16, 0, 16, 1, 1, 0x11, 0]));
        for data in scans {
            j.extend(segment(0xC4, &[0; 20]));
            j.extend(segment(0xDA, &[1, 1, 0, 0, 63, 0]));
            j.extend_from_slice(data);
        }
        j.extend_from_slice(&[0xFF, 0xD9]);
        j
    }

    /// Compressed data with what scans really hold: stuffed 0xFF, restart markers, plain bytes.
    const DATA: &[u8] = &[
        0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56, 0xFF, 0x00, 0xFF, 0x00, 0x78, 0xFF, 0xD7, 0x9A,
        0xFF, 0xD1, 0xFF, 0x00,
    ];

    #[test]
    fn a_whole_jpeg_is_whole() {
        assert!(!cut_short(&jpeg(&[DATA])));
        // A progressive JPEG: several scans, tables between them.
        assert!(!cut_short(&jpeg(&[DATA, &[1, 2, 3], DATA, &[0xFF, 0x00]])));
        // An empty scan.
        assert!(!cut_short(&jpeg(&[&[]])));
        // Fill bytes before a marker, inside the scan data and between segments.
        let mut fill = jpeg(&[DATA]);
        let eoi = fill.len() - 2;
        fill.splice(eoi..eoi, [0xFF, 0xFF, 0xFF]);
        assert!(!cut_short(&fill));
        let mut between = jpeg(&[DATA]);
        between.splice(2..2, [0xFF, 0xFF]);
        assert!(!cut_short(&between));
        // Bytes after EOI: an MPO's second picture, or anything else.
        let mut mpo = jpeg(&[DATA]);
        mpo.extend(jpeg(&[DATA]));
        assert!(!cut_short(&mpo));
        let mut trailing = jpeg(&[DATA]);
        trailing.extend_from_slice(&[0, 0, 0xFF, 0xDA, 0xFF]);
        assert!(!cut_short(&trailing));
    }

    #[test]
    fn an_embedded_thumbnail_is_skipped_whole() {
        // An EXIF APP1 holding a whole JPEG thumbnail (with its own EOI), and an APP2 holding
        // MPF-like data with bytes that look like markers: both are inside their segments.
        let thumbnail = jpeg(&[DATA]);
        let mut exif = b"Exif\0\0MM\0\x2A\0\0\0\x08".to_vec();
        exif.extend_from_slice(&thumbnail);
        let mut j = vec![0xFF, 0xD8];
        j.extend(segment(0xE1, &exif));
        j.extend(segment(
            0xE2,
            &[b'M', b'P', b'F', 0, 0xFF, 0xD9, 0xFF, 0xDA, 0, 2],
        ));
        j.extend_from_slice(&jpeg(&[DATA])[2..]);
        assert!(!cut_short(&j));
        // The same picture cut inside its own scan, after the thumbnail's EOI: cut.
        let cut = &j[..j.len() - 5];
        assert!(cut_short(cut));
    }

    #[test]
    fn a_jpeg_cut_anywhere_is_cut() {
        for whole in [jpeg(&[DATA]), jpeg(&[DATA, &[7; 30], DATA])] {
            assert!(!cut_short(&whole));
            // Every length from the start of image to the byte before EOI's last one.
            for len in 2..whole.len() {
                assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
            }
        }
        // A cut that ends on a stuffed 0xFF or a restart marker is still inside the data.
        let j = jpeg(&[DATA]);
        let scan_end = j.len() - 2;
        assert!(cut_short(&j[..scan_end]));
        assert!(cut_short(&j[..scan_end - 1]));
        // A segment whose length runs past the file.
        let mut long = vec![0xFF, 0xD8];
        long.extend_from_slice(&[0xFF, 0xE1, 0xFF, 0xFF, 1, 2, 3]);
        assert!(cut_short(&long));
    }

    #[test]
    fn what_is_not_understood_is_left_to_the_decoder() {
        assert!(!cut_short(b""));
        assert!(!cut_short(b"GIF89a"));
        assert!(!cut_short(b"BM and so on"));
        assert!(!cut_short(&[0xFF]));
        // Damage, not a cut: a byte where a marker belongs, a length below its own two bytes.
        assert!(!cut_short(&[0xFF, 0xD8, 0x12, 0x34]));
        assert!(!cut_short(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 5, 5]));
        // A start of image alone has nothing after it: cut.
        assert!(cut_short(&[0xFF, 0xD8]));
        // A PNG signature alone: cut.
        assert!(cut_short(b"\x89PNG\r\n\x1a\n"));
    }
}
