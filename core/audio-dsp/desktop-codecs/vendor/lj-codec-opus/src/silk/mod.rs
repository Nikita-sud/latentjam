// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.
//
// Derived from libopus 1.3.1, silk/define.h, silk/structs.h, silk/control.h, silk/PLC.h,
// silk/pitch_est_defines.h, silk/errors.h, Copyright (c) 2006-2011 Skype Limited,
// BSD 3-Clause (see COPYING.libopus).

//! The SILK decoder of RFC 6716 section 4.2, ported from the libopus reference. SILK decoding
//! is integer arithmetic (also in the float build); the port keeps it bit-exact.

// The ported loops index several parallel arrays the way the C does; rewriting them as
// iterator chains would obscure the line-by-line correspondence with the reference.
#![allow(clippy::needless_range_loop, clippy::explicit_counter_loop)]

mod cng;
mod dec_api;
mod decode;
mod macros;
mod nlsf;
mod plc;
mod resampler;
mod sigproc;
mod stereo;
#[rustfmt::skip]
mod tables;

pub use dec_api::{DecControl, SilkDecoder};

// define.h
pub(crate) const MAX_FRAMES_PER_PACKET: usize = 3;
pub(crate) const MAX_API_FS_KHZ: i32 = 48;
pub(crate) const TYPE_NO_VOICE_ACTIVITY: i32 = 0;
pub(crate) const TYPE_VOICED: i32 = 2;
pub(crate) const CODE_INDEPENDENTLY: i32 = 0;
pub(crate) const CODE_INDEPENDENTLY_NO_LTP_SCALING: i32 = 1;
pub(crate) const CODE_CONDITIONALLY: i32 = 2;
pub(crate) const STEREO_INTERP_LEN_MS: i32 = 8;
pub(crate) const MAX_NB_SUBFR: usize = 4;
pub(crate) const LTP_MEM_LENGTH_MS: i32 = 20;
pub(crate) const SUB_FRAME_LENGTH_MS: i32 = 5;
pub(crate) const MAX_FS_KHZ: usize = 16;
pub(crate) const MAX_SUB_FRAME_LENGTH: usize = SUB_FRAME_LENGTH_MS as usize * MAX_FS_KHZ;
pub(crate) const MAX_FRAME_LENGTH: usize = MAX_SUB_FRAME_LENGTH * MAX_NB_SUBFR;
pub(crate) const N_LEVELS_QGAIN: i32 = 64;
pub(crate) const MIN_QGAIN_DB: i32 = 2;
pub(crate) const MAX_QGAIN_DB: i32 = 88;
pub(crate) const MAX_DELTA_GAIN_QUANT: i32 = 36;
pub(crate) const MIN_DELTA_GAIN_QUANT: i32 = -4;
pub(crate) const QUANT_LEVEL_ADJUST_Q10: i32 = 80;
pub(crate) const MAX_LPC_STABILIZE_ITERATIONS: i32 = 16;
pub(crate) const MAX_LPC_ORDER: usize = 16;
pub(crate) const MIN_LPC_ORDER: usize = 10;
pub(crate) const LTP_ORDER: usize = 5;
pub(crate) const SHELL_CODEC_FRAME_LENGTH: usize = 16;
pub(crate) const LOG2_SHELL_CODEC_FRAME_LENGTH: i32 = 4;
pub(crate) const MAX_NB_SHELL_BLOCKS: usize = MAX_FRAME_LENGTH / SHELL_CODEC_FRAME_LENGTH;
pub(crate) const N_RATE_LEVELS: usize = 10;
pub(crate) const SILK_MAX_PULSES: i32 = 16;
pub(crate) const NLSF_QUANT_MAX_AMPLITUDE: i32 = 4;
pub(crate) const BWE_AFTER_LOSS_Q16: i32 = 63570;
pub(crate) const CNG_BUF_MASK_MAX: i32 = 255;
pub(crate) const CNG_GAIN_SMTH_Q16: i32 = 4634;
pub(crate) const CNG_NLSF_SMTH_Q16: i32 = 16348;

