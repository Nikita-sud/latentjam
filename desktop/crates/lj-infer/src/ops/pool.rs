// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A free list of output buffers, so steady-state runs reuse memory instead of allocating.

use crate::tensor::Data;

/// Buffers handed back after their last use, by element type.
#[derive(Default)]
pub(crate) struct Pool {
    f32: Vec<Vec<f32>>,
    i64: Vec<Vec<i64>>,
    i32: Vec<Vec<i32>>,
    u8: Vec<Vec<u8>>,
    i8: Vec<Vec<i8>>,
    bool: Vec<Vec<bool>>,
}

/// At most this many idle buffers per type are kept.
const KEEP: usize = 64;

fn take<T: Copy + Default>(list: &mut Vec<Vec<T>>, n: usize) -> Vec<T> {
    // The idle buffer with the smallest capacity that holds `n`, refilled with zeros by block
    // copies (`resize` is an element-by-element loop in size-optimised builds). No buffer large
    // enough: a fresh zeroed allocation.
    let mut best: Option<usize> = None;
    for (i, v) in list.iter().enumerate() {
        if v.capacity() >= n && best.is_none_or(|b| list[b].capacity() > v.capacity()) {
            best = Some(i);
        }
    }
    match best {
        Some(i) => {
            let mut v = list.swap_remove(i);
            v.clear();
            let zeros = [T::default(); 1024];
            while v.len() < n {
                let c = (n - v.len()).min(zeros.len());
                v.extend_from_slice(&zeros[..c]);
            }
            v
        }
        None => vec![T::default(); n],
    }
}

/// Like [`take`], but the contents are whatever the buffer held: only for outputs the caller
/// overwrites completely (stale values are still initialised memory, never read).
fn take_dirty<T: Copy + Default>(list: &mut Vec<Vec<T>>, n: usize) -> Vec<T> {
    // The smallest capacity that holds `n`; only the part past the buffer's initialised length is
    // filled (with zeros).
    let mut best: Option<usize> = None;
    for (i, v) in list.iter().enumerate() {
        if v.capacity() >= n && best.is_none_or(|b| list[b].capacity() > v.capacity()) {
            best = Some(i);
        }
    }
    match best {
        Some(i) => {
            let mut v = list.swap_remove(i);
            if v.len() >= n {
                v.truncate(n);
            } else {
                let zeros = [T::default(); 1024];
                while v.len() < n {
                    let c = (n - v.len()).min(zeros.len());
                    v.extend_from_slice(&zeros[..c]);
                }
            }
            v
        }
        None => vec![T::default(); n],
    }
}

fn give<T>(list: &mut Vec<Vec<T>>, v: Vec<T>) {
    if v.capacity() == 0 {
        return;
    }
    if list.len() >= KEEP {
        // Drop the smallest idle buffer.
        if let Some((i, _)) = list.iter().enumerate().min_by_key(|(_, b)| b.capacity()) {
            if list[i].capacity() < v.capacity() {
                list[i] = v;
            }
        }
        return;
    }
    list.push(v);
}

impl Pool {
    pub(crate) fn f32(&mut self, n: usize) -> Vec<f32> {
        take(&mut self.f32, n)
    }
    /// A float buffer of length `n` with unspecified contents; the caller writes every element.
    pub(crate) fn f32_dirty(&mut self, n: usize) -> Vec<f32> {
        take_dirty(&mut self.f32, n)
    }
    pub(crate) fn u8_dirty(&mut self, n: usize) -> Vec<u8> {
        take_dirty(&mut self.u8, n)
    }
    pub(crate) fn i32_dirty(&mut self, n: usize) -> Vec<i32> {
        take_dirty(&mut self.i32, n)
    }
    pub(crate) fn i64_dirty(&mut self, n: usize) -> Vec<i64> {
        take_dirty(&mut self.i64, n)
    }
    pub(crate) fn i8_dirty(&mut self, n: usize) -> Vec<i8> {
        take_dirty(&mut self.i8, n)
    }
    pub(crate) fn bool_dirty(&mut self, n: usize) -> Vec<bool> {
        take_dirty(&mut self.bool, n)
    }
    pub(crate) fn i64(&mut self, n: usize) -> Vec<i64> {
        take(&mut self.i64, n)
    }
    pub(crate) fn i32(&mut self, n: usize) -> Vec<i32> {
        take(&mut self.i32, n)
    }
    pub(crate) fn u8(&mut self, n: usize) -> Vec<u8> {
        take(&mut self.u8, n)
    }
    pub(crate) fn i8(&mut self, n: usize) -> Vec<i8> {
        take(&mut self.i8, n)
    }
    pub(crate) fn bool(&mut self, n: usize) -> Vec<bool> {
        take(&mut self.bool, n)
    }

    pub(crate) fn recycle(&mut self, d: Data) {
        match d {
            Data::F32(v) => give(&mut self.f32, v),
            Data::I64(v) => give(&mut self.i64, v),
            Data::I32(v) => give(&mut self.i32, v),
            Data::U8(v) => give(&mut self.u8, v),
            Data::I8(v) => give(&mut self.i8, v),
            Data::Bool(v) => give(&mut self.bool, v),
            Data::F16(_) => {}
        }
    }

    /// Bytes held by idle buffers.
    pub(crate) fn idle_bytes(&self) -> usize {
        self.f32.iter().map(|v| v.capacity() * 4).sum::<usize>()
            + self.i64.iter().map(|v| v.capacity() * 8).sum::<usize>()
            + self.i32.iter().map(|v| v.capacity() * 4).sum::<usize>()
            + self.u8.iter().map(|v| v.capacity()).sum::<usize>()
            + self.i8.iter().map(|v| v.capacity()).sum::<usize>()
            + self.bool.iter().map(|v| v.capacity()).sum::<usize>()
    }

    pub(crate) fn clear(&mut self) {
        *self = Pool::default();
    }
}
