// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Residues: the fine spectral detail, VQ-coded in partitions over up to eight passes
//! (spec section 8). Types 0 and 1 code each vector on its own; type 2 interleaves all of them
//! into one vector first.

use lj_core::Result;

use crate::bits::{BitReader, Eop};
use crate::codebook::{bad, need, Codebook, FAST_BITS, MORE_BITS};
use crate::synth::part_pairs;

pub(crate) struct Residue {
    kind: u16,
    begin: u32,
    end: u32,
    part_size: u32,
    classifications: u32,
    classbook: u8,
    /// Book per class and pass; -1 for none.
    books: Vec<[i16; 8]>,
    /// Passes after the first that use any book (pass 0 always reads the classes).
    pass_used: [bool; 8],
}

/// Working memory reused across packets.
#[derive(Default)]
pub(crate) struct ResidueScratch {
    classes: Vec<u8>,
    interleaved: Vec<f32>,
}

impl Residue {
    pub(crate) fn parse(br: &mut BitReader, books: &[Codebook]) -> Result<Residue> {
        let kind = need(br.read(16))? as u16;
        if kind > 2 {
            return Err(bad("reserved residue type"));
        }
        let begin = need(br.read(24))?;
        let end = need(br.read(24))?;
        let part_size = need(br.read(24))? + 1;
        let classifications = need(br.read(6))? + 1;
        let classbook = need(br.read(8))?;
        let cb = books
            .get(classbook as usize)
            .ok_or_else(|| bad("residue names a missing codebook"))?;
        // Zero dimensions would never advance the partition counter.
        if cb.dims == 0 {
            return Err(bad("residue class book has no dimensions"));
        }
        let combos = (classifications as u64).checked_pow(cb.dims.min(64) as u32);
        if (cb.dims > 64 && classifications > 1) || combos.is_none_or(|c| c > cb.entries as u64) {
            return Err(bad("residue class book too small for its classes"));
        }
        let mut cascade = Vec::with_capacity(classifications as usize);
        for _ in 0..classifications {
            let low = need(br.read(3))?;
            let high = if need(br.read_bool())? {
                need(br.read(5))?
            } else {
                0
            };
            cascade.push(high * 8 + low);
        }
        let mut list = Vec::with_capacity(classifications as usize);
        let mut pass_used = [false; 8];
        pass_used[0] = true;
        for &c in &cascade {
            let mut row = [-1i16; 8];
            for (j, slot) in row.iter_mut().enumerate() {
                if c & (1 << j) != 0 {
                    let b = need(br.read(8))?;
                    let book = books
                        .get(b as usize)
                        .ok_or_else(|| bad("residue names a missing codebook"))?;
                    if book.values.is_none() {
                        return Err(bad("residue book without a value mapping"));
                    }
                    *slot = b as i16;
                    pass_used[j] = true;
                }
            }
            list.push(row);
        }
        Ok(Residue {
            kind,
            begin,
            end,
            part_size,
            classifications,
            classbook: classbook as u8,
            books: list,
            pass_used,
        })
    }

    /// Decodes the vectors of one submap into `vecs` (each `n` long, whose values are
    /// overwritten). `skip[j]` marks vectors not to decode, which become zeros. An end of packet keeps what was decoded so far.
    pub(crate) fn decode(
        &self,
        br: &mut BitReader,
        books: &[Codebook],
        vecs: &mut [&mut [f32]],
        skip: &[bool],
        n: usize,
        scratch: &mut ResidueScratch,
    ) {
        if self.kind != 2 {
            for v in vecs.iter_mut() {
                v.fill(0.0);
            }
            let _ = decode_core(self, br, books, vecs, skip, n, &mut scratch.classes);
            return;
        }
        // Type 2: if any vector is to be decoded, all are, as one interleaved vector.
        if skip.iter().all(|&s| s) {
            for v in vecs.iter_mut() {
                v.fill(0.0);
            }
            return;
        }
        let ch = vecs.len();
        let total = n * ch;
        let mut inter = std::mem::take(&mut scratch.interleaved);
        inter.clear();
        inter.resize(total, 0.0);
        {
            let mut one: [&mut [f32]; 1] = [&mut inter[..]];
            let classes = &mut scratch.classes;
            let _ = decode_core(self, br, books, &mut one, &[false], total, classes);
        }
        if ch == 2 {
            if let [a, b] = vecs {
                part_pairs(a, b, &inter);
            }
        } else {
            for (j, v) in vecs.iter_mut().enumerate() {
                for (x, all) in v.iter_mut().zip(inter.chunks_exact(ch)) {
                    *x = all[j];
                }
            }
        }
        scratch.interleaved = inter;
    }
}

