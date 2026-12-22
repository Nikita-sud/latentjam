// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The code for wide registers against the one every processor runs, bit for bit. On a processor
//! that has none the two are the same.

use std::io::Cursor;

use crate::core::fours_a_look;
use crate::testenc;
use crate::v4::V4;
use crate::wide::{narrow, widest, Lanes, Quad, Vector};

const SOME: [f32; 13] = [
    0.0,
    -0.0,
    1.0,
    -1.5,
    1.0e-40,
    3.0e38,
    -2.0e-20,
    7.0e19,
    f32::INFINITY,
    f32::NAN,
    0.1,
    -0.3,
    -7.0e-39,
];

/// The bits, but of what is not a number only that.
fn bits(v: &[f32]) -> Vec<u32> {
    let one = |x: &f32| if x.is_nan() { 1 } else { x.to_bits() };
    v.iter().map(one).collect()
}

widest!(
    /// What every operation gives for sixteen values, in an order that no width shows in.
    fn operations(a: &[f32; 16], b: &[f32; 16], out: &mut Vec<Vec<f32>>) = operations_in
);

#[inline(always)]
fn operations_in<V: Lanes>(a: &[f32; 16], b: &[f32; 16], out: &mut Vec<Vec<f32>>) {
    let mut each = [[0.0f32; 16]; 14];
    let [sum, difference, product, minus, all, back, others @ ..] = &mut each;
    let [again, by @ .., zipped, unzipped, squares] = others;
    let one = V::splat(std::hint::black_box(1.0));
    let n = 16 / V::WIDTH;
    for i in 0..n {
        let k = i * V::WIDTH;
        let (x, y) = (V::at(a, k), V::at(b, k));
        x.add(y).put(sum, k);
        x.sub(y).put(difference, k);
        x.mul(y).put(product, k);
        x.neg().put(minus, k);
        V::splat(a[3]).put(all, k);
        x.reversed().put(back, 16 - V::WIDTH - k);
        x.add_product_of_one(y, one).put(again, k);
        let four = V::four(&[b[0], b[1], b[2], b[3]]);
        x.mul_by::<0>(four).put(&mut by[0], k);
        x.mul_by::<1>(four).put(&mut by[1], k);
        x.mul_by::<2>(four).put(&mut by[2], k);
        x.mul_by::<3>(four).put(&mut by[3], k);
    }
    for i in 0..n / 2 {
        let k = i * V::WIDTH;
        let (low, high) = V::at(a, k).zip(V::at(b, k));
        low.put(zipped, 2 * k);
        high.put(zipped, 2 * k + V::WIDTH);
        let (even, odd) = V::at(a, 2 * k).unzip(V::at(a, 2 * k + V::WIDTH));
        even.put(unzipped, k);
        odd.put(unzipped, 8 + k);
    }
    // Two squares, of `a` and of `b`.
    let rows = [a, b].map(|v| *v.as_chunks::<4>().0.first_chunk::<4>().expect("four"));
    let mut turned = [[[0.0f32; 4]; 4]; 2];
    for s in (0..2).step_by(V::FOURS) {
        let t = V::transposed([
            V::gather(|i| &rows[s + i][0]),
            V::gather(|i| &rows[s + i][1]),
            V::gather(|i| &rows[s + i][2]),
            V::gather(|i| &rows[s + i][3]),
        ]);
        for (row, v) in t.into_iter().enumerate() {
            let (mut first, mut last) = ([0.0; 4], [0.0; 4]);
            v.scatter(&mut first, &mut last);
            turned[s][row] = first;
            if V::FOURS == 2 {
                turned[s + 1][row] = last;
            }
        }
    }
    squares.copy_from_slice(turned[0].as_flattened());
    out.extend(each.map(|v| v.to_vec()));
    out.push(turned[1].as_flattened().to_vec());
    let mut wide = [0.0f64; 4];
    let (x, y) = (V4::at(a, 0), V4::at(b, 0));
    V::widened(x).add(V::widened(y)).store(&mut wide);
    out.push(wide.iter().map(|&x| x as f32).collect());
}

