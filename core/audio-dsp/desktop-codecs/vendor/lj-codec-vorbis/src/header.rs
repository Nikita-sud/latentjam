// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! The three header packets (spec 4.2): identification, comment (only checked and skipped;
//! tags are read elsewhere) and setup.

use lj_core::{Error, Result};

use crate::bits::{ilog, BitReader};
use crate::codebook::{bad, need, Budget, Codebook, MAX_SETUP_BYTES};
use crate::floor::Floor;
use crate::residue::Residue;

/// Sample rates above this are refused, as in WAVE files: buffers are sized by the rate.
const MAX_RATE: u32 = 4_000_000;

/// What the identification header says about the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ident {
    pub channels: u8,
    pub sample_rate: u32,
    pub bitrate_maximum: i32,
    pub bitrate_nominal: i32,
    pub bitrate_minimum: i32,
    /// Short and long block sizes.
    pub blocksize: [usize; 2],
}

/// Header packet type (1, 3 or 5) when `p` starts like a Vorbis header.
pub(crate) fn header_type(p: &[u8]) -> Option<u8> {
    match p {
        [t, b'v', b'o', b'r', b'b', b'i', b's', ..] if t & 1 == 1 => Some(*t),
        _ => None,
    }
}

/// True for a Vorbis identification header packet.
pub fn is_ident_packet(p: &[u8]) -> bool {
    header_type(p) == Some(1) && p.len() >= 30
}

pub(crate) fn parse_ident(p: &[u8]) -> Result<Ident> {
    if header_type(p) != Some(1) {
        return Err(bad("first packet is not an identification header"));
    }
    let mut br = BitReader::new(p.get(7..).unwrap_or(&[]));
    let version = need(br.read(32))?;
    if version != 0 {
        return Err(Error::Unsupported(format!(
            "Vorbis version {version} is not supported"
        )));
    }
    let channels = need(br.read(8))? as u8;
    let sample_rate = need(br.read(32))?;
    let bitrate_maximum = need(br.read(32))? as i32;
    let bitrate_nominal = need(br.read(32))? as i32;
    let bitrate_minimum = need(br.read(32))? as i32;
    let e0 = need(br.read(4))?;
    let e1 = need(br.read(4))?;
    let framing = need(br.read_bool())?;
    if !(1..=2).contains(&channels) || !(8000..=48000).contains(&sample_rate) {
        return Err(bad("zero channels or sample rate"));
    }
    if sample_rate > MAX_RATE {
        return Err(bad(&format!("sample rate {sample_rate}")));
    }
    if !(6..=13).contains(&e0) || !(6..=13).contains(&e1) || e0 > e1 {
        return Err(bad("illegal block sizes"));
    }
    if !framing {
        return Err(bad("identification header framing bit unset"));
    }
    Ok(Ident {
        channels,
        sample_rate,
        bitrate_maximum,
        bitrate_nominal,
        bitrate_minimum,
        blocksize: [1 << e0, 1 << e1],
    })
}

pub(crate) struct Mapping {
    /// (magnitude, angle) channel pairs, in coupling order.
    pub coupling: Vec<(u8, u8)>,
    /// Submap of each channel.
    pub mux: Vec<u8>,
    pub submap_floor: Vec<u8>,
    pub submap_residue: Vec<u8>,
}

#[derive(Clone, Copy)]
pub(crate) struct Mode {
    pub long: bool,
    pub mapping: u8,
}

pub(crate) struct Setup {
    pub books: Vec<Codebook>,
    pub floors: Vec<Floor>,
    pub residues: Vec<Residue>,
    pub mappings: Vec<Mapping>,
    pub modes: Vec<Mode>,
    /// Bits of the mode number in audio packets.
    pub mode_bits: u32,
}