lj_codecs::widest! {
    /// Decodes types 0 and 1, and type 2 as one vector, adding to `vecs`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn decode_core(
        r: &Residue,
        br: &mut BitReader,
        books: &[Codebook],
        vecs: &mut [&mut [f32]],
        skip: &[bool],
        actual: usize,
        classes: &mut Vec<u8>,
    ) -> std::result::Result<(), Eop> = decode_core_any
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn decode_core_any(
    r: &Residue,
    br: &mut BitReader,
    books: &[Codebook],
    vecs: &mut [&mut [f32]],
    skip: &[bool],
    actual: usize,
    classes: &mut Vec<u8>,
) -> std::result::Result<(), Eop> {
    let begin = (r.begin as usize).min(actual);
    let end = (r.end as usize).min(actual);
    let psize = r.part_size as usize;
    let parts = end.saturating_sub(begin) / psize;
    if parts == 0 {
        return Ok(());
    }
    let Some(classbook) = books.get(r.classbook as usize) else {
        return Ok(());
    };
    let cpc = classbook.dims;
    let ch = vecs.len();
    classes.clear();
    classes.resize(ch * parts, 0);
    for pass in 0..8 {
        if !r.pass_used[pass] {
            continue;
        }
        let mut pc = 0;
        while pc < parts {
            if pass == 0 {
                for j in 0..ch {
                    if skip.get(j).copied().unwrap_or(true) {
                        continue;
                    }
                    let mut temp = classbook.decode(br)?;
                    for i in (0..cpc).rev() {
                        if pc + i < parts {
                            classes[j * parts + pc + i] = (temp % r.classifications) as u8;
                        }
                        temp /= r.classifications;
                    }
                }
            }
            for _ in 0..cpc {
                if pc >= parts {
                    break;
                }
                for (j, v) in vecs.iter_mut().enumerate() {
                    if skip.get(j).copied().unwrap_or(true) {
                        continue;
                    }
                    let class = classes[j * parts + pc] as usize;
                    let b = r.books.get(class).map_or(-1, |row| row[pass]);
                    if b < 0 {
                        continue;
                    }
                    let Some(book) = books.get(b as usize) else {
                        continue;
                    };
                    let off = begin + pc * psize;
                    if r.kind == 0 {
                        partition0(book, br, v, off, psize)?;
                    } else {
                        partition1(book, br, v, off, psize)?;
                    }
                }
                pc += 1;
            }
        }
    }
    Ok(())
}

/// Format 0: the codebook's dimensions are interleaved across the partition (spec 8.6.3).
#[inline(always)]
fn partition0(
    book: &Codebook,
    br: &mut BitReader,
    v: &mut [f32],
    off: usize,
    psize: usize,
) -> std::result::Result<(), Eop> {
    let dims = book.dims.max(1);
    let step = psize / dims;
    for i in 0..step {
        let vals = book.decode_vq(br)?;
        for (j, &x) in vals.iter().enumerate() {
            if let Some(d) = v.get_mut(off + i + j * step) {
                *d += x;
            }
        }
    }
    Ok(())
}

/// Format 1: values in order (spec 8.6.4).
#[inline(always)]
fn partition1(
    book: &Codebook,
    br: &mut BitReader,
    v: &mut [f32],
    off: usize,
    psize: usize,
) -> std::result::Result<(), Eop> {
    let dims = book.dims.max(1);
    if psize.is_multiple_of(dims) {
        if let Some(part) = v.get_mut(off..off + psize) {
            match dims {
                1 => return add_vectors::<1>(book, br, part),
                2 => return add_vectors::<2>(book, br, part),
                4 => return add_vectors::<4>(book, br, part),
                8 => return add_vectors::<8>(book, br, part),
                _ => {}
            }
            for chunk in part.chunks_exact_mut(dims) {
                let vals = book.decode_vq(br)?;
                for (d, &x) in chunk.iter_mut().zip(vals) {
                    *d += x;
                }
            }
            return Ok(());
        }
    }
    // A partition that is not a multiple of the dimensions (or runs past the vector): the
    // spec's loop writes whole vectors, so the last one spills into what follows.
    let mut i = 0;
    while i < psize {
        let vals = book.decode_vq(br)?;
        for &x in vals {
            if let Some(d) = v.get_mut(off + i) {
                *d += x;
            }
            i += 1;
        }
    }
    Ok(())
}

