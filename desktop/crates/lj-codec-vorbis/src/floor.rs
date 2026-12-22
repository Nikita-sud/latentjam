// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Floors: the spectral envelope of each channel. Type 1 (piecewise lines, spec section 7) is
//! what every modern encoder writes; type 0 (LSP, spec section 6) is implemented too.

use lj_core::Result;

use crate::bits::{ilog, BitReader};
use crate::codebook::{bad, need, Codebook};

/// Most X values a floor 1 may list, the two implicit ones included (spec 7.2.2).
pub(crate) const FLOOR1_MAX_VALUES: usize = 65;

pub(crate) enum Floor {
    Zero(Floor0),
    One(Box<Floor1>),
}

pub(crate) struct Floor0 {
    order: usize,
    bark_map_size: u32,
    amp_bits: u32,
    amp_offset: u32,
    books: Vec<u8>,
    /// The Bark map for the short and the long block (spec 6.2.3), `-1` terminated.
    maps: [Vec<i32>; 2],
}

pub(crate) struct Floor1 {
    partition_class: Vec<u8>,
    class_dims: [u8; 16],
    class_subs: [u8; 16],
    class_master: [u8; 16],
    sub_books: [[i16; 8]; 16],
    multiplier: i32,
    /// X values in list order.
    xs: Vec<i32>,
    /// List indices in ascending X order.
    sorted: Vec<usize>,
    /// Low and high neighbours (spec 9.2.4, 9.2.5) for list entries from 2 on.
    low: Vec<usize>,
    high: Vec<usize>,
}

/// What a floor decoded for one channel in one packet, kept for synthesis.
#[derive(Default)]
pub(crate) struct FloorState {
    /// Floor 1 Y values, or floor 0 LSP coefficients.
    pub ys: Vec<i32>,
    pub coefs: Vec<f32>,
    pub amplitude: u32,
}

impl Floor {
    pub(crate) fn parse(
        br: &mut BitReader,
        books: &[Codebook],
        blocksizes: [usize; 2],
    ) -> Result<Floor> {
        match need(br.read(16))? {
            0 => Ok(Floor::Zero(Floor0::parse(br, books, blocksizes)?)),
            1 => Ok(Floor::One(Box::new(Floor1::parse(br, books.len())?))),
            _ => Err(bad("reserved floor type")),
        }
    }

    /// Decodes this floor's packet data for one channel. `false` means the channel is unused in
    /// this packet, which is also what an end-of-packet inside the floor means (spec 6.2.2,
    /// 7.2.3).
    pub(crate) fn decode(
        &self,
        br: &mut BitReader,
        books: &[Codebook],
        st: &mut FloorState,
    ) -> bool {
        match self {
            Floor::Zero(f) => f.decode(br, books, st),
            Floor::One(f) => f.decode(br, books, &mut st.ys),
        }
    }

    /// Multiplies `out` (the residue, `n / 2` values) by the floor curve.
    pub(crate) fn apply(&self, st: &FloorState, long: bool, out: &mut [f32]) {
        match self {
            Floor::Zero(f) => f.apply(st.amplitude, &st.coefs, long, out),
            Floor::One(f) => f.apply(&st.ys, out),
        }
    }
}

fn bark(x: f64) -> f64 {
    13.1 * (0.00074 * x).atan() + 2.24 * (0.000_000_018_5 * x * x).atan() + 0.0001 * x
}

