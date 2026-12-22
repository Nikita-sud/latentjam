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
    /// Its two or four values, as bytes from the lowest on.
    value: u32,
    /// Its bits; 0: no codeword (or, in the table, see `with_signs`).
    length: u8,
    /// Its bits and those of the signs after it. In the table with `length` 0: how many more
    /// bits tell longer codewords apart, in the entries from `at` on.
    with_signs: u8,
    /// Where in [`SIGNS`] the signs of its values are, and [`ESCAPE`].
    at: u16,
}

/// Set in [`Spectral::at`] where a value is 16.
const ESCAPE: u16 = 0x8000;

/// For each choice of values that have a sign and each next four bits: all ones in the bytes of
/// the values that are negative, when the signs come one by one from the highest bit on. (The
/// last sixteen are never used: with them an index of a byte and four bits is always inside.)
static SIGNS: [u32; 256 + 16] = {
    let mut table = [0u32; 256 + 16];
    let mut i = 0;
    while i < 256 {
        let (signed, bits) = (i >> 4, i & 15);
        let (mut value, mut taken) = (0, 0);
        while value < 4 {
            if signed >> value & 1 != 0 {
                if bits << taken & 8 != 0 {
                    table[i] |= 0xff << (8 * value);
                }
                taken += 1;
            }
            value += 1;
        }
        i += 1;
    }
    table
};

impl Spectral {
    /// Its bits and those of its signs.
    #[inline(always)]
    pub fn bits(&self) -> u32 {
        self.with_signs as u32
    }

    /// Whether a value is 16, which in codebook 11 means that more of it follows.
    #[inline(always)]
    pub fn escapes(&self) -> bool {
        self.at & ESCAPE != 0
    }

    /// The values with the signs that follow the codeword at the top of `word`, a byte each.
    #[inline(always)]
    pub fn signed(&self, word: u64) -> u32 {
        let next = (word << (self.length % 64) >> 60) as usize;
        let minus = SIGNS[self.at as u8 as usize + next];
        // -x is !x + 1: no byte overflows, for no value that is negated is 0.
        (self.value ^ minus).wrapping_add(minus & 0x0101_0101)
    }

    /// The values without signs, or of a codebook whose values have them.
    #[inline(always)]
    pub fn plain(&self) -> u32 {
        self.value
    }
}

/// A spectral codebook: the same table with the values in it, so that one look gives all the
/// spectrum's inner loop needs.
#[derive(Debug)]
pub struct SpectralTable {
    code: HuffTable,
    first: Box<[Spectral; 1 << FIRST]>,
    /// The entries for the codewords longer than that, after one that is none.
    more: Vec<Spectral>,
}

impl SpectralTable {
    /// `signs`: a sign bit follows the codeword for each value that is not 0.
    pub fn new(rows: &'static [HuffRow], signs: bool) -> Self {
        let code = HuffTable::new(rows);
        let mut entries = code.entries.iter().map(|e| {
            if e.length == 0 {
                return Spectral {
                    with_signs: e.more,
                    // From 1 on; 0, for no codeword, is an entry of its own that is none.
                    at: (e.row + 1).saturating_sub(1 << FIRST),
                    ..Spectral::default()
                };
            }
            // No codebook has a value a byte does not hold.
            let value = rows[e.row as usize].value.map(|v| v as i8);
            let signed = (0..4).filter(|&i| signs && value[i] != 0);
            let some = signed.clone().count() as u8;
            let escape = if value.contains(&16) { ESCAPE } else { 0 };
            Spectral {
                value: u32::from_le_bytes(value.map(|v| v as u8)),
                length: e.length,
                with_signs: e.length + some,
                at: signed.fold(0, |all, i| all | 16 << i) | escape,
            }
        });
        let first = entries.by_ref().take(1 << FIRST).collect::<Vec<_>>();
        let first = first.into_boxed_slice().try_into().expect("a whole table");
        let more = [Spectral::default()].into_iter().chain(entries).collect();
        SpectralTable { code, first, more }
    }

    /// The codeword at the top of `word` (see [`BitReader::peek`]).
    #[inline(always)]
    pub fn look_up(&self, word: u64) -> Option<Spectral> {
        let mut e = self.first[(word >> (64 - FIRST)) as usize];
        if e.length == 0 {
            // No codeword has `with_signs` 0 here, and finds the entry that is none.
            let next = (word << FIRST) >> 1 >> (63 - e.with_signs as u32 % 64);
            e = *self.more.get(e.at as usize + next as usize)?;
            if e.length == 0 {
                return None;
            }
        }
        Some(e)
    }

    /// The most bits a codeword takes with its signs.
    #[cfg(test)]
    pub fn longest(&self) -> u32 {
        let codes = self.first.iter().chain(&self.more);
        let codes = codes.filter(|c| c.length != 0);
        codes.map(Spectral::bits).max().expect("a codeword")
    }

    /// See [`HuffTable::decode`].
    pub fn decode(&self, bits: &mut BitReader) -> Option<&'static [i16; 4]> {
        self.code.decode(bits)
    }
}