// control.h
pub(crate) const FLAG_DECODE_NORMAL: i32 = 0;
pub(crate) const FLAG_PACKET_LOST: i32 = 1;
pub(crate) const FLAG_DECODE_LBRR: i32 = 2;

// errors.h
pub(crate) const SILK_DEC_INVALID_SAMPLING_FREQUENCY: i32 = -200;
pub(crate) const SILK_DEC_INVALID_FRAME_SIZE: i32 = -203;

// pitch_est_defines.h
pub(crate) const PE_MAX_NB_SUBFR: usize = 4;
pub(crate) const PE_MIN_LAG_MS: i32 = 2;
pub(crate) const PE_MAX_LAG_MS: i32 = 18;
pub(crate) const PE_NB_CBKS_STAGE2_EXT: usize = 11;
pub(crate) const PE_NB_CBKS_STAGE3_MAX: usize = 34;
pub(crate) const PE_NB_CBKS_STAGE3_10MS: usize = 12;
pub(crate) const PE_NB_CBKS_STAGE2_10MS: usize = 3;

/// Which pitch-contour iCDF table a channel uses (`pitch_contour_iCDF` pointer in C).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ContourTable {
    #[default]
    Wb20,
    Nb20,
    Wb10,
    Nb10,
}

/// `SideInfoIndices`
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SideInfoIndices {
    pub gains_indices: [i8; MAX_NB_SUBFR],
    pub ltp_index: [i8; MAX_NB_SUBFR],
    pub nlsf_indices: [i8; MAX_LPC_ORDER + 1],
    pub lag_index: i16,
    pub contour_index: i8,
    pub signal_type: i8,
    pub quant_offset_type: i8,
    pub nlsf_interp_coef_q2: i8,
    pub per_index: i8,
    pub ltp_scale_index: i8,
    pub seed: i8,
}

/// `silk_PLC_struct`
#[derive(Clone, Debug, Default)]
pub(crate) struct PlcState {
    pub pitch_l_q8: i32,
    pub ltp_coef_q14: [i16; LTP_ORDER],
    pub prev_lpc_q12: [i16; MAX_LPC_ORDER],
    pub last_frame_lost: i32,
    pub rand_seed: i32,
    pub rand_scale_q14: i16,
    pub conc_energy: i32,
    pub conc_energy_shift: i32,
    pub prev_ltp_scale_q14: i16,
    pub prev_gain_q16: [i32; 2],
    pub fs_khz: i32,
    pub nb_subfr: i32,
    pub subfr_length: i32,
}

/// `silk_CNG_struct`
#[derive(Clone, Debug)]
pub(crate) struct CngState {
    pub exc_buf_q14: [i32; MAX_FRAME_LENGTH],
    pub smth_nlsf_q15: [i16; MAX_LPC_ORDER],
    pub synth_state: [i32; MAX_LPC_ORDER],
    pub smth_gain_q16: i32,
    pub rand_seed: i32,
    pub fs_khz: i32,
}

impl Default for CngState {
    fn default() -> Self {
        CngState {
            exc_buf_q14: [0; MAX_FRAME_LENGTH],
            smth_nlsf_q15: [0; MAX_LPC_ORDER],
            synth_state: [0; MAX_LPC_ORDER],
            smth_gain_q16: 0,
            rand_seed: 0,
            fs_khz: 0,
        }
    }
}