/// Codewords read from one filling of the bit reader's cache.
const A_LOOK: usize = 4;
const _: () = assert!(A_LOOK as u32 * FAST_BITS <= 56 && FAST_BITS + MORE_BITS <= 32);

/// A partition of whole vectors of `D` values, `book`'s dimensions.
#[inline(always)]
fn add_vectors<const D: usize>(
    book: &Codebook,
    br: &mut BitReader,
    part: &mut [f32],
) -> std::result::Result<(), Eop> {
    let values = book.values.as_deref().ok_or(Eop)?.as_chunks::<D>().0;
    let (looks, last) = part.as_chunks_mut::<D>().0.as_chunks_mut::<A_LOOK>();
    // A reader of our own stays in registers: the slow way takes and gives it whole.
    let mut own = br.clone();
    let mut result = Ok(());
    'part: {
        for look in looks {
            // Near the packet's end every codeword goes the slow way, which looks for the end.
            let mut full = own.top_up();
            for to in look {
                let mut known = if full {
                    book.short(own.cached(FAST_BITS))
                } else {
                    0
                };
                if known & 63 == 0 {
                    let (reader, longer) = long_codeword(book, own, full);
                    own = reader;
                    // The packet may not have had enough left for the rest of the look.
                    full = full && own.holds(A_LOOK as u32 * FAST_BITS);
                    let Ok(longer) = longer else {
                        result = Err(Eop);
                        break 'part;
                    };
                    known = longer << 6;
                } else {
                    own.take_cached(known);
                }
                let Some(from) = values.get((known >> 6) as usize) else {
                    result = Err(Eop);
                    break 'part;
                };
                for (d, &x) in to.iter_mut().zip(from) {
                    *d += x;
                }
            }
        }
        for to in last {
            let (reader, entry) = long_codeword(book, own, false);
            own = reader;
            let Some(from) = entry.ok().and_then(|e| values.get(e as usize)) else {
                result = Err(Eop);
                break 'part;
            };
            for (d, &x) in to.iter_mut().zip(from) {
                *d += x;
            }
        }
    }
    *br = own;
    result
}

