// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! Codebooks (spec section 3): codeword lengths, the Huffman code they imply, and the optional
//! VQ table of value vectors.

use lj_core::{Error, Result};

use crate::bits::{ilog, BitReader, Eop};

/// Codes up to this many bits are decoded with one table lookup.
pub(crate) const FAST_BITS: u32 = 10;
/// Codes up to this many bits longer with a second one; still longer ones by a binary search.
pub(crate) const MORE_BITS: u32 = 8;

/// Setup memory is charged against this, so a hostile header cannot make us allocate without
/// bound. Real encoders' setups expand to well under one megabyte.
pub(crate) const MAX_SETUP_BYTES: u64 = 4 << 20;

/// What is left of the setup memory allowance.
pub(crate) struct Budget(pub u64);

impl Budget {
    pub(crate) fn take(&mut self, bytes: u64) -> Result<()> {
        if bytes > self.0 {
            return Err(bad("setup needs more memory than allowed"));
        }
        self.0 -= bytes;
        Ok(())
    }
}

pub(crate) fn bad(why: &str) -> Error {
    Error::Decode(format!("Vorbis: {why}"))
}

/// Maps an end-of-packet inside a header, which makes the stream undecodable.
pub(crate) fn need<T>(r: std::result::Result<T, Eop>) -> Result<T> {
    r.map_err(|_| bad("header packet ends early"))
}

/// Unpacks the 32-bit float format of codebook headers (spec 9.2.2).
pub(crate) fn float32_unpack(x: u32) -> f64 {
    let mantissa = (x & 0x1f_ffff) as f64;
    let exponent = ((x & 0x7fe0_0000) >> 21) as i32;
    let v = mantissa * 2f64.powi(exponent - 788);
    if x & 0x8000_0000 != 0 {
        -v
    } else {
        v
    }
}

/// The greatest `r` with `r^dims <= entries` (spec 9.2.3), in exact integer arithmetic.
pub(crate) fn lookup1_values(entries: u32, dims: u32) -> u64 {
    if dims == 0 {
        return 0;
    }
    let fits = |r: u64| r.checked_pow(dims).is_some_and(|p| p <= entries as u64);
    // A floating estimate, then fix it up in both directions.
    let mut r = (entries as f64).powf(1.0 / dims as f64).floor() as u64;
    while r > 0 && !fits(r) {
        r -= 1;
    }
    while fits(r + 1) {
        r += 1;
    }
    r
}

/// One codebook, ready for decoding.
#[derive(Debug)]
pub(crate) struct Codebook {
    pub(crate) dims: usize,
    pub(crate) entries: u32,
    table_bits: u32,
    /// Indexed by the next `table_bits` bits: `entry << 6 | length`. Length 0 means a longer code:
    /// then the rest is `start << 4 | bits`, and the next `bits` bits after those are the index
    /// into the part of the table from `start` on, which has the same entries (length 0: not in
    /// the table).
    table: Vec<u32>,
    /// Codes longer than the table, left-justified in 32 bits and sorted.
    long_codes: Vec<u32>,
    long_info: Vec<(u32, u8)>,
    /// `entries * dims` values when the book has a VQ lookup.
    pub(crate) values: Option<Vec<f32>>,
}

/// Assigns codewords to the used entries in order, each getting the lowest free code of its
/// length (spec 3.2.1, "Huffman decision tree representation"). Returns `(code, length, entry)`
/// for every used entry. Rejects over- and under-specified trees; a single used entry must
/// have length 1 (errata 20150226) and gets the code `0`.
pub(crate) fn assign_codes(lengths: &[u8]) -> Result<Vec<(u32, u8, u32)>> {
    let used = lengths.iter().filter(|&&l| l > 0).count();
    let mut out = Vec::with_capacity(used);
    if used == 1 {
        let (e, &l) = lengths
            .iter()
            .enumerate()
            .find(|(_, &l)| l > 0)
            .ok_or_else(|| bad("codebook"))?;
        if l != 1 {
            return Err(bad(
                "single-entry codebook with a codeword length other than 1",
            ));
        }
        out.push((0, 1, e as u32));
        return Ok(out);
    }
    // The unused parts of the tree as whole subtrees `(depth, code)`, left to right. Depths
    // strictly fall from left to right, so there are at most 33 of them.
    let mut free: Vec<(u8, u64)> = if used == 0 { Vec::new() } else { vec![(0, 0)] };
    for (e, &l) in lengths.iter().enumerate() {
        if l == 0 {
            continue;
        }
        let i = free
            .iter()
            .position(|&(d, _)| d <= l)
            .ok_or_else(|| bad("over-specified Huffman tree"))?;
        let (d, c) = free[i];
        let code = c << (l - d);
        out.push((code as u32, l, e as u32));
        // The leftmost leaf of that subtree is taken; the right siblings along the path to it
        // stay free, deepest first.
        let siblings = (d + 1..=l).rev().map(|t| (t, (c << (t - d)) | 1));
        free.splice(i..=i, siblings);
    }
    if !free.is_empty() {
        return Err(bad("under-specified Huffman tree"));
    }
    Ok(out)
}

