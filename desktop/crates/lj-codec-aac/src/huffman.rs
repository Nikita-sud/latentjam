// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A Huffman code of the standard built once from its (length, codeword, value) rows:
//! `ljaac::HuffTable` of the phone decoder. The phone walks a binary tree bit by bit; here the
//! next bits index a table, and the tree is walked only near the end of the data and for bits
//! that name no codeword, so that what is read there (and what the reader's state is
//! afterwards) stays the tree's.

use crate::bits::BitReader;
use crate::tables::HuffRow;

#[derive(Clone, Copy, Debug)]
struct Node {
    child: [i32; 2],
    /// Index of the row this leaf stands for.
    row: Option<u16>,
}

/// What the next [`FIRST`] bits name: a codeword of `length` bits standing for row `row`; or,
/// with `more` set, the start of longer codewords, told apart by the next `more` bits, which
/// index the table from `row` on. `length` 0 (and `more` 0) is no codeword.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    row: u16,
    length: u8,
    more: u8,
}

/// Bits the first look-up takes.
const FIRST: u32 = 9;

#[derive(Debug)]
pub struct HuffTable {
    rows: &'static [HuffRow],
    nodes: Vec<Node>,
    entries: Vec<Entry>,
}

impl HuffTable {
    pub fn new(rows: &'static [HuffRow]) -> Self {
        let mut nodes = vec![Node {
            child: [-1, -1],
            row: None,
        }];
        for (r, row) in rows.iter().enumerate() {
            let mut at = 0usize;
            for b in (0..row.length as u32).rev() {
                let bit = ((row.code >> b) & 1) as usize;
                if nodes[at].child[bit] < 0 {
                    nodes[at].child[bit] = nodes.len() as i32;
                    nodes.push(Node {
                        child: [-1, -1],
                        row: None,
                    });
                }
                at = nodes[at].child[bit] as usize;
            }
            nodes[at].row = Some(r as u16);
        }
        HuffTable {
            rows,
            nodes,
            entries: Self::entries(rows),
        }
    }

    fn entries(rows: &[HuffRow]) -> Vec<Entry> {
        let mut entries = vec![Entry::default(); 1 << FIRST];
        let fill = |entries: &mut [Entry], code: u32, free: u32, entry: Entry| {
            for e in &mut entries[(code as usize) << free..((code as usize) + 1) << free] {
                *e = entry;
            }
        };
        for (r, row) in rows.iter().enumerate() {
            let length = row.length as u32;
            let entry = Entry {
                row: r as u16,
                length: row.length,
                more: 0,
            };
            if length <= FIRST {
                fill(&mut entries, row.code, FIRST - length, entry);
                continue;
            }
            let start = row.code >> (length - FIRST);
            if entries[start as usize].more == 0 {
                // As many more bits as the longest codeword that starts so.
                let more = rows
                    .iter()
                    .filter(|o| {
                        let l = o.length as u32;
                        l > FIRST && o.code >> (l - FIRST) == start
                    })
                    .map(|o| o.length as u32 - FIRST)
                    .max()
                    .unwrap_or(0);
                entries[start as usize] = Entry {
                    row: entries.len() as u16,
                    length: 0,
                    more: more as u8,
                };
                entries.resize(entries.len() + (1 << more), Entry::default());
            }
            let Entry { row: at, more, .. } = entries[start as usize];
            let rest = length - FIRST;
            fill(
                &mut entries[at as usize..],
                row.code & ((1 << rest) - 1),
                more as u32 - rest,
                entry,
            );
        }
        entries
    }

    /// The row the bits at the top of `word` name and the codeword's length, or `None`.
    #[inline]
    fn find(&self, word: u64) -> Option<(usize, u32)> {
        let mut e = *self.entries.get((word >> (64 - FIRST)) as usize)?;
        if e.length == 0 {
            if e.more == 0 {
                return None;
            }
            let next = (word << FIRST) >> (64 - e.more as u32);
            e = *self.entries.get(e.row as usize + next as usize)?;
            if e.length == 0 {
                return None;
            }
        }
        Some((e.row as usize, e.length as u32))
    }

    /// The row's values, or `None` when the bits name no codeword (or run past the end).
    #[inline]
    pub fn decode(&self, bits: &mut BitReader) -> Option<&'static [i16; 4]> {
        if let Some((row, length)) = bits.peek().and_then(|w| self.find(w)) {
            bits.take(length);
            let rows: &'static [HuffRow] = self.rows;
            return rows.get(row).map(|r| &r.value);
        }
        self.walk(bits)
    }

    /// [`decode`](Self::decode) bit by bit.
    #[cold]
    pub(crate) fn walk(&self, bits: &mut BitReader) -> Option<&'static [i16; 4]> {
        let rows: &'static [HuffRow] = self.rows;
        let mut at = 0usize;
        loop {
            let node = &self.nodes[at];
            if let Some(r) = node.row {
                return Some(&rows[r as usize].value);
            }
            if bits.overrun() {
                return None;
            }
            let next = node.child[bits.bit() as usize];
            if next < 0 {
                return None;
            }
            at = next as usize;
        }
    }
}

/// One codeword of a spectral codebook.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spectral {
    /// Its two or four values.
    pub value: [i8; 4],
    /// Its bits; 0: no codeword (or, in the table, see `with_signs`).
    pub length: u8,
    /// Its bits and those of the signs after it. In the table with `length` 0: how many more
    /// bits tell longer codewords apart, in the entries from `at` on.
    pub with_signs: u8,
    at: u16,
}

/// A spectral codebook: the same table with the values in it, so that one look gives all the
/// spectrum's inner loop needs.
#[derive(Debug)]
pub struct SpectralTable {
    code: HuffTable,
    entries: Vec<Spectral>,
}

impl SpectralTable {
    /// `signs`: a sign bit follows the codeword for each value that is not 0.
    pub fn new(rows: &'static [HuffRow], signs: bool) -> Self {
        let code = HuffTable::new(rows);
        let entries = code
            .entries
            .iter()
            .map(|e| {
                if e.length == 0 {
                    return Spectral {
                        with_signs: e.more,
                        at: e.row,
                        ..Spectral::default()
                    };
                }
                // No codebook has a value a byte does not hold.
                let value = rows[e.row as usize].value.map(|v| v as i8);
                let some = value.iter().filter(|&&v| signs && v != 0).count() as u8;
                Spectral {
                    value,
                    length: e.length,
                    with_signs: e.length + some,
                    at: 0,
                }
            })
            .collect();
        SpectralTable { code, entries }
    }

    /// The codeword at the top of `word` (see [`BitReader::peek`]).
    #[inline]
    pub fn look_up(&self, word: u64) -> Option<Spectral> {
        let mut e = *self.entries.get((word >> (64 - FIRST)) as usize)?;
        if e.length == 0 {
            // No codeword has `with_signs` 0 here, and finds nothing either.
            let next = (word << FIRST) >> 1 >> (63 - e.with_signs as u32 % 64);
            e = *self.entries.get(e.at as usize + next as usize)?;
            if e.length == 0 || e.length as u32 <= FIRST {
                return None;
            }
        }
        Some(e)
    }

    /// See [`HuffTable::decode`].
    pub fn decode(&self, bits: &mut BitReader) -> Option<&'static [i16; 4]> {
        self.code.decode(bits)
    }
}