/// `silk_decoder_state`: one channel.
#[derive(Clone, Debug)]
pub(crate) struct ChannelState {
    pub prev_gain_q16: i32,
    pub exc_q14: [i32; MAX_FRAME_LENGTH],
    pub s_lpc_q14_buf: [i32; MAX_LPC_ORDER],
    pub out_buf: [i16; MAX_FRAME_LENGTH + 2 * MAX_SUB_FRAME_LENGTH],
    pub lag_prev: i32,
    pub last_gain_index: i8,
    pub fs_khz: i32,
    pub fs_api_hz: i32,
    pub nb_subfr: i32,
    pub frame_length: i32,
    pub subfr_length: i32,
    pub ltp_mem_length: i32,
    pub lpc_order: i32,
    pub prev_nlsf_q15: [i16; MAX_LPC_ORDER],
    pub first_frame_after_reset: i32,
    /// `pitch_lag_low_bits_iCDF`: the uniform table size (4, 6 or 8); 0 before the first
    /// `silk_decoder_set_fs`.
    pub pitch_lag_low_bits: u8,
    pub pitch_contour: ContourTable,
    pub n_frames_decoded: i32,
    pub n_frames_per_packet: i32,
    pub ec_prev_signal_type: i32,
    pub ec_prev_lag_index: i16,
    pub vad_flags: [i32; MAX_FRAMES_PER_PACKET],
    pub lbrr_flag: i32,
    pub lbrr_flags: [i32; MAX_FRAMES_PER_PACKET],
    pub resampler_state: resampler::Resampler,
    /// `psNLSF_CB`: true for the wideband codebook, false for NB/MB (the C pointer is set by
    /// every `silk_decoder_set_fs` that changes the rate, before any use).
    pub nlsf_cb_wb: bool,
    pub indices: SideInfoIndices,
    pub s_cng: CngState,
    pub loss_cnt: i32,
    pub prev_signal_type: i32,
    pub s_plc: PlcState,
}

impl Default for ChannelState {
    fn default() -> Self {
        ChannelState {
            prev_gain_q16: 0,
            exc_q14: [0; MAX_FRAME_LENGTH],
            s_lpc_q14_buf: [0; MAX_LPC_ORDER],
            out_buf: [0; MAX_FRAME_LENGTH + 2 * MAX_SUB_FRAME_LENGTH],
            lag_prev: 0,
            last_gain_index: 0,
            fs_khz: 0,
            fs_api_hz: 0,
            nb_subfr: 0,
            frame_length: 0,
            subfr_length: 0,
            ltp_mem_length: 0,
            lpc_order: 0,
            prev_nlsf_q15: [0; MAX_LPC_ORDER],
            first_frame_after_reset: 0,
            pitch_lag_low_bits: 0,
            pitch_contour: ContourTable::default(),
            n_frames_decoded: 0,
            n_frames_per_packet: 0,
            ec_prev_signal_type: 0,
            ec_prev_lag_index: 0,
            vad_flags: [0; MAX_FRAMES_PER_PACKET],
            lbrr_flag: 0,
            lbrr_flags: [0; MAX_FRAMES_PER_PACKET],
            resampler_state: resampler::Resampler::default(),
            nlsf_cb_wb: false,
            indices: SideInfoIndices::default(),
            s_cng: CngState::default(),
            loss_cnt: 0,
            prev_signal_type: 0,
            s_plc: PlcState::default(),
        }
    }
}

impl ChannelState {
    pub(crate) fn nlsf_cb(&self) -> &'static tables::NlsfCb {
        if self.nlsf_cb_wb {
            &tables::SILK_NLSF_CB_WB
        } else {
            &tables::SILK_NLSF_CB_NB_MB
        }
    }
}

/// `silk_decoder_control`
#[derive(Clone, Debug, Default)]
pub(crate) struct DecoderControl {
    pub pitch_l: [i32; MAX_NB_SUBFR],
    pub gains_q16: [i32; MAX_NB_SUBFR],
    pub pred_coef_q12: [[i16; MAX_LPC_ORDER]; 2],
    pub ltp_coef_q14: [i16; LTP_ORDER * MAX_NB_SUBFR],
    pub ltp_scale_q14: i32,
}