/// Adds a part to `table` for each of its places that `long` codes (left-justified, sorted;
/// their entries and lengths) begin with, no more than `room` values in all.
fn add_second_lookups(table: &mut Vec<u32>, table_bits: u32, long: &[(u64, u32, u8)], room: usize) {
    let most = table.len() + room;
    for codes in long.chunk_by(|a, b| (a.0 ^ b.0) >> (32 - table_bits) == 0) {
        let longest = codes.iter().map(|c| u32::from(c.2)).max().unwrap_or(0);
        let bits = longest.saturating_sub(table_bits).min(MORE_BITS);
        let start = table.len();
        if bits == 0 || start + (1 << bits) > most || start >= 1 << 22 {
            continue;
        }
        table.resize(start + (1 << bits), 0);
        for &(code, entry, len) in codes {
            let rev = (code as u32).reverse_bits();
            table[(rev & ((1 << table_bits) - 1)) as usize] = (start as u32) << 10 | bits << 6;
            let len = u32::from(len);
            if len <= table_bits + bits {
                let first = (rev >> table_bits) as usize & ((1 << bits) - 1);
                for i in (first..1 << bits).step_by(1 << (len - table_bits)) {
                    table[start + i] = (entry << 6) | len;
                }
            }
        }
    }
}

impl Codebook {
    /// Reads one codebook from the setup header.
    pub(crate) fn parse(br: &mut BitReader, budget: &mut Budget) -> Result<Codebook> {
        if need(br.read(24))? != 0x56_4342 {
            return Err(bad("bad codebook sync pattern"));
        }
        let dims = need(br.read(16))? as usize;
        let entries = need(br.read(24))?;
        let ordered = need(br.read_bool())?;
        // Lengths, codes and tables cost about this much per entry.
        budget.take(entries as u64 * 16)?;
        let mut lengths;
        if !ordered {
            let sparse = need(br.read_bool())?;
            if entries as u64 > br.remaining() {
                return Err(bad("codebook longer than its header"));
            }
            lengths = vec![0u8; entries as usize];
            for l in lengths.iter_mut() {
                if !sparse || need(br.read_bool())? {
                    *l = need(br.read(5))? as u8 + 1;
                }
            }
        } else {
            lengths = vec![0u8; entries as usize];
            let mut cur = 0u32;
            let mut len = need(br.read(5))? + 1;
            while cur < entries {
                let left = entries - cur;
                let number = need(br.read(ilog(left as i64)))?;
                if number > left {
                    return Err(bad("ordered codebook has too many entries"));
                }
                if number > 0 && len > 32 {
                    return Err(bad("codeword longer than 32 bits"));
                }
                if let Some(s) = lengths.get_mut(cur as usize..(cur + number) as usize) {
                    s.fill(len as u8);
                }
                cur += number;
                len += 1;
            }
        }
        let codes = assign_codes(&lengths)?;
        drop(lengths);

        let max_len = codes.iter().map(|c| c.1 as u32).max().unwrap_or(0);
        let table_bits = max_len.min(FAST_BITS);
        let mut table = vec![0u32; 1usize << table_bits];
        let mut long = Vec::new();
        for &(code, len, entry) in &codes {
            let len32 = len as u32;
            if len32 <= table_bits {
                // The first bit read is the code's most significant bit.
                let rev = code.reverse_bits() >> (32 - len32);
                let mut i = rev as usize;
                while i < table.len() {
                    table[i] = (entry << 6) | len32;
                    i += 1 << len32;
                }
            } else {
                long.push(((code as u64) << (32 - len32), entry, len));
            }
        }
        if codes.len() == 1 {
            // A single-entry book sinks one bit whatever its value (errata 20150226).
            table.fill((codes[0].2 << 6) | 1);
        }
        long.sort_unstable_by_key(|x| x.0);
        // Small books, which are the usual ones, get all they need; a big one no more memory than
        // its entry numbers take anyway.
        let room = codes.len().max(1 << 12);
        add_second_lookups(&mut table, table_bits, &long, room);
        let long_codes = long.iter().map(|x| x.0 as u32).collect();
        let long_info = long.iter().map(|x| (x.1, x.2)).collect();

        let lookup = need(br.read(4))?;
        let values = match lookup {
            0 => None,
            1 | 2 => {
                let min = float32_unpack(need(br.read(32))?);
                let delta = float32_unpack(need(br.read(32))?);
                let value_bits = need(br.read(4))? + 1;
                let sequence_p = need(br.read_bool())?;
                if dims == 0 {
                    return Err(bad("VQ codebook with no dimensions"));
                }
                let count = if lookup == 1 {
                    lookup1_values(entries, dims as u32)
                } else {
                    entries as u64 * dims as u64
                };
                if count.saturating_mul(value_bits as u64) > br.remaining() {
                    return Err(bad("codebook lookup table longer than its header"));
                }
                let table_len = entries as u64 * dims as u64;
                budget.take(count * 8 + table_len * 4)?;
                let mut mults = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    mults.push(need(br.read(value_bits))? as f64);
                }
                let mut v = Vec::with_capacity(table_len as usize);
                for e in 0..entries as u64 {
                    let mut last = 0f64;
                    let mut divisor = 1u64;
                    for i in 0..dims as u64 {
                        let off = if lookup == 1 {
                            (e / divisor) % count
                        } else {
                            e * dims as u64 + i
                        };
                        let m = mults.get(off as usize).copied().unwrap_or(0.0);
                        let x = m * delta + min + last;
                        if sequence_p {
                            last = x;
                        }
                        v.push(x as f32);
                        divisor = divisor.saturating_mul(count);
                    }
                }
                Some(v)
            }
            _ => return Err(bad("reserved codebook lookup type")),
        };
        Ok(Codebook {
            dims,
            entries,
            table_bits,
            table,
            long_codes,
            long_info,
            values,
        })
    }

    /// Reads one codeword and returns its entry number (scalar context). An empty book or a
    /// bit pattern with no code counts as the end of the packet.
    #[inline(always)]
    pub(crate) fn decode(&self, br: &mut BitReader) -> std::result::Result<u32, Eop> {
        let next = br.peek(FAST_BITS + MORE_BITS);
        let e = self.known(next);
        let len = e & 63;
        if len != 0 {
            br.consume(len)?;
            return Ok(e >> 6);
        }
        self.decode_long(br)
    }

    /// The table's value for the code that `next`, 10 bits, begins with, if that is a short one:
    /// the low six bits are 0 otherwise.
    #[inline(always)]
    pub(crate) fn short(&self, next: u32) -> u32 {
        self.table[(next & ((1 << self.table_bits) - 1)) as usize]
    }

    /// The table's value for the code that `next`, at least 18 bits, begins with.
    #[inline(always)]
    fn known(&self, next: u32) -> u32 {
        let e = self.table[(next & ((1 << self.table_bits) - 1)) as usize];
        if e & 63 != 0 || e == 0 {
            return e;
        }
        let more = (next >> self.table_bits) & ((1 << ((e >> 6) & 15)) - 1);
        self.table[((e >> 10) + more) as usize]
    }

    #[cold]
    #[inline(never)]
    fn decode_long(&self, br: &mut BitReader) -> std::result::Result<u32, Eop> {
        let msb = br.peek(32).reverse_bits();
        let i = self.long_codes.partition_point(|&c| c <= msb);
        let Some(i) = i.checked_sub(1) else {
            return Err(Eop);
        };
        let (entry, len) = self.long_info.get(i).copied().ok_or(Eop)?;
        let code = self.long_codes.get(i).copied().ok_or(Eop)?;
        let shift = 32 - len as u32;
        if (msb as u64 >> shift) != (code as u64 >> shift) {
            return Err(Eop);
        }
        br.consume(len as u32)?;
        Ok(entry)
    }

    /// Reads one codeword and returns its value vector (VQ context).
    #[inline(always)]
    pub(crate) fn decode_vq(&self, br: &mut BitReader) -> std::result::Result<&[f32], Eop> {
        let e = self.decode(br)? as usize;
        let v = self.values.as_deref().ok_or(Eop)?;
        v.get(e * self.dims..(e + 1) * self.dims).ok_or(Eop)
    }
}