impl Floor0 {
    fn parse(br: &mut BitReader, books: &[Codebook], blocksizes: [usize; 2]) -> Result<Floor0> {
        let order = need(br.read(8))? as usize;
        let rate = need(br.read(16))?;
        let bark_map_size = need(br.read(16))?;
        let amp_bits = need(br.read(6))?;
        let amp_offset = need(br.read(8))?;
        let nbooks = need(br.read(4))? as usize + 1;
        let mut list = Vec::with_capacity(nbooks);
        for _ in 0..nbooks {
            let b = need(br.read(8))?;
            if b as usize >= books.len() {
                return Err(bad("floor 0 names a missing codebook"));
            }
            list.push(b as u8);
        }
        // Both would divide by zero in the Bark map; the spec does not cover them.
        if rate == 0 || bark_map_size == 0 {
            return Err(bad("floor 0 with zero rate or Bark map size"));
        }
        let map_for = |bs: usize| {
            let n = bs / 2;
            let scale = bark_map_size as f64 / bark(0.5 * rate as f64);
            let mut m: Vec<i32> = (0..n)
                .map(|i| {
                    let foobar = (bark(rate as f64 * i as f64 / (2.0 * n as f64)) * scale).floor();
                    foobar.min(bark_map_size as f64 - 1.0) as i32
                })
                .collect();
            m.push(-1);
            m
        };
        Ok(Floor0 {
            order,
            bark_map_size,
            amp_bits,
            amp_offset,
            books: list,
            maps: [map_for(blocksizes[0]), map_for(blocksizes[1])],
        })
    }

    fn decode(&self, br: &mut BitReader, books: &[Codebook], st: &mut FloorState) -> bool {
        let Ok(amp) = br.read(self.amp_bits) else {
            return false;
        };
        if amp == 0 {
            return false;
        }
        let Ok(booknum) = br.read(ilog(self.books.len() as i64)) else {
            return false;
        };
        // A reserved book number, or a book without values, makes the packet undecodable;
        // treated like an end of packet: the channel is silent.
        let Some(book) = self
            .books
            .get(booknum as usize)
            .and_then(|&b| books.get(b as usize))
        else {
            return false;
        };
        if book.values.is_none() {
            return false;
        }
        st.coefs.clear();
        // The running offset carries across vectors: the spec's step 11 says "continue at
        // step 6", which would reset it and make steps 8-9 no-ops; we read it as step 7.
        let mut last = 0f32;
        loop {
            let Ok(v) = book.decode_vq(br) else {
                return false;
            };
            for &x in v {
                st.coefs.push(x + last);
            }
            last = st.coefs.last().copied().unwrap_or(0.0);
            if st.coefs.len() >= self.order {
                break;
            }
        }
        st.amplitude = amp;
        true
    }

    fn apply(&self, amp: u32, coefs: &[f32], long: bool, out: &mut [f32]) {
        let map = &self.maps[long as usize];
        let cos_c: Vec<f64> = coefs
            .iter()
            .take(self.order)
            .map(|&c| (c as f64).cos())
            .collect();
        let max_amp = ((1u64 << self.amp_bits) - 1) as f64;
        let offset = self.amp_offset as f64;
        let order = self.order;
        let mut i = 0;
        let n = out.len();
        while i < n {
            let m = map.get(i).copied().unwrap_or(-1);
            let w = std::f64::consts::PI * m as f64 / self.bark_map_size as f64;
            let cw = w.cos();
            let term = |c: f64| 4.0 * (c - cw) * (c - cw);
            let (p, q);
            if order % 2 == 1 {
                let mut pp = 1.0 - cw * cw;
                for j in 0..(order - 1) / 2 {
                    pp *= term(cos_c.get(2 * j + 1).copied().unwrap_or(0.0));
                }
                let mut qq = 0.25;
                for j in 0..order.div_ceil(2) {
                    qq *= term(cos_c.get(2 * j).copied().unwrap_or(0.0));
                }
                (p, q) = (pp, qq);
            } else {
                let mut pp = (1.0 - cw) / 2.0;
                let mut qq = (1.0 + cw) / 2.0;
                for j in 0..order / 2 {
                    pp *= term(cos_c.get(2 * j + 1).copied().unwrap_or(0.0));
                    qq *= term(cos_c.get(2 * j).copied().unwrap_or(0.0));
                }
                (p, q) = (pp, qq);
            }
            let v =
                (0.115_129_25 * (amp as f64 * offset / (max_amp * (p + q).sqrt()) - offset)).exp();
            let v = if v.is_finite() { v as f32 } else { 0.0 };
            // Every bin that maps to the same Bark value gets the same floor.
            while i < n && map.get(i).copied().unwrap_or(-1) == m {
                out[i] *= v;
                i += 1;
            }
        }
    }
}

