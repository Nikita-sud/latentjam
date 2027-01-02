// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/resampler.c, silk/resampler_private_AR2.c,
// silk/resampler_private_down_FIR.c, silk/resampler_private_IIR_FIR.c,
// silk/resampler_private_up2_HQ.c, silk/resampler_rom.h, silk/resampler_structs.h,
// silk/resampler_private.h, Copyright (c) 2006-2011 Skype Limited,
// BSD 3-Clause (see COPYING.libopus).

//! The SILK decoder's resampler from the internal rate (8/12/16 kHz) to the API rate
//! (8/12/16/24/48 kHz).

use super::macros::*;
use super::tables::*;

const RESAMPLER_DOWN_ORDER_FIR0: usize = 18;
const RESAMPLER_DOWN_ORDER_FIR1: usize = 24;
const RESAMPLER_DOWN_ORDER_FIR2: usize = 36;
const RESAMPLER_ORDER_FIR_12: usize = 8;
const RESAMPLER_MAX_BATCH_SIZE_MS: i32 = 10;
const SILK_RESAMPLER_MAX_FIR_ORDER: usize = 36;
const SILK_RESAMPLER_MAX_IIR_ORDER: usize = 6;

const UP2_HQ_0: [i32; 3] = [1746, 14986, 39083 - 65536];
const UP2_HQ_1: [i32; 3] = [6854, 25769, 55542 - 65536];

const DELAY_MATRIX_DEC: [[i32; 5]; 3] = [[4, 0, 2, 0, 0], [0, 9, 4, 7, 4], [0, 3, 12, 7, 7]];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Function {
    #[default]
    Copy,
    Up2Hq,
    IirFir,
    DownFir,
}

/// `silk_resampler_state_struct`. The C union `sFIR` is two separate arrays here: only
/// `silk_resampler_init` (which clears everything) switches between its two uses.
#[derive(Clone, Debug)]
pub struct Resampler {
    s_iir: [i32; SILK_RESAMPLER_MAX_IIR_ORDER],
    s_fir_i32: [i32; SILK_RESAMPLER_MAX_FIR_ORDER],
    s_fir_i16: [i16; RESAMPLER_ORDER_FIR_12],
    delay_buf: [i16; 48],
    function: Function,
    batch_size: i32,
    inv_ratio_q16: i32,
    fir_order: usize,
    fir_fracs: i32,
    fs_in_khz: i32,
    fs_out_khz: i32,
    input_delay: i32,
    coefs: &'static [i16],
}

impl Default for Resampler {
    fn default() -> Self {
        Resampler {
            s_iir: [0; SILK_RESAMPLER_MAX_IIR_ORDER],
            s_fir_i32: [0; SILK_RESAMPLER_MAX_FIR_ORDER],
            s_fir_i16: [0; RESAMPLER_ORDER_FIR_12],
            delay_buf: [0; 48],
            function: Function::Copy,
            batch_size: 0,
            inv_ratio_q16: 0,
            fir_order: 0,
            fir_fracs: 0,
            fs_in_khz: 0,
            fs_out_khz: 0,
            input_delay: 0,
            coefs: &[],
        }
    }
}

fn rate_id(r: i32) -> usize {
    ((((r >> 12) - (r > 16000) as i32) >> (r > 24000) as i32) - 1) as usize
}