// Also built for the `testenc` feature: the test encoder writes with these helpers.
#[cfg(any(test, feature = "testenc"))]
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
pub(crate) mod tests {
    use super::*;
    use crate::bits::tests::BitWriter;

    #[test]
    fn spec_example_codes() {
        // Section 3.2.1's example lengths 2 4 4 4 4 2 3 3.
        let codes = assign_codes(&[2, 4, 4, 4, 4, 2, 3, 3]).unwrap();
        let got: Vec<(u32, u8)> = codes.iter().map(|c| (c.0, c.1)).collect();
        assert_eq!(
            got,
            [
                (0b00, 2),
                (0b0100, 4),
                (0b0101, 4),
                (0b0110, 4),
                (0b0111, 4),
                (0b10, 2),
                (0b110, 3),
                (0b111, 3)
            ]
        );
    }

    #[test]
    fn invalid_trees_are_rejected() {
        // Under-specified: the example without its last entry.
        assert!(assign_codes(&[2, 4, 4, 4, 4, 2, 3]).is_err());
        // Over-specified: a ninth code.
        assert!(assign_codes(&[2, 4, 4, 4, 4, 2, 3, 3, 5]).is_err());
        assert!(assign_codes(&[1, 1, 1]).is_err());
        // Single used entry: only length 1 is legal.
        assert!(assign_codes(&[0, 1, 0]).is_ok());
        assert!(assign_codes(&[0, 2, 0]).is_err());
        assert!(assign_codes(&[3]).is_err());
        // Sparse entries are skipped.
        let c = assign_codes(&[0, 1, 0, 2, 2]).unwrap();
        assert_eq!(c, [(0, 1, 1), (0b10, 2, 3), (0b11, 2, 4)]);
        // No used entries: an empty book.
        assert!(assign_codes(&[0, 0]).unwrap().is_empty());
        // A complete tree with 32-bit codes.
        let mut deep: Vec<u8> = (1..=32).collect();
        deep.push(32);
        assert!(assign_codes(&deep).is_ok());
        deep.push(32);
        assert!(assign_codes(&deep).is_err());
    }