/// `render_point` (spec 9.2.6).
fn render_point(x0: i64, y0: i64, x1: i64, y1: i64, x: i64) -> i64 {
    let dy = y1 - y0;
    let adx = (x1 - x0).max(1);
    let off = dy.abs() * (x - x0) / adx;
    if dy < 0 {
        y0 - off
    } else {
        y0 + off
    }
}

/// `render_line` (spec 9.2.7), multiplying `out[x]` by the dB table value instead of storing
/// the integer; positions at or past `out.len()` are dropped.
fn render_line(x0: i32, y0: i32, x1: i32, y1: i32, out: &mut [f32]) {
    let dy = y1 - y0;
    let adx = x1 - x0;
    if adx <= 0 {
        return;
    }
    let base = dy / adx;
    let sy = if dy < 0 { base - 1 } else { base + 1 };
    let ady = dy.abs() - base.abs() * adx;
    let mut y = y0;
    let mut err = 0;
    let end = (x1 as usize).min(out.len());
    let x = x0 as usize;
    if x >= end {
        return;
    }
    if dy == 0 {
        let v = db(y);
        for out in &mut out[x..end] {
            *out *= v;
        }
        return;
    }
    let mut step = || {
        let now = y;
        err += ady;
        let over = err >= adx;
        err -= if over { adx } else { 0 };
        y += if over { sy } else { base };
        (now, err)
    };
    let out = &mut out[x..end];
    if out.len() < 3 * LANES {
        for out in out {
            *out *= db(step().0);
        }
        return;
    }
    // One value after the other each step waits for the last. So `LANES` lines side by side, each
    // taking every `LANES`th value: they start at the first values' heights and rests, and their
    // steps are `LANES` steps of the line, again with a rest that carries.
    let (mut ys, mut rests) = ([0i32; LANES], [0i32; LANES]);
    let mut rest = 0;
    for (y, r) in ys.iter_mut().zip(&mut rests) {
        *r = rest;
        (*y, rest) = step();
    }
    let long = dy.abs() * LANES as i32;
    let (down, carry) = (long / adx, long % adx);
    let sign = dy.signum();
    let (runs, last) = out.as_chunks_mut::<LANES>();
    for run in runs {
        for (out, &y) in run.iter_mut().zip(&ys) {
            *out *= db(y);
        }
        for (y, r) in ys.iter_mut().zip(&mut rests) {
            let sum = *r + carry;
            let over = sum >= adx;
            *r = if over { sum - adx } else { sum };
            *y += sign * (down + over as i32);
        }
    }
    for (out, &y) in last.iter_mut().zip(&ys) {
        *out *= db(y);
    }
}

/// Values of a floor line worked out side by side.
const LANES: usize = 8;

#[inline]
fn db(y: i32) -> f32 {
    INVERSE_DB[y.clamp(0, 255) as usize]
}