impl Resampler {
    /// `silk_resampler_init` for the decoder (`forEnc` = 0). Returns 0, or -1 for rates the
    /// decoder does not support.
    pub fn init(&mut self, fs_hz_in: i32, fs_hz_out: i32) -> i32 {
        *self = Resampler::default();
        if !matches!(fs_hz_in, 8000 | 12000 | 16000)
            || !matches!(fs_hz_out, 8000 | 12000 | 16000 | 24000 | 48000)
        {
            return -1;
        }
        self.input_delay = DELAY_MATRIX_DEC[rate_id(fs_hz_in)][rate_id(fs_hz_out)];
        self.fs_in_khz = fs_hz_in / 1000;
        self.fs_out_khz = fs_hz_out / 1000;
        self.batch_size = self.fs_in_khz * RESAMPLER_MAX_BATCH_SIZE_MS;
        let mut up2x = 0;
        if fs_hz_out > fs_hz_in {
            if fs_hz_out == fs_hz_in * 2 {
                self.function = Function::Up2Hq;
            } else {
                self.function = Function::IirFir;
                up2x = 1;
            }
        } else if fs_hz_out < fs_hz_in {
            self.function = Function::DownFir;
            if fs_hz_out * 4 == fs_hz_in * 3 {
                self.fir_fracs = 3;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR0;
                self.coefs = &SILK_RESAMPLER_3_4_COEFS;
            } else if fs_hz_out * 3 == fs_hz_in * 2 {
                self.fir_fracs = 2;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR0;
                self.coefs = &SILK_RESAMPLER_2_3_COEFS;
            } else if fs_hz_out * 2 == fs_hz_in {
                self.fir_fracs = 1;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR1;
                self.coefs = &SILK_RESAMPLER_1_2_COEFS;
            } else if fs_hz_out * 3 == fs_hz_in {
                self.fir_fracs = 1;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR2;
                self.coefs = &SILK_RESAMPLER_1_3_COEFS;
            } else if fs_hz_out * 4 == fs_hz_in {
                self.fir_fracs = 1;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR2;
                self.coefs = &SILK_RESAMPLER_1_4_COEFS;
            } else if fs_hz_out * 6 == fs_hz_in {
                self.fir_fracs = 1;
                self.fir_order = RESAMPLER_DOWN_ORDER_FIR2;
                self.coefs = &SILK_RESAMPLER_1_6_COEFS;
            } else {
                return -1;
            }
        } else {
            self.function = Function::Copy;
        }
        self.inv_ratio_q16 = lshift(lshift(fs_hz_in, 14 + up2x) / fs_hz_out, 2);
        while smulww(self.inv_ratio_q16, fs_hz_out) < lshift(fs_hz_in, up2x) {
            self.inv_ratio_q16 += 1;
        }
        0
    }

    /// `silk_resampler`: resamples `inp` (at least 1 ms) into `out`.
    pub fn process(&mut self, out: &mut [i16], inp: &[i16]) -> i32 {
        let in_len = inp.len() as i32;
        debug_assert!(in_len >= self.fs_in_khz);
        let n_samples = (self.fs_in_khz - self.input_delay) as usize;
        let d = self.input_delay as usize;
        let fin = self.fs_in_khz as usize;
        let fout = self.fs_out_khz as usize;
        self.delay_buf[d..d + n_samples].copy_from_slice(&inp[..n_samples]);
        let delay = self.delay_buf;
        let rest = &inp[n_samples..];
        let rest_len = (in_len - self.fs_in_khz) as usize;
        match self.function {
            Function::Up2Hq => {
                up2_hq(&mut self.s_iir, out, &delay[..fin]);
                up2_hq(&mut self.s_iir, &mut out[fout..], &rest[..rest_len]);
            }
            Function::IirFir => {
                self.iir_fir(out, &delay[..fin]);
                self.iir_fir(&mut out[fout..], &rest[..rest_len]);
            }
            Function::DownFir => {
                self.down_fir(out, &delay[..fin]);
                self.down_fir(&mut out[fout..], &rest[..rest_len]);
            }
            Function::Copy => {
                out[..fin].copy_from_slice(&delay[..fin]);
                out[fout..fout + rest_len].copy_from_slice(&rest[..rest_len]);
            }
        }
        let l = inp.len();
        self.delay_buf[..d].copy_from_slice(&inp[l - d..]);
        0
    }