    #[test]
    fn float32_unpack_values() {
        // 1.0: mantissa 1 << 20, exponent 788 - 20.
        let one = (1u32 << 20) | (768 << 21);
        assert_eq!(float32_unpack(one), 1.0);
        assert_eq!(float32_unpack(one | 0x8000_0000), -1.0);
        assert_eq!(float32_unpack(3 | (788 << 21)), 3.0);
        assert_eq!(float32_unpack(0), 0.0);
        assert_eq!(float32_unpack(1 | (787 << 21)), 0.5);
    }

    #[test]
    fn lookup1_values_exact() {
        assert_eq!(lookup1_values(16, 2), 4);
        assert_eq!(lookup1_values(15, 2), 3);
        assert_eq!(lookup1_values(17, 2), 4);
        assert_eq!(lookup1_values(81, 4), 3);
        assert_eq!(lookup1_values(80, 4), 2);
        assert_eq!(lookup1_values(1, 8), 1);
        assert_eq!(lookup1_values(0, 3), 0);
        assert_eq!(lookup1_values(1 << 24, 1), 1 << 24);
        assert_eq!(lookup1_values((1 << 24) - 1, 3), 255);
        assert_eq!(lookup1_values(1 << 24, 3), 256);
        assert_eq!(lookup1_values(1000, 65535), 1);
        // Exhaustive against a plain search for small values.
        for entries in 0..400u32 {
            for dims in 1..6u32 {
                let mut r = 0u64;
                while (r + 1).pow(dims) <= entries as u64 {
                    r += 1;
                }
                assert_eq!(lookup1_values(entries, dims), r, "{entries} {dims}");
            }
        }
    }