impl Floor1 {
    fn parse(br: &mut BitReader, nbooks: usize) -> Result<Floor1> {
        let partitions = need(br.read(5))? as usize;
        let mut partition_class = Vec::with_capacity(partitions);
        for _ in 0..partitions {
            partition_class.push(need(br.read(4))? as u8);
        }
        let max_class = partition_class
            .iter()
            .map(|&c| c as i32)
            .max()
            .unwrap_or(-1);
        let mut f = Floor1 {
            partition_class,
            class_dims: [0; 16],
            class_subs: [0; 16],
            class_master: [0; 16],
            sub_books: [[-1; 8]; 16],
            multiplier: 1,
            xs: Vec::new(),
            sorted: Vec::new(),
            low: Vec::new(),
            high: Vec::new(),
        };
        let check = |b: u32| {
            if b as usize >= nbooks {
                Err(bad("floor 1 names a missing codebook"))
            } else {
                Ok(())
            }
        };
        for c in 0..(max_class + 1) as usize {
            f.class_dims[c] = need(br.read(3))? as u8 + 1;
            f.class_subs[c] = need(br.read(2))? as u8;
            if f.class_subs[c] > 0 {
                let m = need(br.read(8))?;
                check(m)?;
                f.class_master[c] = m as u8;
            }
            for j in 0..(1usize << f.class_subs[c]) {
                let b = need(br.read(8))? as i16 - 1;
                if b >= 0 {
                    check(b as u32)?;
                }
                f.sub_books[c][j] = b;
            }
        }
        f.multiplier = need(br.read(2))? as i32 + 1;
        let rangebits = need(br.read(4))?;
        f.xs = vec![0, 1 << rangebits];
        for &c in &f.partition_class {
            for _ in 0..f.class_dims[c as usize] {
                if f.xs.len() >= FLOOR1_MAX_VALUES {
                    return Err(bad("floor 1 lists more than 65 X values"));
                }
                f.xs.push(need(br.read(rangebits))? as i32);
            }
        }
        let mut sorted: Vec<usize> = (0..f.xs.len()).collect();
        sorted.sort_by_key(|&i| f.xs[i]);
        if sorted.windows(2).any(|w| f.xs[w[0]] == f.xs[w[1]]) {
            return Err(bad("floor 1 X values are not unique"));
        }
        f.sorted = sorted;
        f.low = vec![0; f.xs.len()];
        f.high = vec![1; f.xs.len()];
        for i in 2..f.xs.len() {
            let x = f.xs[i];
            let (mut lo, mut hi) = (0usize, 1usize);
            for n in 0..i {
                let v = f.xs[n];
                if v < x && v > f.xs[lo] {
                    lo = n;
                }
                if v > x && v < f.xs[hi] {
                    hi = n;
                }
            }
            f.low[i] = lo;
            f.high[i] = hi;
        }
        Ok(f)
    }

    fn range(&self) -> i32 {
        [256, 128, 86, 64][(self.multiplier - 1) as usize & 3]
    }

    fn decode(&self, br: &mut BitReader, books: &[Codebook], ys: &mut Vec<i32>) -> bool {
        self.decode_inner(br, books, ys).is_some()
    }

    fn decode_inner(
        &self,
        br: &mut BitReader,
        books: &[Codebook],
        ys: &mut Vec<i32>,
    ) -> Option<()> {
        if !br.read_bool().ok()? {
            return None;
        }
        let bits = ilog(self.range() as i64 - 1);
        ys.clear();
        ys.push(br.read(bits).ok()? as i32);
        ys.push(br.read(bits).ok()? as i32);
        for &class in &self.partition_class {
            let c = class as usize;
            let cdim = self.class_dims[c];
            let cbits = self.class_subs[c] as u32;
            let csub = (1u32 << cbits) - 1;
            let mut cval = 0u32;
            if cbits > 0 {
                cval = books.get(self.class_master[c] as usize)?.decode(br).ok()?;
            }
            for _ in 0..cdim {
                let book = self.sub_books[c][(cval & csub) as usize];
                cval >>= cbits;
                let y = if book >= 0 {
                    books.get(book as usize)?.decode(br).ok()? as i32
                } else {
                    0
                };
                ys.push(y);
            }
        }
        Some(())
    }