#[test]
fn a_lane_of_any_width_is_the_scalar_operation() {
    for i in 0..13 * 13 {
        let a: [f32; 16] = std::array::from_fn(|j| SOME[(i + 5 * j) % 13]);
        let b: [f32; 16] = std::array::from_fn(|j| SOME[(i / 13 + 3 * j) % 13]);
        let (mut wide, mut four) = (Vec::new(), Vec::new());
        operations(&a, &b, &mut wide);
        narrow(|| operations(&a, &b, &mut four));
        for (w, f) in wide.iter().zip(&four) {
            assert_eq!(bits(w), bits(f));
        }
        for j in 0..16 {
            let scalar = [
                a[j] + b[j],
                a[j] - b[j],
                a[j] * b[j],
                -a[j],
                a[3],
                a[15 - j],
                a[j] + b[j],
                a[j] * b[0],
                a[j] * b[1],
                a[j] * b[2],
                a[j] * b[3],
            ];
            for (w, s) in wide.iter().zip(scalar) {
                assert_eq!(bits(&w[j..=j]), bits(&[s]));
            }
        }
    }
}

#[test]
fn one_look_holds_the_coefficients_it_is_taken_for() {
    let tables = crate::core::tables();
    for book in 1..=11u8 {
        let codewords = if book < 5 { 1 } else { 2 };
        let four = codewords * tables.spectral[book as usize - 1].longest();
        let taken = fours_a_look(book) as u32 * four;
        assert!(taken <= 57, "book {book}: {taken} bits");
    }
}

widest!(
    fn bytes(v: u32, to: &mut [i32; 4]) = bytes_in
);

#[inline(always)]
fn bytes_in<V: Lanes>(v: u32, to: &mut [i32; 4]) {
    V::put_bytes(v, to);
}

widest!(
    fn powers(q: &[i32], most: u32, table: &[f32; 8192], gain: f32, out: &mut [f32]) = powers_in
);

#[inline(always)]
fn powers_in<V: Lanes>(q: &[i32], most: u32, table: &[f32; 8192], gain: f32, out: &mut [f32]) {
    V::scale_powers(q, most, table, gain, out);
}

#[test]
fn coefficients_of_any_size_get_their_power_and_sign() {
    let mut four = [0; 4];
    bytes(u32::from_le_bytes([0, 0xff, 127, 0x80]), &mut four);
    assert_eq!(four, [0, -1, 127, -128]);

    let table = &crate::core::tables().pow43;
    for n in 0..100 {
        for most in [15u32, 16, 8191] {
            let of = |i: usize| (i * 7919 % (most as usize + 1)) as i32;
            let q: Vec<i32> = (0..n)
                .map(|i| if i % 3 == 0 { -of(i) } else { of(i) })
                .collect();
            let mut got = vec![7.0; n];
            powers(&q, most, table, 0.37, &mut got);
            let want: Vec<f32> = q
                .iter()
                .map(|&q| {
                    let v = table[q.unsigned_abs() as usize] * 0.37;
                    if q < 0 {
                        -v
                    } else {
                        v
                    }
                })
                .collect();
            assert_eq!(bits(&got), bits(&want), "{n} up to {most}");
        }
    }
}

#[test]
fn a_stream_decodes_to_the_same_bits_at_either_width() {
    let decode = |file: &[u8]| {
        let mut r = crate::reader_from(Cursor::new(file)).unwrap();
        let (mut out, mut block) = (Vec::new(), Vec::new());
        while r.read_block(&mut block).unwrap().is_some() {
            out.extend_from_slice(&block);
        }
        out
    };
    for stereo in [None, Some(5)] {
        let file = testenc::adts(&testenc::stream(40, 5, stereo));
        let wide = decode(&file);
        assert!(wide.iter().any(|x| x.abs() > 1.0e-3));
        assert_eq!(bits(&wide), bits(&narrow(|| decode(&file))));
    }
}
