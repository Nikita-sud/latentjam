// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A free list of output buffers, so steady-state runs reuse memory instead of allocating.

use crate::tensor::{Data, Tensor};

/// Buffers handed back after their last use, by element type.
#[derive(Default)]
pub(crate) struct Pool {
    f32: Vec<Vec<f32>>,
    i64: Vec<Vec<i64>>,
    i32: Vec<Vec<i32>>,
    u8: Vec<Vec<u8>>,
    i8: Vec<Vec<i8>>,
    bool: Vec<Vec<bool>>,
    /// Set after the session's first run: the idle set then fits the graph, and freeing on a miss
    /// would only make the next run allocate again.
    settled: bool,
}

/// At most this many idle buffers per type are kept.
const KEEP: usize = 64;

/// A miss for a buffer of at least this many bytes frees an idle one first. Smaller requests leave
/// the idle set alone: freeing for them saved about 1 MiB on the text model and cost it 1 % in
/// time (the buffers that stay are then a worse fit for later requests).
const FREE_ON_MISS: usize = 1 << 22;

/// The idle buffer with the smallest capacity that holds `n`. With none and `free` (the first
/// run), the largest idle buffer, too small, is freed first when `n` is at least
/// [`FREE_ON_MISS`] bytes: the allocation that follows can reuse its memory, so a run whose sizes
/// grow does not keep every smaller buffer idle beside the new one.
fn best_fit<T>(list: &mut Vec<Vec<T>>, n: usize, free: bool) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut largest: Option<usize> = None;
    for (i, v) in list.iter().enumerate() {
        if v.capacity() >= n && best.is_none_or(|b| list[b].capacity() > v.capacity()) {
            best = Some(i);
        }
        if largest.is_none_or(|b| list[b].capacity() < v.capacity()) {
            largest = Some(i);
        }
    }
    if let (true, None, Some(i)) = (free, best, largest) {
        if n * std::mem::size_of::<T>() >= FREE_ON_MISS {
            drop(list.swap_remove(i));
        }
    }
    best
}