    /// Curve computation (spec 7.2.4), multiplied into `out`.
    fn apply(&self, ys: &[i32], out: &mut [f32]) {
        let values = self.xs.len();
        let range = self.range() as i64;
        let mut fy = [0i64; FLOOR1_MAX_VALUES];
        let mut step2 = [false; FLOOR1_MAX_VALUES];
        let y = |i: usize| ys.get(i).copied().unwrap_or(0) as i64;
        fy[0] = y(0);
        fy[1] = y(1);
        step2[0] = true;
        step2[1] = true;
        for i in 2..values {
            let (lo, hi) = (self.low[i], self.high[i]);
            let predicted = render_point(
                self.xs[lo] as i64,
                fy[lo],
                self.xs[hi] as i64,
                fy[hi],
                self.xs[i] as i64,
            );
            let val = y(i);
            let highroom = range - predicted;
            let lowroom = predicted;
            let room = if highroom < lowroom {
                highroom * 2
            } else {
                lowroom * 2
            };
            if val != 0 {
                step2[lo] = true;
                step2[hi] = true;
                step2[i] = true;
                fy[i] = if val >= room {
                    if highroom > lowroom {
                        val - lowroom + predicted
                    } else {
                        predicted - val + highroom - 1
                    }
                } else if val % 2 == 1 {
                    predicted - (val + 1) / 2
                } else {
                    predicted + val / 2
                };
            } else {
                step2[i] = false;
                fy[i] = predicted;
            }
        }
        // Valid setups cannot leave the range; hostile ones can (spec's suggested guard).
        for v in fy.iter_mut().take(values) {
            *v = (*v).clamp(0, range - 1);
        }
        let n = out.len() as i32;
        let mult = self.multiplier as i64;
        let first = self.sorted[0];
        let (mut lx, mut ly) = (self.xs[first], (fy[first] * mult) as i32);
        let (mut hx, mut hy) = (0i32, ly);
        for &i in &self.sorted[1..] {
            if step2[i] {
                hy = (fy[i] * mult) as i32;
                hx = self.xs[i];
                render_line(lx, ly, hx, hy, out);
                lx = hx;
                ly = hy;
            }
        }
        if hx < n {
            render_line(hx, hy, n, hy, out);
        }
    }
}