    /// A VQ lookup for [`write_book`]: type, minimum, delta, value bits, sequence_p,
    /// multiplicands.
    pub(crate) type Lookup<'a> = (u32, f32, f32, u32, bool, &'a [u32]);

    /// Writes a codebook header: unordered, non-sparse unless some length is 0.
    pub(crate) fn write_book(w: &mut BitWriter, dims: u32, lengths: &[u8], lookup: Option<Lookup>) {
        w.put(0x56_4342, 24);
        w.put(dims as u64, 16);
        w.put(lengths.len() as u64, 24);
        w.put_bool(false);
        let sparse = lengths.contains(&0);
        w.put_bool(sparse);
        for &l in lengths {
            if sparse {
                w.put_bool(l > 0);
                if l == 0 {
                    continue;
                }
            }
            w.put(l as u64 - 1, 5);
        }
        match lookup {
            None => w.put(0, 4),
            Some((kind, min, delta, bits, seq, mults)) => {
                w.put(kind as u64, 4);
                w.put(float32_pack(min) as u64, 32);
                w.put(float32_pack(delta) as u64, 32);
                w.put(bits as u64 - 1, 4);
                w.put_bool(seq);
                for &m in mults {
                    w.put(m as u64, bits);
                }
            }
        }
    }

    /// Packs a float exactly representable with a 21-bit mantissa.
    pub(crate) fn float32_pack(v: f32) -> u32 {
        if v == 0.0 {
            return 0;
        }
        let sign = if v < 0.0 { 0x8000_0000 } else { 0 };
        let mut m = v.abs() as f64;
        let mut e = 788i32;
        while m < (1 << 20) as f64 {
            m *= 2.0;
            e -= 1;
        }
        while m >= (1 << 21) as f64 {
            m /= 2.0;
            e += 1;
        }
        assert_eq!(m.fract(), 0.0, "{v} not exact");
        sign | ((e as u32) << 21) | m as u32
    }

    /// Writes the codeword of `entry` (MSB first).
    pub(crate) fn write_code(w: &mut BitWriter, lengths: &[u8], entry: u32) {
        let codes = assign_codes(lengths).unwrap();
        let &(code, len, _) = codes.iter().find(|c| c.2 == entry).unwrap();
        for i in (0..len as u32).rev() {
            w.put(((code >> i) & 1) as u64, 1);
        }
    }

    fn parse(bytes: &[u8]) -> Result<Codebook> {
        let mut br = BitReader::new(bytes);
        Codebook::parse(&mut br, &mut Budget(MAX_SETUP_BYTES))
    }

    #[test]
    fn decodes_short_and_long_codes() {
        // Lengths up to 20 bits, so both the table and the search are used.
        let mut lengths: Vec<u8> = (1..=20).collect();
        lengths.push(20);
        let mut w = BitWriter::default();
        write_book(&mut w, 1, &lengths, None);
        let book = parse(&w.bytes).unwrap();
        let order = [20u32, 0, 5, 19, 3, 10, 11, 12, 1, 7];
        let mut w = BitWriter::default();
        for &e in &order {
            write_code(&mut w, &lengths, e);
        }
        let mut br = BitReader::new(&w.bytes);
        for &e in &order {
            assert_eq!(book.decode(&mut br), Ok(e));
        }
        // Eight one bits start a 9-bit code that the data does not complete.
        assert_eq!(book.decode(&mut BitReader::new(&[0xFF])), Err(Eop));
        // Twenty one bits are the last entry's code.
        assert_eq!(
            book.decode(&mut BitReader::new(&[0xFF, 0xFF, 0x0F])),
            Ok(20)
        );
    }

    #[test]
    fn single_entry_book_sinks_one_bit() {
        let mut w = BitWriter::default();
        write_book(&mut w, 1, &[0, 0, 1, 0], None);
        let book = parse(&w.bytes).unwrap();
        let data = [0b1010_0110u8];
        let mut br = BitReader::new(&data);
        for _ in 0..8 {
            assert_eq!(book.decode(&mut br), Ok(2));
        }
        assert_eq!(book.decode(&mut br), Err(Eop));
        // Length 2 for the single entry is illegal.
        let mut w = BitWriter::default();
        write_book(&mut w, 1, &[0, 2], None);
        assert!(parse(&w.bytes).is_err());
    }

    #[test]
    fn vq_lookup_types() {
        // Type 1, 2 dims, 9 entries -> 3 values per dimension, sequence_p off.
        let lengths = [3u8, 3, 3, 3, 3, 3, 4, 4, 3];
        assign_codes(&lengths).unwrap();
        let mut w = BitWriter::default();
        write_book(
            &mut w,
            2,
            &lengths,
            Some((1, -1.0, 0.5, 3, false, &[0, 2, 4])),
        );
        let book = parse(&w.bytes).unwrap();
        let v = book.values.as_ref().unwrap();
        // Entry e: element 0 uses e % 3, element 1 uses e / 3.
        let vals = [-1.0f32, 0.0, 1.0];
        for e in 0..9 {
            assert_eq!(v[e * 2], vals[e % 3]);
            assert_eq!(v[e * 2 + 1], vals[e / 3]);
        }
        // Type 1 with sequence_p: each element adds the previous.
        let mut w = BitWriter::default();
        write_book(
            &mut w,
            2,
            &lengths,
            Some((1, -1.0, 0.5, 3, true, &[0, 2, 4])),
        );
        let book = parse(&w.bytes).unwrap();
        let v = book.values.as_ref().unwrap();
        for e in 0..9 {
            assert_eq!(v[e * 2], vals[e % 3]);
            assert_eq!(v[e * 2 + 1], vals[e % 3] + vals[e / 3]);
        }
        // Type 2: explicit values.
        let mults: Vec<u32> = (0..18).collect();
        let mut w = BitWriter::default();
        write_book(&mut w, 2, &lengths, Some((2, 0.0, 1.0, 5, false, &mults)));
        let book = parse(&w.bytes).unwrap();
        let v = book.values.as_ref().unwrap();
        assert_eq!(v.len(), 18);
        assert!(v.iter().enumerate().all(|(i, &x)| x == i as f32));
        let mut w = BitWriter::default();
        write_code(&mut w, &lengths, 7);
        let mut br = BitReader::new(&w.bytes);
        assert_eq!(book.decode_vq(&mut br), Ok(&[14.0f32, 15.0][..]));
    }

    #[test]
    fn hostile_headers_fail_cleanly() {
        // A huge ordered book: one run of 2^24 - 1 entries with length 1.
        let mut w = BitWriter::default();
        w.put(0x56_4342, 24);
        w.put(1, 16);
        w.put((1 << 24) - 1, 24);
        w.put_bool(true);
        w.put(0, 5);
        w.put((1 << 24) - 1, 24);
        assert!(parse(&w.bytes).is_err());
        // An unordered book claiming more entries than there are bits.
        let mut w = BitWriter::default();
        w.put(0x56_4342, 24);
        w.put(1, 16);
        w.put(100_000, 24);
        w.put(0, 8);
        assert!(parse(&w.bytes).is_err());
        // A VQ book whose table would need a gigabyte: 4096 entries of 65535 dimensions.
        let mut w = BitWriter::default();
        w.put(0x56_4342, 24);
        w.put(65535, 16);
        w.put(4096, 24);
        w.put_bool(true);
        w.put(11, 5);
        w.put(4096, 13);
        w.put(1, 4);
        w.put(0, 32);
        w.put(0, 32);
        w.put(0, 4);
        w.put_bool(false);
        w.put(0, 64);
        assert!(parse(&w.bytes).is_err());
        // The same book with one dimension is fine.
        let mut w = BitWriter::default();
        w.put(0x56_4342, 24);
        w.put(1, 16);
        w.put(4096, 24);
        w.put_bool(true);
        w.put(11, 5);
        w.put(4096, 13);
        w.put(1, 4);
        w.put(0, 32);
        w.put(0, 32);
        w.put(0, 4);
        w.put_bool(false);
        for _ in 0..2048 {
            w.put(0, 32);
        }
        assert!(parse(&w.bytes).is_ok());
        // Every truncation of a valid book fails without panicking.
        let lengths = [3u8, 3, 3, 3, 3, 3, 4, 4, 3];
        let mut w = BitWriter::default();
        write_book(
            &mut w,
            2,
            &lengths,
            Some((1, -1.0, 0.5, 3, false, &[0, 2, 4])),
        );
        for cut in 0..w.bytes.len() - 1 {
            assert!(parse(&w.bytes[..cut]).is_err(), "cut {cut}");
        }
    }
}