/// The entry of the next codeword, of any length, and the reader after it: with `full`, one with
/// its cache filled again, as far as the packet goes.
#[inline(never)]
fn long_codeword<'a>(
    book: &Codebook,
    mut br: BitReader<'a>,
    full: bool,
) -> (BitReader<'a>, std::result::Result<u32, Eop>) {
    let entry = book.decode(&mut br);
    if full {
        br.fill();
    }
    (br, entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::tests::BitWriter;
    use crate::codebook::{assign_codes, Budget, MAX_SETUP_BYTES};
    use std::collections::HashMap;

    /// Codeword lengths of a random full tree: skewed ones have few short and many long codes.
    fn lengths(rnd: &mut impl FnMut(u32) -> u32, leaves: usize, skewed: bool) -> Vec<u8> {
        let mut v = vec![1u8, 1];
        while v.len() < leaves {
            let i = if skewed && rnd(4) > 0 {
                v.len() - 1
            } else {
                rnd(v.len() as u32) as usize
            };
            if v[i] < 32 {
                v[i] += 1;
                v.push(v[i]);
            }
        }
        v
    }

    fn book(lengths: &[u8], dims: usize, values: &[u8]) -> Codebook {
        let mut w = BitWriter::default();
        w.put(0x56_4342, 24);
        w.put(dims as u64, 16);
        w.put(lengths.len() as u64, 24);
        w.put(0, 2);
        for &l in lengths {
            w.put(u64::from(l) - 1, 5);
        }
        // One value for each place of each vector; from -128 in steps of 1.
        w.put(2, 4);
        w.put(1 << 31 | 788 << 21 | 128, 32);
        w.put(788 << 21 | 1, 32);
        w.put(7, 4);
        w.put(0, 1);
        for &v in values {
            w.put(u64::from(v), 8);
        }
        Codebook::parse(&mut BitReader::new(&w.bytes), &mut Budget(MAX_SETUP_BYTES)).unwrap()
    }

    /// Reads partitions of `psizes` values with `partition1` and bit by bit, and holds them to be
    /// the same; the longest codeword met.
    fn compare(
        book: &Codebook,
        codes: &HashMap<(u32, u8), u32>,
        values: &[u8],
        dims: usize,
        data: &[u8],
        psizes: &[usize],
    ) -> u8 {
        let mut longest = 0;
        let mut br = BitReader::new(data);
        let mut at = 0;
        for &psize in psizes {
            let mut got = vec![0.5f32; psize + 2];
            let mut want = got.clone();
            let result = partition1(book, &mut br, &mut got, 1, psize);
            let mut ended = false;
            'vectors: for to in want[1..=psize].chunks_exact_mut(dims) {
                let (mut code, mut len) = (0, 0);
                let entry = loop {
                    let Some(byte) = data.get(at / 8) else {
                        ended = true;
                        break 'vectors;
                    };
                    code = code << 1 | u32::from(byte >> (at % 8) & 1);
                    at += 1;
                    len += 1;
                    if let Some(&entry) = codes.get(&(code, len)) {
                        break entry as usize;
                    }
                };
                longest = longest.max(len);
                for (to, &v) in to.iter_mut().zip(&values[entry * dims..]) {
                    *to += f32::from(v) - 128.0;
                }
            }
            assert_eq!(got, want, "{data:x?}");
            assert_eq!(result.is_err(), ended, "{data:x?}");
        }
        longest
    }

    /// Long codewords near the packet's end leave fewer bits than the rest of a look may take.
    #[test]
    fn long_codewords_near_the_end_leave_no_bits_to_invent() {
        // One codeword of each length to 31, two of 32.
        let lengths: Vec<u8> = (1..=32).chain([32]).collect();
        let values: Vec<u8> = (0..33).map(|v| v * 3 + 1).collect();
        let book = book(&lengths, 1, &values);
        let codes: HashMap<(u32, u8), u32> = (assign_codes(&lengths).unwrap().iter())
            .map(|&(code, len, entry)| ((code, len), entry))
            .collect();
        let known = [0xff, 0xff, 0xbf, 0xff, 0xff, 0xdf, 0x7f, 0xff];
        compare(&book, &codes, &values, 1, &known, &[4, 4]);
        let mut seed = 9u64;
        for _ in 0..200_000 {
            let mut next = || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                seed >> 33
            };
            // Nearly all ones: few and long codewords.
            let data: Vec<u8> = (0..8 + next() % 9)
                .map(|_| match next() % 3 {
                    0 => !(1u8 << (next() % 8)),
                    _ => 0xff,
                })
                .collect();
            compare(&book, &codes, &values, 1, &data, &[4, 8, 5]);
        }
    }

    /// Partitions read from any bytes hold what codewords taken bit by bit give, up to the very
    /// end of the data and with codewords of every length.
    #[test]
    fn partitions_are_codewords_bit_by_bit() {
        let mut seed = 5u64;
        let mut rnd = move |n: u32| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 33) % u64::from(n)) as u32
        };
        let mut longest = 0;
        for round in 0..400 {
            let dims = [1, 2, 4, 8, 3][round % 5];
            let leaves = 2 + rnd([6, 60, 600, 6000][round / 5 % 4]) as usize;
            let lengths = lengths(&mut rnd, leaves, round % 3 == 0);
            let values: Vec<u8> = (0..leaves * dims).map(|_| rnd(256) as u8).collect();
            let book = book(&lengths, dims, &values);
            let codes: HashMap<(u32, u8), u32> = assign_codes(&lengths)
                .unwrap()
                .iter()
                .map(|&(code, len, entry)| ((code, len), entry))
                .collect();
            let ones = round % 2 == 0;
            let data: Vec<u8> = (0..rnd(300))
                .map(|_| {
                    if ones {
                        (rnd(256) | rnd(256) | rnd(256)) as u8
                    } else {
                        rnd(256) as u8
                    }
                })
                .collect();
            let psizes: Vec<usize> = (0..40).map(|_| dims * (1 + rnd(20) as usize)).collect();
            let seen = compare(&book, &codes, &values, dims, &data, &psizes);
            longest = longest.max(seen);
        }
        assert!(longest > 20, "{longest}");
    }
}