/// `floor1_inverse_dB_table` (spec 10.1), digits as printed there.
#[rustfmt::skip]
#[allow(clippy::excessive_precision)]
static INVERSE_DB: [f32; 256] = [
    1.0649863e-07, 1.1341951e-07, 1.2079015e-07, 1.2863978e-07,
    1.3699951e-07, 1.4590251e-07, 1.5538408e-07, 1.6548181e-07,
    1.7623575e-07, 1.8768855e-07, 1.9988561e-07, 2.1287530e-07,
    2.2670913e-07, 2.4144197e-07, 2.5713223e-07, 2.7384213e-07,
    2.9163793e-07, 3.1059021e-07, 3.3077411e-07, 3.5226968e-07,
    3.7516214e-07, 3.9954229e-07, 4.2550680e-07, 4.5315863e-07,
    4.8260743e-07, 5.1396998e-07, 5.4737065e-07, 5.8294187e-07,
    6.2082472e-07, 6.6116941e-07, 7.0413592e-07, 7.4989464e-07,
    7.9862701e-07, 8.5052630e-07, 9.0579828e-07, 9.6466216e-07,
    1.0273513e-06, 1.0941144e-06, 1.1652161e-06, 1.2409384e-06,
    1.3215816e-06, 1.4074654e-06, 1.4989305e-06, 1.5963394e-06,
    1.7000785e-06, 1.8105592e-06, 1.9282195e-06, 2.0535261e-06,
    2.1869758e-06, 2.3290978e-06, 2.4804557e-06, 2.6416497e-06,
    2.8133190e-06, 2.9961443e-06, 3.1908506e-06, 3.3982101e-06,
    3.6190449e-06, 3.8542308e-06, 4.1047004e-06, 4.3714470e-06,
    4.6555282e-06, 4.9580707e-06, 5.2802740e-06, 5.6234160e-06,
    5.9888572e-06, 6.3780469e-06, 6.7925283e-06, 7.2339451e-06,
    7.7040476e-06, 8.2047000e-06, 8.7378876e-06, 9.3057248e-06,
    9.9104632e-06, 1.0554501e-05, 1.1240392e-05, 1.1970856e-05,
    1.2748789e-05, 1.3577278e-05, 1.4459606e-05, 1.5399272e-05,
    1.6400004e-05, 1.7465768e-05, 1.8600792e-05, 1.9809576e-05,
    2.1096914e-05, 2.2467911e-05, 2.3928002e-05, 2.5482978e-05,
    2.7139006e-05, 2.8902651e-05, 3.0780908e-05, 3.2781225e-05,
    3.4911534e-05, 3.7180282e-05, 3.9596466e-05, 4.2169667e-05,
    4.4910090e-05, 4.7828601e-05, 5.0936773e-05, 5.4246931e-05,
    5.7772202e-05, 6.1526565e-05, 6.5524908e-05, 6.9783085e-05,
    7.4317983e-05, 7.9147585e-05, 8.4291040e-05, 8.9768747e-05,
    9.5602426e-05, 0.00010181521, 0.00010843174, 0.00011547824,
    0.00012298267, 0.00013097477, 0.00013948625, 0.00014855085,
    0.00015820453, 0.00016848555, 0.00017943469, 0.00019109536,
    0.00020351382, 0.00021673929, 0.00023082423, 0.00024582449,
    0.00026179955, 0.00027881276, 0.00029693158, 0.00031622787,
    0.00033677814, 0.00035866388, 0.00038197188, 0.00040679456,
    0.00043323036, 0.00046138411, 0.00049136745, 0.00052329927,
    0.00055730621, 0.00059352311, 0.00063209358, 0.00067317058,
    0.00071691700, 0.00076350630, 0.00081312324, 0.00086596457,
    0.00092223983, 0.00098217216, 0.0010459992,  0.0011139742,
    0.0011863665,  0.0012634633,  0.0013455702,  0.0014330129,
    0.0015261382,  0.0016253153,  0.0017309374,  0.0018434235,
    0.0019632195,  0.0020908006,  0.0022266726,  0.0023713743,
    0.0025254795,  0.0026895994,  0.0028643847,  0.0030505286,
    0.0032487691,  0.0034598925,  0.0036847358,  0.0039241906,
    0.0041792066,  0.0044507950,  0.0047400328,  0.0050480668,
    0.0053761186,  0.0057254891,  0.0060975636,  0.0064938176,
    0.0069158225,  0.0073652516,  0.0078438871,  0.0083536271,
    0.0088964928,  0.009474637,   0.010090352,   0.010746080,
    0.011444421,   0.012188144,   0.012980198,   0.013823725,
    0.014722068,   0.015678791,   0.016697687,   0.017782797,
    0.018938423,   0.020169149,   0.021479854,   0.022875735,
    0.024362330,   0.025945531,   0.027631618,   0.029427276,
    0.031339626,   0.033376252,   0.035545228,   0.037855157,
    0.040315199,   0.042935108,   0.045725273,   0.048696758,
    0.051861348,   0.055231591,   0.058820850,   0.062643361,
    0.066714279,   0.071049749,   0.075666962,   0.080584227,
    0.085821044,   0.091398179,   0.097337747,   0.10366330,
    0.11039993,    0.11757434,    0.12521498,    0.13335215,
    0.14201813,    0.15124727,    0.16107617,    0.17154380,
    0.18269168,    0.19456402,    0.20720788,    0.22067342,
    0.23501402,    0.25028656,    0.26655159,    0.28387361,
    0.30232132,    0.32196786,    0.34289114,    0.36517414,
    0.38890521,    0.41417847,    0.44109412,    0.46975890,
    0.50028648,    0.53279791,    0.56742212,    0.60429640,
    0.64356699,    0.68538959,    0.72993007,    0.77736504,
    0.82788260,    0.88168307,    0.9389798,     1.0,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_the_spec_curve() {
        // Each step is about 0.2735 dB apart: the table is exp(k * ln(10) * 0.0136...) shaped.
        for w in INVERSE_DB.windows(2) {
            let r = w[1] / w[0];
            assert!((r - 1.0650).abs() < 0.0005, "{r}");
        }
        assert_eq!(INVERSE_DB[255], 1.0);
    }

    #[test]
    fn render_line_matches_spec_steps() {
        // Hand-run of render_line(0, 10, 7, 13): base 0, ady 3, sy 1.
        // err: 3, 6->-1 y+1, 2, 5->-2 y+1, 1, 4->-3 y+1 ... computed below by hand:
        // x=0 y=10; x=1 err=3 y=10; x=2 err=6>=7? no y=10; x=3 err=9>=7 -> 2, y=11;
        // x=4 err=5 y=11; x=5 err=8 -> 1, y=12; x=6 err=4 y=12.
        let mut out = [1f32; 8];
        render_line(0, 10, 7, 13, &mut out);
        let want = [10, 10, 10, 11, 11, 12, 12];
        for (x, &y) in want.iter().enumerate() {
            assert_eq!(out[x], INVERSE_DB[y], "x {x}");
        }
        assert_eq!(out[7], 1.0);
        // Falling line with base -2: render_line(0, 20, 4, 11): dy -9, base -2, sy -3, ady 1.
        // x=0 20; x=1 err 1 -> 18; x=2 err 2 -> 16; x=3 err 3 -> 14.
        let mut out = [1f32; 4];
        render_line(0, 20, 4, 11, &mut out);
        let want = [20, 18, 16, 14];
        for (x, &y) in want.iter().enumerate() {
            assert_eq!(out[x], INVERSE_DB[y], "x {x}");
        }
        // Clipped at the vector end.
        let mut out = [1f32; 2];
        render_line(1, 5, 9, 5, &mut out);
        assert_eq!(out, [1.0, INVERSE_DB[5]]);
    }

    #[test]
    fn render_point_values() {
        assert_eq!(render_point(0, 0, 10, 10, 5), 5);
        assert_eq!(render_point(0, 10, 10, 0, 3), 7);
        assert_eq!(render_point(0, 0, 3, 1, 2), 0);
        assert_eq!(render_point(0, 0, 3, 2, 2), 1);
    }

    /// The X list of the spec's floor 1 example (section 7.2.1, n = 128) with our own Y values,
    /// set up directly and checked against a hand computation of steps 1 and 2.
    #[test]
    fn floor1_curve_hand_computed() {
        let xs = vec![0, 128, 64, 32, 96, 16, 48, 80, 112];
        let mut f = Floor1 {
            partition_class: vec![],
            class_dims: [0; 16],
            class_subs: [0; 16],
            class_master: [0; 16],
            sub_books: [[-1; 8]; 16],
            multiplier: 2,
            xs: xs.clone(),
            sorted: vec![],
            low: vec![],
            high: vec![],
        };
        let mut sorted: Vec<usize> = (0..xs.len()).collect();
        sorted.sort_by_key(|&i| xs[i]);
        f.sorted = sorted;
        f.low = vec![0; 9];
        f.high = vec![1; 9];
        for i in 2..9 {
            let (mut lo, mut hi) = (0, 1);
            for n in 0..i {
                if xs[n] < xs[i] && xs[n] > xs[lo] {
                    lo = n;
                }
                if xs[n] > xs[i] && xs[n] < xs[hi] {
                    hi = n;
                }
            }
            f.low[i] = lo;
            f.high[i] = hi;
        }
        assert_eq!(&f.low[2..], &[0, 0, 2, 0, 3, 2, 4]);
        assert_eq!(&f.high[2..], &[1, 2, 1, 3, 2, 4, 1]);
        // Range 128 (multiplier 2). Raw Y: 100, 20, then:
        // i=2 (x 64): predicted (0,100)-(128,20) at 64 = 100 - 80*64/128 = 60; val 0 -> 60.
        // i=3 (x 32): (0,100)-(64,60) at 32 = 100 - 40*32/64 = 80; val 5 (odd, room 2*48=96)
        //   -> 80 - 3 = 77.
        // i=4 (x 96): (64,60)-(128,20) at 96 = 60 - 40*32/64 = 40; val 4 -> 40 + 2 = 42.
        // i=5 (x 16): (0,100)-(32,77) at 16 = 100 - 23*16/32 = 89 (off 11); val 0 -> 89.
        // i=6 (x 48): (32,77)-(64,60) at 48 = 77 - 17*16/32 = 69 (off 8); val 0 -> 69.
        // i=7 (x 80): (64,60)-(96,42) at 80 = 60 - 18*16/32 = 51; val 200 >= room 2*51=102,
        //   highroom 77 > lowroom 51 -> 200 - 51 + 51 = 200, clamped later to 127.
        // i=8 (x 112): (96,42)-(128,20) at 112 = 42 - 22*16/32 = 31; val 1 -> 31 - 1 = 30.
        let ys = [100, 20, 0, 5, 4, 0, 0, 200, 1];
        // Flags: 0,1 set; 3 sets 0,2,3; 4 sets 2,1,4; 7 sets 2,4,7; 8 sets 4,1,8.
        // Sorted X with flags: 0(y100) 16(-) 32(77) 48(-) 64(60) 80(127) 96(42) 112(30) 128(20)
        // Lines (Y doubled): (0,200)-(32,154)-(64,120)-(80,254)-(96,84)-(112,60)-(128,40),
        // and n = 100 ends inside the (96,84)-(112,60) line... use n = 128 for the full curve.
        let mut out = vec![1f32; 128];
        f.apply(&ys, &mut out);
        let mut want = vec![1f32; 128];
        render_line(0, 200, 32, 154, &mut want);
        render_line(32, 154, 64, 120, &mut want);
        render_line(64, 120, 80, 254, &mut want);
        render_line(80, 254, 96, 84, &mut want);
        render_line(96, 84, 112, 60, &mut want);
        render_line(112, 60, 128, 40, &mut want);
        assert_eq!(out, want);
        // Spot values of the integer lines.
        assert_eq!(out[0], INVERSE_DB[200]);
        assert_eq!(out[32], INVERSE_DB[154]);
        assert_eq!(out[80], INVERSE_DB[254]);
        // (112,60)-(128,40): base -1, sy -2, ady 4; every fourth step drops by 2.
        assert_eq!(out[127], INVERSE_DB[42]);
    }

    /// `render_line` value by value, as the spec writes it.
    fn plain_line(x0: i32, y0: i32, x1: i32, y1: i32, out: &mut [f32]) {
        let (dy, adx) = (y1 - y0, x1 - x0);
        if adx <= 0 {
            return;
        }
        let base = dy / adx;
        let sy = if dy < 0 { base - 1 } else { base + 1 };
        let ady = dy.abs() - base.abs() * adx;
        let (mut y, mut err) = (y0, 0);
        for x in x0..x1.min(out.len() as i32) {
            out[x as usize] *= db(y);
            err += ady;
            if err >= adx {
                err -= adx;
                y += sy;
            } else {
                y += base;
            }
        }
    }

    #[test]
    fn lines_side_by_side_are_the_specs_line() {
        let start: Vec<f32> = (0..4096).map(|i| (i as f32 - 2048.5) * 0.37).collect();
        for adx in (1..=70).chain([127, 128, 129, 255, 1000, 4000, 4096, 9000]) {
            for (y0, y1) in (0..=255)
                .step_by(15)
                .flat_map(|a| [0, 1, 2, 7, 90, 128, 254, 255].map(|b| (a, b)))
            {
                for x0 in [0, 1, 13] {
                    let (mut a, mut b) = (start.clone(), start.clone());
                    // The line may also go on past the block.
                    let n = if adx % 3 == 0 { 40 } else { 4096 };
                    render_line(x0, y0, x0 + adx, y1, &mut a[..n]);
                    plain_line(x0, y0, x0 + adx, y1, &mut b[..n]);
                    assert!(
                        a.iter().zip(&b).all(|(a, b)| a.to_bits() == b.to_bits()),
                        "{x0} {y0} {adx} {y1}"
                    );
                }
            }
        }
    }
}