fn take<T: Copy + Default>(list: &mut Vec<Vec<T>>, n: usize, free: bool) -> Vec<T> {
    // The idle buffer with the smallest capacity that holds `n`, refilled with zeros by block
    // copies (`resize` is an element-by-element loop in size-optimised builds). No buffer large
    // enough: a fresh zeroed allocation.
    match best_fit(list, n, free) {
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
fn take_dirty<T: Copy + Default>(list: &mut Vec<Vec<T>>, n: usize, free: bool) -> Vec<T> {
    // The smallest capacity that holds `n`; only the part past the buffer's initialised length is
    // filled (with zeros).
    match best_fit(list, n, free) {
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
        take(&mut self.f32, n, !self.settled)
    }
    /// A float buffer of length `n` with unspecified contents; the caller writes every element.
    pub(crate) fn f32_dirty(&mut self, n: usize) -> Vec<f32> {
        take_dirty(&mut self.f32, n, !self.settled)
    }
    pub(crate) fn u8_dirty(&mut self, n: usize) -> Vec<u8> {
        take_dirty(&mut self.u8, n, !self.settled)
    }
    pub(crate) fn i32_dirty(&mut self, n: usize) -> Vec<i32> {
        take_dirty(&mut self.i32, n, !self.settled)
    }
    pub(crate) fn i64_dirty(&mut self, n: usize) -> Vec<i64> {
        take_dirty(&mut self.i64, n, !self.settled)
    }
    pub(crate) fn i8_dirty(&mut self, n: usize) -> Vec<i8> {
        take_dirty(&mut self.i8, n, !self.settled)
    }
    pub(crate) fn bool_dirty(&mut self, n: usize) -> Vec<bool> {
        take_dirty(&mut self.bool, n, !self.settled)
    }
    pub(crate) fn i64(&mut self, n: usize) -> Vec<i64> {
        take(&mut self.i64, n, !self.settled)
    }
    pub(crate) fn i32(&mut self, n: usize) -> Vec<i32> {
        take(&mut self.i32, n, !self.settled)
    }
    pub(crate) fn u8(&mut self, n: usize) -> Vec<u8> {
        take(&mut self.u8, n, !self.settled)
    }
    pub(crate) fn i8(&mut self, n: usize) -> Vec<i8> {
        take(&mut self.i8, n, !self.settled)
    }
    pub(crate) fn bool(&mut self, n: usize) -> Vec<bool> {
        take(&mut self.bool, n, !self.settled)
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

    /// An output on its way to the caller, who keeps it. A short one may sit in a buffer of
    /// megabytes, the smallest that was idle; it goes out in an allocation of its own size then,
    /// and the buffer stays for the next run, which would have to allocate it again.
    pub(crate) fn detach(&mut self, t: Tensor) -> Tensor {
        macro_rules! own {
            ($v:ident, $kind:ident) => {
                if $v.capacity() / 2 > $v.len() {
                    let data = Data::$kind($v.as_slice().to_vec());
                    self.recycle(Data::$kind($v));
                    data
                } else {
                    Data::$kind($v)
                }
            };
        }
        let data = match t.data {
            Data::F32(v) => own!(v, F32),
            Data::I64(v) => own!(v, I64),
            Data::I32(v) => own!(v, I32),
            Data::U8(v) => own!(v, U8),
            Data::I8(v) => own!(v, I8),
            Data::Bool(v) => own!(v, Bool),
            Data::F16(v) => Data::F16(v),
        };
        Tensor {
            shape: t.shape,
            data,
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

    /// The first run is over: from now on a miss allocates without freeing an idle buffer.
    pub(crate) fn settle(&mut self) {
        self.settled = true;
    }

    pub(crate) fn clear(&mut self) {
        *self = Pool::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_output_leaves_its_large_buffer_behind() {
        let mut p = Pool::default();
        p.recycle(Data::F32(vec![1.0; 4096]));
        let mut v = p.f32_dirty(3);
        v.copy_from_slice(&[1.0, 2.0, 3.0]);
        let out = p.detach(Tensor::from_f32(vec![1, 3], v).unwrap());
        assert_eq!(out.shape, vec![1, 3]);
        assert_eq!(out.as_f32().unwrap(), &[1.0, 2.0, 3.0]);
        let Data::F32(v) = &out.data else { panic!() };
        assert_eq!(v.capacity(), 3);
        assert_eq!(p.idle_bytes(), 4096 * 4);
        // one that fills its buffer goes out as it is
        let v = p.f32_dirty(4000);
        let at = v.as_ptr();
        let out = p.detach(Tensor::from_f32(vec![4000], v).unwrap());
        assert_eq!(out.as_f32().unwrap().as_ptr(), at);
        assert_eq!(p.idle_bytes(), 0);
    }

    #[test]
    fn a_first_run_miss_frees_the_largest_idle_buffer() {
        let big = FREE_ON_MISS / 4;
        let mut p = Pool::default();
        for len in [1000, big / 4, big / 2] {
            p.recycle(Data::F32(vec![1.0; len]));
        }
        let before = p.idle_bytes();
        let v = p.f32(big);
        assert!(v.iter().all(|&x| x == 0.0) && v.len() == big);
        // the buffer of big / 2 floats went; the two smaller ones stay
        assert_eq!(p.idle_bytes(), before - big / 2 * 4);
        assert_eq!(p.f32.len(), 2);
        // a small miss frees nothing
        let w = p.f32_dirty(big / 4 + 1);
        assert_eq!(w.len(), big / 4 + 1);
        assert_eq!(p.f32.len(), 2);
        // a hit takes the smallest buffer that fits
        p.recycle(Data::F32(v));
        let h = p.f32_dirty(2000);
        assert_eq!(h.capacity(), big / 4);
        // after the first run a miss allocates and keeps the idle set
        p.recycle(Data::F32(h));
        p.settle();
        let n = p.f32.len();
        let _x = p.f32(big * 2);
        assert_eq!(p.f32.len(), n);
        p.clear();
        assert!(!p.settled);
    }
}