    /// `silk_resampler_private_IIR_FIR`: 2x up-sampling, then fractional FIR interpolation.
    fn iir_fir(&mut self, mut out: &mut [i16], mut inp: &[i16]) {
        let mut buf = vec![0i16; 2 * self.batch_size as usize + RESAMPLER_ORDER_FIR_12];
        buf[..RESAMPLER_ORDER_FIR_12].copy_from_slice(&self.s_fir_i16);
        let inc = self.inv_ratio_q16;
        let mut in_len = inp.len() as i32;
        let mut n_in;
        loop {
            n_in = in_len.min(self.batch_size);
            up2_hq(
                &mut self.s_iir,
                &mut buf[RESAMPLER_ORDER_FIR_12..],
                &inp[..n_in as usize],
            );
            let max_index_q16 = lshift(n_in, 16 + 1);
            let mut o = 0usize;
            let mut index_q16 = 0i32;
            while index_q16 < max_index_q16 {
                let ti = smulwb(index_q16 & 0xffff, 12) as usize;
                let at = (index_q16 >> 16) as usize;
                let taps = &INTERPOLATION_TAPS[ti];
                let r = buf[at..at + 8]
                    .iter()
                    .zip(taps)
                    .fold(0i32, |r, (&b, &t)| r.wrapping_add(b as i32 * t as i32));
                out[o] = sat16(rshift_round(r, 15)) as i16;
                o += 1;
                index_q16 = index_q16.wrapping_add(inc);
            }
            out = &mut out[o..];
            inp = &inp[n_in as usize..];
            in_len -= n_in;
            if in_len > 0 {
                let s = (n_in as usize) << 1;
                buf.copy_within(s..s + RESAMPLER_ORDER_FIR_12, 0);
            } else {
                break;
            }
        }
        let s = (n_in as usize) << 1;
        self.s_fir_i16
            .copy_from_slice(&buf[s..s + RESAMPLER_ORDER_FIR_12]);
    }

    /// `silk_resampler_private_down_FIR`: AR2 filter, then polyphase FIR decimation.
    fn down_fir(&mut self, mut out: &mut [i16], mut inp: &[i16]) {
        let order = self.fir_order;
        let mut buf = vec![0i32; self.batch_size as usize + order];
        buf[..order].copy_from_slice(&self.s_fir_i32[..order]);
        let coefs = self.coefs;
        let fir = &coefs[2..];
        let inc = self.inv_ratio_q16;
        let mut in_len = inp.len() as i32;
        let mut n_in;
        loop {
            n_in = in_len.min(self.batch_size);
            ar2(
                &mut self.s_iir,
                &mut buf[order..],
                &inp[..n_in as usize],
                coefs,
            );
            let max_index_q16 = lshift(n_in, 16);
            let o = down_fir_interpol(out, &buf, fir, order, self.fir_fracs, max_index_q16, inc);
            out = &mut out[o..];
            inp = &inp[n_in as usize..];
            in_len -= n_in;
            if in_len > 1 {
                buf.copy_within(n_in as usize..n_in as usize + order, 0);
            } else {
                break;
            }
        }
        self.s_fir_i32[..order].copy_from_slice(&buf[n_in as usize..n_in as usize + order]);
    }
}

/// All eight taps for each of the twelve places between two samples: a row of the table, then
/// the row from the other end backwards.
pub(crate) static INTERPOLATION_TAPS: [[i16; 8]; 12] = {
    let mut taps = [[0i16; 8]; 12];
    let mut row = 0;
    while row < 12 {
        let mut c = 0;
        while c < 4 {
            taps[row][c] = SILK_RESAMPLER_FRAC_FIR_12[row * 4 + c];
            taps[row][7 - c] = SILK_RESAMPLER_FRAC_FIR_12[(11 - row) * 4 + c];
            c += 1;
        }
        row += 1;
    }
    taps
};