pub(crate) fn parse_setup(p: &[u8], id: &Ident) -> Result<Setup> {
    if header_type(p) != Some(5) {
        return Err(bad("third packet is not a setup header"));
    }
    let mut br = BitReader::new(p.get(7..).unwrap_or(&[]));
    let br = &mut br;
    let mut budget = Budget(MAX_SETUP_BYTES);
    let channels = id.channels as usize;

    let nbooks = need(br.read(8))? as usize + 1;
    let mut books = Vec::with_capacity(nbooks);
    for _ in 0..nbooks {
        books.push(Codebook::parse(br, &mut budget)?);
    }

    let ntimes = need(br.read(6))? + 1;
    for _ in 0..ntimes {
        if need(br.read(16))? != 0 {
            return Err(bad("nonzero time domain transform"));
        }
    }

    let nfloors = need(br.read(6))? as usize + 1;
    budget.take(nfloors as u64 * (id.blocksize[0] + id.blocksize[1]) as u64 * 2)?;
    let mut floors = Vec::with_capacity(nfloors);
    for _ in 0..nfloors {
        floors.push(Floor::parse(br, &books, id.blocksize)?);
    }

    let nresidues = need(br.read(6))? as usize + 1;
    let mut residues = Vec::with_capacity(nresidues);
    for _ in 0..nresidues {
        residues.push(Residue::parse(br, &books)?);
    }

    let nmappings = need(br.read(6))? as usize + 1;
    let mut mappings = Vec::with_capacity(nmappings);
    for _ in 0..nmappings {
        if need(br.read(16))? != 0 {
            return Err(bad("reserved mapping type"));
        }
        let submaps = if need(br.read_bool())? {
            need(br.read(4))? as usize + 1
        } else {
            1
        };
        let mut coupling = Vec::new();
        if need(br.read_bool())? {
            let steps = need(br.read(8))? + 1;
            let bits = ilog(channels as i64 - 1);
            for _ in 0..steps {
                let m = need(br.read(bits))? as usize;
                let a = need(br.read(bits))? as usize;
                if m == a || m >= channels || a >= channels {
                    return Err(bad("bad channel coupling"));
                }
                coupling.push((m as u8, a as u8));
            }
        }
        if need(br.read(2))? != 0 {
            return Err(bad("reserved mapping bits set"));
        }
        let mut mux = vec![0u8; channels];
        if submaps > 1 {
            for m in mux.iter_mut() {
                let v = need(br.read(4))? as usize;
                if v >= submaps {
                    return Err(bad("channel in a missing submap"));
                }
                *m = v as u8;
            }
        }
        let mut submap_floor = Vec::with_capacity(submaps);
        let mut submap_residue = Vec::with_capacity(submaps);
        for _ in 0..submaps {
            need(br.read(8))?;
            let f = need(br.read(8))? as usize;
            if f >= floors.len() {
                return Err(bad("submap names a missing floor"));
            }
            let r = need(br.read(8))? as usize;
            if r >= residues.len() {
                return Err(bad("submap names a missing residue"));
            }
            submap_floor.push(f as u8);
            submap_residue.push(r as u8);
        }
        mappings.push(Mapping {
            coupling,
            mux,
            submap_floor,
            submap_residue,
        });
    }

    let nmodes = need(br.read(6))? as usize + 1;
    let mut modes = Vec::with_capacity(nmodes);
    for _ in 0..nmodes {
        let long = need(br.read_bool())?;
        let window = need(br.read(16))?;
        let transform = need(br.read(16))?;
        let mapping = need(br.read(8))? as usize;
        if window != 0 || transform != 0 || mapping >= mappings.len() {
            return Err(bad("bad mode"));
        }
        modes.push(Mode {
            long,
            mapping: mapping as u8,
        });
    }
    if !need(br.read_bool())? {
        return Err(bad("setup header framing bit unset"));
    }
    Ok(Setup {
        books,
        floors,
        residues,
        mappings,
        modes,
        mode_bits: ilog(nmodes as i64 - 1),
    })
}
