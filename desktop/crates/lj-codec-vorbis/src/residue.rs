// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Residues: the fine spectral detail, VQ-coded in partitions over up to eight passes
//! (spec section 8). Types 0 and 1 code each vector on its own; type 2 interleaves all of them
//! into one vector first.

use lj_core::Result;

use crate::bits::{BitReader, Eop};
use crate::codebook::{bad, need, Codebook};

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

    /// Decodes the vectors of one submap into `vecs` (each `n` long, all zeros). `skip[j]`
    /// marks vectors not to decode. An end of packet keeps what was decoded so far.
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
            let _ = self.decode_core(
                br,
                books,
                vecs,
                skip,
                n,
                self.kind == 0,
                &mut scratch.classes,
            );
            return;
        }
        // Type 2: if any vector is to be decoded, all are, as one interleaved vector.
        if skip.iter().all(|&s| s) {
            return;
        }
        let ch = vecs.len();
        let total = n * ch;
        let mut inter = std::mem::take(&mut scratch.interleaved);
        inter.clear();
        inter.resize(total, 0.0);
        {
            let mut one: [&mut [f32]; 1] = [&mut inter[..]];
            let _ = self.decode_core(
                br,
                books,
                &mut one,
                &[false],
                total,
                false,
                &mut scratch.classes,
            );
        }
        if ch == 2 {
            if let [a, b] = vecs {
                for ((pair, x), y) in inter
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(a.iter_mut())
                    .zip(b.iter_mut())
                {
                    *x = pair[0];
                    *y = pair[1];
                }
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

    #[allow(clippy::too_many_arguments)]
    fn decode_core(
        &self,
        br: &mut BitReader,
        books: &[Codebook],
        vecs: &mut [&mut [f32]],
        skip: &[bool],
        actual: usize,
        format0: bool,
        classes: &mut Vec<u8>,
    ) -> std::result::Result<(), Eop> {
        let begin = (self.begin as usize).min(actual);
        let end = (self.end as usize).min(actual);
        let psize = self.part_size as usize;
        let parts = end.saturating_sub(begin) / psize;
        if parts == 0 {
            return Ok(());
        }
        let Some(classbook) = books.get(self.classbook as usize) else {
            return Ok(());
        };
        let cpc = classbook.dims;
        let ch = vecs.len();
        classes.clear();
        classes.resize(ch * parts, 0);
        for pass in 0..8 {
            if !self.pass_used[pass] {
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
                                classes[j * parts + pc + i] = (temp % self.classifications) as u8;
                            }
                            temp /= self.classifications;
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
                        let b = self.books.get(class).map_or(-1, |row| row[pass]);
                        if b < 0 {
                            continue;
                        }
                        let Some(book) = books.get(b as usize) else {
                            continue;
                        };
                        let off = begin + pc * psize;
                        if format0 {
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
}

/// Format 0: the codebook's dimensions are interleaved across the partition (spec 8.6.3).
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
#[inline]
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

/// A partition of whole vectors of `D` values, `book`'s dimensions.
fn add_vectors<const D: usize>(
    book: &Codebook,
    br: &mut BitReader,
    part: &mut [f32],
) -> std::result::Result<(), Eop> {
    // A reader of our own stays in registers.
    let mut own = br.clone();
    let mut result = Ok(());
    for to in part.as_chunks_mut::<D>().0 {
        let Some(from) = book.decode_vq(&mut own).ok().and_then(|v| v.first_chunk()) else {
            result = Err(Eop);
            break;
        };
        let from: &[f32; D] = from;
        for (d, &x) in to.iter_mut().zip(from) {
            *d += x;
        }
    }
    *br = own;
    result
}