/// `silk_resampler_private_up2_HQ`: 2x up-sampling with all-pass sections.
fn up2_hq(s: &mut [i32; 6], out: &mut [i16], inp: &[i16]) {
    for (k, &x) in inp.iter().enumerate() {
        let in32 = lshift(x as i32, 10);
        let mut y = in32.wrapping_sub(s[0]);
        let mut xx = smulwb(y, UP2_HQ_0[0]);
        let mut out32_1 = s[0].wrapping_add(xx);
        s[0] = in32.wrapping_add(xx);
        y = out32_1.wrapping_sub(s[1]);
        xx = smulwb(y, UP2_HQ_0[1]);
        let mut out32_2 = s[1].wrapping_add(xx);
        s[1] = out32_1.wrapping_add(xx);
        y = out32_2.wrapping_sub(s[2]);
        xx = smlawb(y, y, UP2_HQ_0[2]);
        out32_1 = s[2].wrapping_add(xx);
        s[2] = out32_2.wrapping_add(xx);
        out[2 * k] = sat16(rshift_round(out32_1, 10)) as i16;

        y = in32.wrapping_sub(s[3]);
        xx = smulwb(y, UP2_HQ_1[0]);
        out32_1 = s[3].wrapping_add(xx);
        s[3] = in32.wrapping_add(xx);
        y = out32_1.wrapping_sub(s[4]);
        xx = smulwb(y, UP2_HQ_1[1]);
        out32_2 = s[4].wrapping_add(xx);
        s[4] = out32_1.wrapping_add(xx);
        y = out32_2.wrapping_sub(s[5]);
        xx = smlawb(y, y, UP2_HQ_1[2]);
        out32_1 = s[5].wrapping_add(xx);
        s[5] = out32_2.wrapping_add(xx);
        out[2 * k + 1] = sat16(rshift_round(out32_1, 10)) as i16;
    }
}

/// `silk_resampler_private_AR2`
fn ar2(s: &mut [i32; 6], out_q8: &mut [i32], inp: &[i16], a_q14: &[i16]) {
    for (k, &x) in inp.iter().enumerate() {
        let mut out32 = s[0].wrapping_add(lshift(x as i32, 8));
        out_q8[k] = out32;
        out32 = lshift(out32, 2);
        s[0] = smlawb(s[1], out32, a_q14[0] as i32);
        s[1] = smulwb(out32, a_q14[1] as i32);
    }
}

/// `silk_resampler_private_down_FIR_INTERPOL`; returns the number of samples written.
fn down_fir_interpol(
    out: &mut [i16],
    buf: &[i32],
    c: &[i16],
    order: usize,
    fracs: i32,
    max_index_q16: i32,
    inc: i32,
) -> usize {
    let mut o = 0usize;
    let mut index_q16 = 0i32;
    while index_q16 < max_index_q16 {
        let b = &buf[(index_q16 >> 16) as usize..];
        let res_q6 = match order {
            RESAMPLER_DOWN_ORDER_FIR0 => {
                let ii = smulwb(index_q16 & 0xffff, fracs) as usize;
                let ip = &c[RESAMPLER_DOWN_ORDER_FIR0 / 2 * ii..];
                let mut r = smulwb(b[0], ip[0] as i32);
                for j in 1..9 {
                    r = smlawb(r, b[j], ip[j] as i32);
                }
                let ip = &c[RESAMPLER_DOWN_ORDER_FIR0 / 2 * (fracs as usize - 1 - ii)..];
                for j in 0..9 {
                    r = smlawb(r, b[17 - j], ip[j] as i32);
                }
                r
            }
            RESAMPLER_DOWN_ORDER_FIR1 => {
                let mut r = smulwb(b[0].wrapping_add(b[23]), c[0] as i32);
                for j in 1..12 {
                    r = smlawb(r, b[j].wrapping_add(b[23 - j]), c[j] as i32);
                }
                r
            }
            _ => {
                let mut r = smulwb(b[0].wrapping_add(b[35]), c[0] as i32);
                for j in 1..18 {
                    r = smlawb(r, b[j].wrapping_add(b[35 - j]), c[j] as i32);
                }
                r
            }
        };
        out[o] = sat16(rshift_round(res_q6, 6)) as i16;
        o += 1;
        index_q16 = index_q16.wrapping_add(inc);
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_decoder_rate_pair_inits_and_runs() {
        for fin in [8000, 12000, 16000] {
            for fout in [8000, 12000, 16000, 24000, 48000] {
                let mut r = Resampler::default();
                assert_eq!(r.init(fin, fout), 0);
                let n_in = (fin / 1000 * 20) as usize;
                let inp: Vec<i16> = (0..n_in).map(|i| ((i * 977) % 20000) as i16).collect();
                let mut out = vec![0i16; (fout / 1000 * 20) as usize];
                r.process(&mut out, &inp);
            }
        }
    }
}
