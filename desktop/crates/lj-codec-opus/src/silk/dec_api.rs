// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/dec_API.c, silk/control.h, Copyright (c) 2006-2011 Skype
// Limited, BSD 3-Clause (see COPYING.libopus).

//! `silk_Decode`: one SILK frame (of up to three in a packet) for one or two channels,
//! including stereo unmixing and resampling to the API rate.

use super::decode::{decode_frame, decode_indices, decode_pulses, decoder_set_fs, init_decoder};
use super::macros::smulbb;
use super::stereo::{stereo_decode_mid_only, stereo_decode_pred, stereo_ms_to_lr, StereoDecState};
use super::tables::SILK_LBRR_FLAGS_ICDF_PTR;
use super::*;
use crate::range::RangeDecoder;

/// `silk_DecControlStruct`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecControl {
    /// Channels of the output (1 or 2).
    pub n_channels_api: i32,
    /// Channels coded in the packet (1 or 2).
    pub n_channels_internal: i32,
    /// Output rate: 8000, 12000, 16000, 24000 or 48000.
    pub api_sample_rate: i32,
    /// Internal rate of the packet: 8000, 12000 or 16000.
    pub internal_sample_rate: i32,
    /// Packet duration in ms: 10, 20, 40 or 60 (0 is treated as 10).
    pub payload_size_ms: i32,
    /// Out: pitch lag of the last frame at 48 kHz, 0 when unvoiced.
    pub prev_pitch_lag: i32,
}

/// `silk_decoder`: the SILK decoder state for up to two channels.
#[derive(Clone, Debug)]
pub struct SilkDecoder {
    channel_state: [ChannelState; 2],
    s_stereo: StereoDecState,
    n_channels_api: i32,
    n_channels_internal: i32,
    prev_decode_only_middle: i32,
}

impl Default for SilkDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SilkDecoder {
    /// A decoder after `silk_InitDecoder`.
    pub fn new() -> Self {
        let mut d = SilkDecoder {
            channel_state: [ChannelState::default(), ChannelState::default()],
            s_stereo: StereoDecState::default(),
            n_channels_api: 0,
            n_channels_internal: 0,
            prev_decode_only_middle: 0,
        };
        d.init();
        d
    }

    /// `silk_InitDecoder`: resets the state (the API channel counts are kept, as in C).
    pub fn init(&mut self) -> i32 {
        let mut ret = 0;
        for ch in self.channel_state.iter_mut() {
            ret = init_decoder(ch);
        }
        self.s_stereo = StereoDecState::default();
        self.prev_decode_only_middle = 0;
        ret
    }

