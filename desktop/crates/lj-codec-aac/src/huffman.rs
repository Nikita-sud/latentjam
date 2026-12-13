// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A Huffman code of the standard as a binary tree built once from its (length, codeword,
//! value) rows: `ljaac::HuffTable` of the phone decoder.

use crate::bits::BitReader;
use crate::tables::HuffRow;

#[derive(Clone, Copy, Debug)]
struct Node {
    child: [i32; 2],
    /// Index of the row this leaf stands for.
    row: Option<u16>,
}

#[derive(Debug)]
pub struct HuffTable {
    rows: &'static [HuffRow],
    nodes: Vec<Node>,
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
        HuffTable { rows, nodes }
    }

    /// The row's values, or `None` when the bits name no codeword (or run past the end).
    #[inline]
    pub fn decode(&self, bits: &mut BitReader) -> Option<&'static [i16; 4]> {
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
