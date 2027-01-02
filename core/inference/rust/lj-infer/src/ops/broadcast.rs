// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Multidirectional (NumPy) broadcasting helpers.

use crate::error::{rt, Result};

/// The broadcast shape of several shapes.
pub(crate) fn broadcast_shapes(shapes: &[&[usize]]) -> Result<Vec<usize>> {
    let rank = shapes.iter().map(|s| s.len()).max().unwrap_or(0);
    let mut out = vec![1usize; rank];
    for s in shapes {
        let off = rank - s.len();
        for (i, &d) in s.iter().enumerate() {
            let o = &mut out[off + i];
            if *o == 1 {
                *o = d;
            } else if d != 1 && d != *o {
                return rt(format!("shapes {shapes:?} cannot be broadcast together"));
            }
        }
    }
    // A zero-sized dim wins over 1.
    for s in shapes {
        let off = rank - s.len();
        for (i, &d) in s.iter().enumerate() {
            if d == 0 {
                out[off + i] = 0;
            }
        }
    }
    Ok(out)
}

/// Element strides of `shape` viewed in the (higher or equal rank) `out` shape; broadcast dims get 0.
pub(crate) fn bstrides(shape: &[usize], out: &[usize]) -> Vec<usize> {
    let off = out.len() - shape.len();
    let mut st = vec![0usize; out.len()];
    let mut acc = 1usize;
    for i in (0..shape.len()).rev() {
        st[off + i] = if shape[i] == 1 { 0 } else { acc };
        acc *= shape[i];
    }
    st
}

/// Calls `f(out_index, [offsets of each input])` for every output element in row-major order.
/// The innermost dimension is passed as a run: `f(out_start, offsets, inner_strides, len)`.
pub(crate) fn for_each_run<const N: usize>(
    out: &[usize],
    strides: [&[usize]; N],
    mut f: impl FnMut(usize, [usize; N], [usize; N], usize),
) {
    let rank = out.len();
    let total: usize = out.iter().product();
    if total == 0 {
        return;
    }
    if rank == 0 {
        f(0, [0; N], [0; N], 1);
        return;
    }
    let inner = out[rank - 1];
    let mut inner_st = [0usize; N];
    for j in 0..N {
        inner_st[j] = strides[j][rank - 1];
    }
    let mut idx = vec![0usize; rank];
    let mut offs = [0usize; N];
    let mut o = 0;
    while o < total {
        f(o, offs, inner_st, inner);
        o += inner;
        // advance the outer index
        let mut d = rank - 1;
        loop {
            if d == 0 {
                return;
            }
            d -= 1;
            idx[d] += 1;
            for j in 0..N {
                offs[j] += strides[j][d];
            }
            if idx[d] < out[d] {
                break;
            }
            for j in 0..N {
                offs[j] -= strides[j][d] * idx[d];
            }
            idx[d] = 0;
        }
    }
}

/// Applies a binary function with broadcasting into `dst` (already sized to the output).
pub(crate) fn binary_into<A: Copy, B: Copy, C>(
    a: &[A],
    ash: &[usize],
    b: &[B],
    bsh: &[usize],
    out_shape: &[usize],
    dst: &mut [C],
    f: impl Fn(A, B) -> C,
) {
    if ash == bsh {
        for ((d, &x), &y) in dst.iter_mut().zip(a).zip(b) {
            *d = f(x, y);
        }
        return;
    }
    if b.len() == 1 {
        let y = b[0];
        for (d, &x) in dst.iter_mut().zip(a) {
            *d = f(x, y);
        }
        if a.len() == dst.len() {
            return;
        }
    }
    if a.len() == 1 && b.len() == dst.len() {
        let x = a[0];
        for (d, &y) in dst.iter_mut().zip(b) {
            *d = f(x, y);
        }
        return;
    }
    let sa = bstrides(ash, out_shape);
    let sb = bstrides(bsh, out_shape);
    for_each_run(out_shape, [&sa, &sb], |o, [oa, ob], [ia, ib], n| {
        let dst = &mut dst[o..o + n];
        match (ia, ib) {
            (1, 1) => {
                for ((d, &x), &y) in dst.iter_mut().zip(&a[oa..oa + n]).zip(&b[ob..ob + n]) {
                    *d = f(x, y);
                }
            }
            (1, 0) => {
                let y = b[ob];
                for (d, &x) in dst.iter_mut().zip(&a[oa..oa + n]) {
                    *d = f(x, y);
                }
            }
            (0, 1) => {
                let x = a[oa];
                for (d, &y) in dst.iter_mut().zip(&b[ob..ob + n]) {
                    *d = f(x, y);
                }
            }
            _ => {
                for (i, d) in dst.iter_mut().enumerate() {
                    *d = f(a[oa + i * ia], b[ob + i * ib]);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        assert_eq!(
            broadcast_shapes(&[&[2, 1, 3], &[4, 1]]).unwrap(),
            vec![2, 4, 3]
        );
        assert!(broadcast_shapes(&[&[2, 3], &[4]]).is_err());
        assert_eq!(broadcast_shapes(&[&[], &[5]]).unwrap(), vec![5]);
    }

    #[test]
    fn binary() {
        let a = [1, 2, 3, 4, 5, 6];
        let b = [10, 20];
        let mut d = [0; 6];
        binary_into(&a, &[3, 2], &b, &[2], &[3, 2], &mut d, |x, y| x + y);
        assert_eq!(d, [11, 22, 13, 24, 15, 26]);
        let b = [10, 20, 30];
        binary_into(&a, &[3, 2], &b, &[3, 1], &[3, 2], &mut d, |x, y| x + y);
        assert_eq!(d, [11, 12, 23, 24, 35, 36]);
        let mut d2 = [0; 12];
        binary_into(
            &[1, 2],
            &[2, 1],
            &[1, 2, 3, 4, 5, 6],
            &[1, 6],
            &[2, 6],
            &mut d2,
            |x, y| x * y,
        );
        assert_eq!(d2, [1, 2, 3, 4, 5, 6, 2, 4, 6, 8, 10, 12]);
    }
}