    /// `silk_Decode`. `lost_flag`: 0 normal, 1 packet lost (PLC), 2 decode the in-band FEC
    /// (LBRR) copy. Writes `n_samples_out * ctl.n_channels_api` interleaved samples into `out`
    /// (which must hold at least that many and at least `n_channels_internal * (frame + 2)`
    /// internal-rate samples, as in C). Returns 0 or a SILK error code.
    pub fn decode(
        &mut self,
        ctl: &mut DecControl,
        lost_flag: i32,
        new_packet_flag: bool,
        rd: &mut RangeDecoder,
        out: &mut [i16],
        n_samples_out: &mut i32,
    ) -> i32 {
        let mut ret = 0;
        let mut decode_only_middle = 0i32;
        let mut ms_pred_q13 = [0i32; 2];
        let n_int = ctl.n_channels_internal as usize;
        debug_assert!(n_int == 1 || n_int == 2);
        if !(1..=2).contains(&n_int) {
            return SILK_DEC_INVALID_FRAME_SIZE;
        }

        if new_packet_flag {
            for n in 0..n_int {
                self.channel_state[n].n_frames_decoded = 0;
            }
        }
        if ctl.n_channels_internal > self.n_channels_internal {
            ret += init_decoder(&mut self.channel_state[1]);
        }
        let stereo_to_mono = ctl.n_channels_internal == 1
            && self.n_channels_internal == 2
            && ctl.internal_sample_rate == 1000 * self.channel_state[0].fs_khz;

        if self.channel_state[0].n_frames_decoded == 0 {
            for n in 0..n_int {
                let cs = &mut self.channel_state[n];
                match ctl.payload_size_ms {
                    0 | 10 => {
                        cs.n_frames_per_packet = 1;
                        cs.nb_subfr = 2;
                    }
                    20 => {
                        cs.n_frames_per_packet = 1;
                        cs.nb_subfr = 4;
                    }
                    40 => {
                        cs.n_frames_per_packet = 2;
                        cs.nb_subfr = 4;
                    }
                    60 => {
                        cs.n_frames_per_packet = 3;
                        cs.nb_subfr = 4;
                    }
                    _ => return SILK_DEC_INVALID_FRAME_SIZE,
                }
                let fs_khz_dec = (ctl.internal_sample_rate >> 10) + 1;
                if fs_khz_dec != 8 && fs_khz_dec != 12 && fs_khz_dec != 16 {
                    return SILK_DEC_INVALID_SAMPLING_FREQUENCY;
                }
                ret += decoder_set_fs(cs, fs_khz_dec, ctl.api_sample_rate);
            }
        }

        if ctl.n_channels_api == 2
            && ctl.n_channels_internal == 2
            && (self.n_channels_api == 1 || self.n_channels_internal == 1)
        {
            self.s_stereo.pred_prev_q13 = [0; 2];
            self.s_stereo.s_side = [0; 2];
            self.channel_state[1].resampler_state = self.channel_state[0].resampler_state.clone();
        }
        self.n_channels_api = ctl.n_channels_api;
        self.n_channels_internal = ctl.n_channels_internal;

        if ctl.api_sample_rate > MAX_API_FS_KHZ * 1000 || ctl.api_sample_rate < 8000 {
            return SILK_DEC_INVALID_SAMPLING_FREQUENCY;
        }

        if lost_flag != FLAG_PACKET_LOST && self.channel_state[0].n_frames_decoded == 0 {
            // VAD and LBRR flags of all frames in the packet.
            for n in 0..n_int {
                let cs = &mut self.channel_state[n];
                for i in 0..cs.n_frames_per_packet as usize {
                    cs.vad_flags[i] = rd.bit_logp(1) as i32;
                }
                cs.lbrr_flag = rd.bit_logp(1) as i32;
            }
            for n in 0..n_int {
                let cs = &mut self.channel_state[n];
                cs.lbrr_flags = [0; MAX_FRAMES_PER_PACKET];
                if cs.lbrr_flag != 0 {
                    if cs.n_frames_per_packet == 1 {
                        cs.lbrr_flags[0] = 1;
                    } else {
                        let sym = rd.icdf(
                            SILK_LBRR_FLAGS_ICDF_PTR[cs.n_frames_per_packet as usize - 2],
                            8,
                        ) + 1;
                        for i in 0..cs.n_frames_per_packet as usize {
                            cs.lbrr_flags[i] = (sym >> i) & 1;
                        }
                    }
                }
            }
            if lost_flag == FLAG_DECODE_NORMAL {
                // Skip the LBRR data.
                for i in 0..self.channel_state[0].n_frames_per_packet as usize {
                    for n in 0..n_int {
                        if self.channel_state[n].lbrr_flags[i] != 0 {
                            let mut pulses = [0i16; MAX_FRAME_LENGTH];
                            if n_int == 2 && n == 0 {
                                stereo_decode_pred(rd, &mut ms_pred_q13);
                                if self.channel_state[1].lbrr_flags[i] == 0 {
                                    decode_only_middle = stereo_decode_mid_only(rd);
                                }
                            }
                            let cond_coding =
                                if i > 0 && self.channel_state[n].lbrr_flags[i - 1] != 0 {
                                    CODE_CONDITIONALLY
                                } else {
                                    CODE_INDEPENDENTLY
                                };
                            let cs = &mut self.channel_state[n];
                            decode_indices(cs, rd, i, true, cond_coding);
                            decode_pulses(
                                rd,
                                &mut pulses,
                                cs.indices.signal_type as i32,
                                cs.indices.quant_offset_type as i32,
                                cs.frame_length,
                            );
                        }
                    }
                }
            }
        }

        // Stereo prediction weights.
        if n_int == 2 {
            let nfd = self.channel_state[0].n_frames_decoded as usize;
            if lost_flag == FLAG_DECODE_NORMAL
                || (lost_flag == FLAG_DECODE_LBRR && self.channel_state[0].lbrr_flags[nfd] == 1)
            {
                stereo_decode_pred(rd, &mut ms_pred_q13);
                if (lost_flag == FLAG_DECODE_NORMAL && self.channel_state[1].vad_flags[nfd] == 0)
                    || (lost_flag == FLAG_DECODE_LBRR && self.channel_state[1].lbrr_flags[nfd] == 0)
                {
                    decode_only_middle = stereo_decode_mid_only(rd);
                } else {
                    decode_only_middle = 0;
                }
            } else {
                for n in 0..2 {
                    ms_pred_q13[n] = self.s_stereo.pred_prev_q13[n] as i32;
                }
            }
        }

        // Reset the side channel decoder state when it starts again after mid-only frames.
        if n_int == 2 && decode_only_middle == 0 && self.prev_decode_only_middle == 1 {
            let cs1 = &mut self.channel_state[1];
            cs1.out_buf.fill(0);
            cs1.s_lpc_q14_buf.fill(0);
            cs1.lag_prev = 100;
            cs1.last_gain_index = 10;
            cs1.prev_signal_type = TYPE_NO_VOICE_ACTIVITY;
            cs1.first_frame_after_reset = 1;
        }

        let frame_len0 = self.channel_state[0].frame_length as usize;
        let stride = frame_len0 + 2;
        // samplesOut1_tmp[0] and [1]: two samples of history then the frame.
        let mut tmp = vec![0i16; 2 * stride];

        let has_side = if lost_flag == FLAG_DECODE_NORMAL {
            decode_only_middle == 0
        } else {
            self.prev_decode_only_middle == 0
                || (n_int == 2
                    && lost_flag == FLAG_DECODE_LBRR
                    && self.channel_state[1].lbrr_flags
                        [self.channel_state[1].n_frames_decoded as usize]
                        == 1)
        };

        let mut n_samples_out_dec: i32 = 0;
        for n in 0..n_int {
            if n == 0 || has_side {
                let frame_index = self.channel_state[0].n_frames_decoded - n as i32;
                let cond_coding = if frame_index <= 0 {
                    CODE_INDEPENDENTLY
                } else if lost_flag == FLAG_DECODE_LBRR {
                    if self.channel_state[n].lbrr_flags[frame_index as usize - 1] != 0 {
                        CODE_CONDITIONALLY
                    } else {
                        CODE_INDEPENDENTLY
                    }
                } else if n > 0 && self.prev_decode_only_middle != 0 {
                    CODE_INDEPENDENTLY_NO_LTP_SCALING
                } else {
                    CODE_CONDITIONALLY
                };
                let dst = &mut tmp[n * stride + 2..(n + 1) * stride];
                n_samples_out_dec =
                    decode_frame(&mut self.channel_state[n], rd, dst, lost_flag, cond_coding);
            } else {
                tmp[n * stride + 2..n * stride + 2 + n_samples_out_dec as usize].fill(0);
            }
            self.channel_state[n].n_frames_decoded += 1;
        }
        let nsd = n_samples_out_dec as usize;

        if ctl.n_channels_api == 2 && n_int == 2 {
            let (t0, t1) = tmp.split_at_mut(stride);
            stereo_ms_to_lr(
                &mut self.s_stereo,
                t0,
                t1,
                &ms_pred_q13,
                self.channel_state[0].fs_khz,
                nsd,
            );
        } else {
            tmp[..2].copy_from_slice(&self.s_stereo.s_mid);
            self.s_stereo.s_mid.copy_from_slice(&tmp[nsd..nsd + 2]);
        }

        *n_samples_out =
            n_samples_out_dec * ctl.api_sample_rate / smulbb(self.channel_state[0].fs_khz, 1000);
        let nso = *n_samples_out as usize;
        let mut resample_buf = vec![0i16; nso];
        let api2 = ctl.n_channels_api == 2;

        for n in 0..(ctl.n_channels_api.min(ctl.n_channels_internal)) as usize {
            let src = &tmp[n * stride + 1..n * stride + 1 + nsd];
            if api2 {
                ret += self.channel_state[n]
                    .resampler_state
                    .process(&mut resample_buf, src);
                for i in 0..nso {
                    out[n + 2 * i] = resample_buf[i];
                }
            } else {
                ret += self.channel_state[n]
                    .resampler_state
                    .process(&mut out[..nso], src);
            }
        }

        if api2 && n_int == 1 {
            if stereo_to_mono {
                let src = &tmp[1..1 + nsd];
                ret += self.channel_state[1]
                    .resampler_state
                    .process(&mut resample_buf, src);
                for i in 0..nso {
                    out[1 + 2 * i] = resample_buf[i];
                }
            } else {
                for i in 0..nso {
                    out[1 + 2 * i] = out[2 * i];
                }
            }
        }

        let cs0 = &self.channel_state[0];
        if cs0.prev_signal_type == TYPE_VOICED {
            const MULT_TAB: [i32; 3] = [6, 4, 3];
            ctl.prev_pitch_lag = cs0.lag_prev * MULT_TAB[((cs0.fs_khz - 8) >> 2) as usize];
        } else {
            ctl.prev_pitch_lag = 0;
        }

        if lost_flag == FLAG_PACKET_LOST {
            for i in 0..self.n_channels_internal as usize {
                self.channel_state[i].last_gain_index = 10;
            }
        } else {
            self.prev_decode_only_middle = decode_only_middle;
        }
        ret
    }
}
