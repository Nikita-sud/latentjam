// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, src/opus_decoder.c, Copyright (c) 2010 Xiph.Org Foundation,
// Skype Limited, Written by Jean-Marc Valin and Koen Vos, BSD 3-Clause (see COPYING.libopus).

//! The Opus decoder (RFC 6716 section 4): SILK, CELT and hybrid frames, mode transitions,
//! redundant CELT frames, packet loss concealment and in-band FEC, as `opus_decoder.c` does them
//! in the float build.

use crate::celt::mathops::celt_exp2;
use crate::celt::CeltDecoder;
use crate::packet::*;
use crate::range::RangeDecoder;
use crate::silk::{DecControl, SilkDecoder};

/// Room the SILK decoder may use past its output at the internal rate (two channels of one
/// 20 ms frame at 16 kHz plus two samples each); the reference's buffer is large enough for this
/// in every case it reaches, and extra room changes nothing.
const SILK_SLACK: usize = 2 * (320 + 2);

/// One Opus stream of one or two channels (`OpusDecoder`).
pub struct OpusDecoder {
    channels: usize,
    fs: i32,
    dec_control: DecControl,
    decode_gain: i32,
    stream_channels: usize,
    bandwidth: i32,
    mode: i32,
    prev_mode: i32,
    frame_size: i32,
    prev_redundancy: bool,
    last_packet_duration: i32,
    softclip_mem: [f32; 2],
    range_final: u32,
    silk: SilkDecoder,
    celt: CeltDecoder,
}

impl OpusDecoder {
    /// `opus_decoder_create`: `fs` is 48000, 24000, 16000, 12000 or 8000; 1 or 2 channels.
    pub fn new(fs: i32, channels: usize) -> Result<Self, i32> {
        if !matches!(fs, 48000 | 24000 | 16000 | 12000 | 8000) || !(1..=2).contains(&channels) {
            return Err(OPUS_BAD_ARG);
        }
        let celt = CeltDecoder::new(fs, channels).map_err(|_| OPUS_INTERNAL_ERROR)?;
        let dec_control = DecControl {
            api_sample_rate: fs,
            n_channels_api: channels as i32,
            ..DecControl::default()
        };
        Ok(OpusDecoder {
            channels,
            fs,
            dec_control,
            decode_gain: 0,
            stream_channels: channels,
            bandwidth: 0,
            mode: 0,
            prev_mode: 0,
            frame_size: fs / 400,
            prev_redundancy: false,
            last_packet_duration: 0,
            softclip_mem: [0.0; 2],
            range_final: 0,
            silk: SilkDecoder::new(),
            celt,
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn sample_rate(&self) -> i32 {
        self.fs
    }

    /// `OPUS_RESET_STATE`
    pub fn reset(&mut self) {
        self.stream_channels = self.channels;
        self.bandwidth = 0;
        self.mode = 0;
        self.prev_mode = 0;
        self.frame_size = self.fs / 400;
        self.prev_redundancy = false;
        self.last_packet_duration = 0;
        self.softclip_mem = [0.0; 2];
        self.range_final = 0;
        self.celt.reset();
        self.silk.init();
    }

    /// `OPUS_GET_FINAL_RANGE`
    pub fn final_range(&self) -> u32 {
        self.range_final
    }

    /// `OPUS_GET_BANDWIDTH`
    pub fn bandwidth(&self) -> i32 {
        self.bandwidth
    }

    /// `OPUS_GET_LAST_PACKET_DURATION`
    pub fn last_packet_duration(&self) -> i32 {
        self.last_packet_duration
    }

    /// `OPUS_GET_PITCH`
    pub fn pitch(&self) -> i32 {
        if self.prev_mode == MODE_CELT_ONLY {
            self.celt.pitch()
        } else {
            self.dec_control.prev_pitch_lag
        }
    }

    /// `OPUS_SET_GAIN`: output gain in Q8 dB (-32768..=32767).
    pub fn set_gain(&mut self, gain: i32) -> i32 {
        if !(-32768..=32767).contains(&gain) {
            return OPUS_BAD_ARG;
        }
        self.decode_gain = gain;
        OPUS_OK
    }

    pub fn gain(&self) -> i32 {
        self.decode_gain
    }

    /// `OPUS_SET_PHASE_INVERSION_DISABLED`
    pub fn set_phase_inversion_disabled(&mut self, v: bool) {
        self.celt.set_phase_inversion_disabled(v);
    }

    /// `smooth_fade` where `out` is the same buffer as `in1` (or `in2`): reads both inputs
    /// before writing, sample by sample, exactly as the in-place C call does.
    fn smooth_fade_inplace(
        pcm: &mut [f32],
        other: &[f32],
        pcm_is_in1: bool,
        overlap: usize,
        channels: usize,
        window: &[f32],
        fs: i32,
    ) {
        let inc = (48000 / fs) as usize;
        for c in 0..channels {
            for i in 0..overlap {
                let w = window[i * inc] * window[i * inc];
                let k = i * channels + c;
                let (a, b) = if pcm_is_in1 {
                    (pcm[k], other[k])
                } else {
                    (other[k], pcm[k])
                };
                pcm[k] = w * b + (1.0 - w) * a;
            }
        }
    }

    /// `opus_decode_frame`: one frame (`data` = `None` or at most one byte: conceal).
    fn decode_frame(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [f32],
        mut frame_size: i32,
        decode_fec: bool,
    ) -> i32 {
        let f20 = self.fs / 50;
        let f10 = f20 >> 1;
        let f5 = f10 >> 1;
        let f2_5 = f5 >> 1;
        let ch = self.channels;
        if frame_size < f2_5 {
            return OPUS_BUFFER_TOO_SMALL;
        }
        frame_size = frame_size.min(self.fs / 25 * 3);
        let mut data = data;
        // A missing packet has length 0 in the reference: both cases conceal, and never more
        // than the last packet's frame size per call.
        if data.is_none_or(|d| d.len() <= 1) {
            data = None;
            frame_size = frame_size.min(self.frame_size);
        }
        let mut len = data.map_or(0, |d| d.len() as i32);
        let mut audiosize;
        let mode;
        let bandwidth;
        if data.is_some() {
            audiosize = self.frame_size;
            mode = self.mode;
            bandwidth = self.bandwidth;
        } else {
            audiosize = frame_size;
            mode = self.prev_mode;
            bandwidth = 0;
            if mode == 0 {
                for v in pcm[..audiosize as usize * ch].iter_mut() {
                    *v = 0.0;
                }
                return audiosize;
            }
            if audiosize > f20 {
                let mut off = 0usize;
                loop {
                    let ret = self.decode_frame(None, &mut pcm[off..], audiosize.min(f20), false);
                    if ret < 0 {
                        return ret;
                    }
                    off += ret as usize * ch;
                    audiosize -= ret;
                    if audiosize <= 0 {
                        break;
                    }
                }
                return frame_size;
            } else if audiosize < f20 {
                if audiosize > f10 {
                    audiosize = f10;
                } else if mode != MODE_SILK_ONLY && audiosize > f5 && audiosize < f10 {
                    audiosize = f5;
                }
            }
        }
        let buf: &[u8] = data.unwrap_or(&[]);
        let mut dec = RangeDecoder::new(buf);

        let mut transition = data.is_some()
            && self.prev_mode > 0
            && ((mode == MODE_CELT_ONLY
                && self.prev_mode != MODE_CELT_ONLY
                && !self.prev_redundancy)
                || (mode != MODE_CELT_ONLY && self.prev_mode == MODE_CELT_ONLY));
        let mut pcm_transition: Vec<f32> = Vec::new();
        if transition && mode == MODE_CELT_ONLY {
            pcm_transition = vec![0.0; (f5 as usize) * ch];
            self.decode_frame(None, &mut pcm_transition, f5.min(audiosize), false);
        }
        if audiosize > frame_size {
            return OPUS_BAD_ARG;
        }
        frame_size = audiosize;

        let mut pcm_silk: Vec<i16> = Vec::new();
        if mode != MODE_CELT_ONLY {
            pcm_silk = vec![0; f10.max(frame_size) as usize * ch + SILK_SLACK];
            if self.prev_mode == MODE_CELT_ONLY {
                self.silk.init();
            }
            self.dec_control.payload_size_ms = 10.max(1000 * audiosize / self.fs);
            if data.is_some() {
                self.dec_control.n_channels_internal = self.stream_channels as i32;
                if mode == MODE_SILK_ONLY {
                    self.dec_control.internal_sample_rate = match bandwidth {
                        OPUS_BANDWIDTH_NARROWBAND => 8000,
                        OPUS_BANDWIDTH_MEDIUMBAND => 12000,
                        _ => 16000,
                    };
                } else {
                    self.dec_control.internal_sample_rate = 16000;
                }
            }
            let lost_flag = if data.is_none() {
                1
            } else if decode_fec {
                2
            } else {
                0
            };
            let mut decoded = 0i32;
            let mut off = 0usize;
            loop {
                let first_frame = decoded == 0;
                let mut silk_frame_size = 0i32;
                let ret = self.silk.decode(
                    &mut self.dec_control,
                    lost_flag,
                    first_frame,
                    &mut dec,
                    &mut pcm_silk[off..],
                    &mut silk_frame_size,
                );
                if ret != 0 {
                    if lost_flag != 0 {
                        silk_frame_size = frame_size;
                        let end = (off + frame_size as usize * ch).min(pcm_silk.len());
                        for v in pcm_silk[off..end].iter_mut() {
                            *v = 0;
                        }
                    } else {
                        return OPUS_INTERNAL_ERROR;
                    }
                }
                if silk_frame_size <= 0 {
                    // Cannot happen with a working SILK decoder; never loop forever.
                    return OPUS_INTERNAL_ERROR;
                }
                off += silk_frame_size as usize * ch;
                decoded += silk_frame_size;
                if decoded >= frame_size {
                    break;
                }
                if off + frame_size as usize * ch > pcm_silk.len() {
                    pcm_silk.resize(off + frame_size as usize * ch + SILK_SLACK, 0);
                }
            }
        }

        let mut start_band = 0;
        let mut redundancy = false;
        let mut redundancy_bytes = 0i32;
        let mut celt_to_silk = false;
        if !decode_fec
            && mode != MODE_CELT_ONLY
            && data.is_some()
            && dec.tell() + 17 + 20 * (self.mode == MODE_HYBRID) as i32 <= 8 * len
        {
            redundancy = if mode == MODE_HYBRID {
                dec.bit_logp(12)
            } else {
                true
            };
            if redundancy {
                celt_to_silk = dec.bit_logp(1);
                redundancy_bytes = if mode == MODE_HYBRID {
                    dec.uint(256) as i32 + 2
                } else {
                    len - ((dec.tell() + 7) >> 3)
                };
                len -= redundancy_bytes;
                if len * 8 < dec.tell() {
                    len = 0;
                    redundancy_bytes = 0;
                    redundancy = false;
                }
                dec.storage = dec.storage.wrapping_sub(redundancy_bytes as u32);
            }
        }
        if mode != MODE_CELT_ONLY {
            start_band = 17;
        }
        if redundancy {
            transition = false;
        }
        if transition && mode != MODE_CELT_ONLY {
            pcm_transition = vec![0.0; (f5 as usize) * ch];
            self.decode_frame(None, &mut pcm_transition, f5.min(audiosize), false);
        }
        if bandwidth != 0 {
            let endband = match bandwidth {
                OPUS_BANDWIDTH_NARROWBAND => 13,
                OPUS_BANDWIDTH_MEDIUMBAND | OPUS_BANDWIDTH_WIDEBAND => 17,
                OPUS_BANDWIDTH_SUPERWIDEBAND => 19,
                _ => 21,
            };
            self.celt.set_end_band(endband);
        }
        self.celt.set_stream_channels(self.stream_channels);

        let len_u = len.max(0) as usize;
        let redundant_data: &[u8] = if redundancy {
            let a = len_u.min(buf.len());
            let b = (len_u + redundancy_bytes.max(0) as usize).min(buf.len());
            &buf[a..b]
        } else {
            &[]
        };
        let mut redundant_audio: Vec<f32> = Vec::new();
        let mut redundant_rng = 0u32;
        if redundancy {
            redundant_audio = vec![0.0; f5 as usize * ch];
        }
        if redundancy && celt_to_silk {
            self.celt.set_start_band(0);
            self.celt.decode_with_ec(
                Some(redundant_data),
                &mut redundant_audio,
                f5 as usize,
                None,
                false,
            );
            redundant_rng = self.celt.final_range();
        }
        self.celt.set_start_band(start_band);

        let mut celt_ret = 0;
        if mode != MODE_SILK_ONLY {
            let celt_frame_size = f20.min(frame_size);
            if mode != self.prev_mode && self.prev_mode > 0 && !self.prev_redundancy {
                self.celt.reset();
            }
            let celt_data = if decode_fec {
                None
            } else {
                data.map(|d| &d[..len_u.min(d.len())])
            };
            celt_ret = self.celt.decode_with_ec(
                celt_data,
                pcm,
                celt_frame_size as usize,
                Some(&mut dec),
                false,
            );
        } else {
            for v in pcm[..frame_size as usize * ch].iter_mut() {
                *v = 0.0;
            }
            if self.prev_mode == MODE_HYBRID
                && !(redundancy && celt_to_silk && self.prev_redundancy)
            {
                self.celt.set_start_band(0);
                let silence = [0xFFu8, 0xFF];
                self.celt
                    .decode_with_ec(Some(&silence), pcm, f2_5 as usize, None, false);
            }
        }

        if mode != MODE_CELT_ONLY {
            let scale = 1.0f32 / 32768.0;
            for i in 0..frame_size as usize * ch {
                pcm[i] += scale * pcm_silk[i] as f32;
            }
        }

        let window = self.celt.window();
        let n25 = f2_5 as usize;
        if redundancy && !celt_to_silk {
            self.celt.reset();
            self.celt.set_start_band(0);
            self.celt.decode_with_ec(
                Some(redundant_data),
                &mut redundant_audio,
                f5 as usize,
                None,
                false,
            );
            redundant_rng = self.celt.final_range();
            let o = ch * (frame_size as usize - n25);
            Self::smooth_fade_inplace(
                &mut pcm[o..],
                &redundant_audio[ch * n25..],
                true,
                n25,
                ch,
                window,
                self.fs,
            );
        }
        if redundancy && celt_to_silk {
            for c in 0..ch {
                for i in 0..n25 {
                    pcm[ch * i + c] = redundant_audio[ch * i + c];
                }
            }
            Self::smooth_fade_inplace(
                &mut pcm[ch * n25..],
                &redundant_audio[ch * n25..],
                false,
                n25,
                ch,
                window,
                self.fs,
            );
        }
        if transition {
            if audiosize >= f5 {
                pcm[..ch * n25].copy_from_slice(&pcm_transition[..ch * n25]);
                Self::smooth_fade_inplace(
                    &mut pcm[ch * n25..],
                    &pcm_transition[ch * n25..],
                    false,
                    n25,
                    ch,
                    window,
                    self.fs,
                );
            } else {
                Self::smooth_fade_inplace(pcm, &pcm_transition, false, n25, ch, window, self.fs);
            }
        }
        if self.decode_gain != 0 {
            // The reference's literal, kept as written (QCONST16(6.48814081e-4f, 25) in float).
            #[allow(clippy::excessive_precision)]
            let gain = celt_exp2(6.48814081e-4f32 * self.decode_gain as f32);
            for v in pcm[..frame_size as usize * ch].iter_mut() {
                *v *= gain;
            }
        }
        self.range_final = if len <= 1 { 0 } else { dec.rng ^ redundant_rng };
        self.prev_mode = mode;
        self.prev_redundancy = redundancy && !celt_to_silk;
        if celt_ret < 0 {
            celt_ret
        } else {
            audiosize
        }
    }

    /// `opus_decode_native`. `data` = `None` (or empty) conceals `frame_size` samples.
    /// Returns samples per channel decoded or a negative `OPUS_*` error. With `self_delimited`
    /// the packet's length is returned in `packet_offset` (multistream).
    // The reference's signature (`opus_decode_native`), kept for the one-to-one mapping.
    #[allow(clippy::too_many_arguments)]
    pub fn decode_native(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [f32],
        frame_size: i32,
        decode_fec: bool,
        self_delimited: bool,
        packet_offset: Option<&mut usize>,
        soft_clip: bool,
    ) -> i32 {
        let ch = self.channels;
        if frame_size <= 0 || pcm.len() < frame_size as usize * ch {
            return OPUS_BAD_ARG;
        }
        let data = data.filter(|d| !d.is_empty());
        if (decode_fec || data.is_none()) && frame_size % (self.fs / 400) != 0 {
            return OPUS_BAD_ARG;
        }
        let Some(data) = data else {
            let mut pcm_count = 0i32;
            loop {
                let ret = self.decode_frame(
                    None,
                    &mut pcm[pcm_count as usize * ch..],
                    frame_size - pcm_count,
                    false,
                );
                if ret < 0 {
                    return ret;
                }
                pcm_count += ret;
                if pcm_count >= frame_size {
                    break;
                }
            }
            self.last_packet_duration = pcm_count;
            return pcm_count;
        };
        let toc = data[0];
        let packet_mode = packet_mode(toc);
        let packet_bandwidth = packet_bandwidth(toc);
        let packet_frame_size = samples_per_frame(toc, self.fs);
        let packet_stream_channels = packet_channels(toc);
        let parsed = match parse(data, self_delimited) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if let Some(po) = packet_offset {
            *po = parsed.packet_offset;
        }
        let frame = |i: usize| -> &[u8] {
            let a = parsed.offsets[i].min(data.len());
            let b = (parsed.offsets[i] + parsed.sizes[i].max(0) as usize).min(data.len());
            &data[a..b]
        };
        if decode_fec {
            if frame_size < packet_frame_size
                || packet_mode == MODE_CELT_ONLY
                || self.mode == MODE_CELT_ONLY
            {
                return self.decode_native(None, pcm, frame_size, false, false, None, soft_clip);
            }
            let duration_copy = self.last_packet_duration;
            if frame_size - packet_frame_size != 0 {
                let ret = self.decode_native(
                    None,
                    pcm,
                    frame_size - packet_frame_size,
                    false,
                    false,
                    None,
                    soft_clip,
                );
                if ret < 0 {
                    self.last_packet_duration = duration_copy;
                    return ret;
                }
            }
            self.mode = packet_mode;
            self.bandwidth = packet_bandwidth;
            self.frame_size = packet_frame_size;
            self.stream_channels = packet_stream_channels;
            let off = ch * (frame_size - packet_frame_size) as usize;
            let ret = self.decode_frame(Some(frame(0)), &mut pcm[off..], packet_frame_size, true);
            if ret < 0 {
                return ret;
            }
            self.last_packet_duration = frame_size;
            return frame_size;
        }
        if parsed.count as i32 * packet_frame_size > frame_size {
            return OPUS_BUFFER_TOO_SMALL;
        }
        self.mode = packet_mode;
        self.bandwidth = packet_bandwidth;
        self.frame_size = packet_frame_size;
        self.stream_channels = packet_stream_channels;
        let mut nb_samples = 0i32;
        for i in 0..parsed.count {
            let ret = self.decode_frame(
                Some(frame(i)),
                &mut pcm[nb_samples as usize * ch..],
                frame_size - nb_samples,
                false,
            );
            if ret < 0 {
                return ret;
            }
            nb_samples += ret;
        }
        self.last_packet_duration = nb_samples;
        if soft_clip {
            soft_clip_impl(pcm, nb_samples as usize, ch, &mut self.softclip_mem);
        } else {
            self.softclip_mem = [0.0; 2];
        }
        nb_samples
    }

    /// `opus_decode_float`: unclipped float output. `frame_size` is the room in `pcm` per
    /// channel. Returns samples per channel or a negative error.
    pub fn decode_float(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [f32],
        frame_size: i32,
        decode_fec: bool,
    ) -> i32 {
        if frame_size <= 0 {
            return OPUS_BAD_ARG;
        }
        self.decode_native(data, pcm, frame_size, decode_fec, false, None, false)
    }

    /// `opus_decode` of the float build: soft-clipped and rounded to 16 bits (what `opus_demo`
    /// writes).
    pub fn decode_i16(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [i16],
        mut frame_size: i32,
        decode_fec: bool,
    ) -> i32 {
        if frame_size <= 0 {
            return OPUS_BAD_ARG;
        }
        if let Some(d) = data.filter(|d| !d.is_empty()) {
            if !decode_fec {
                let n = packet_samples(d, self.fs);
                if n > 0 {
                    frame_size = frame_size.min(n);
                } else {
                    return OPUS_INVALID_PACKET;
                }
            }
        }
        let mut out = vec![0.0f32; frame_size as usize * self.channels];
        let ret = self.decode_native(data, &mut out, frame_size, decode_fec, false, None, true);
        if ret > 0 {
            for (o, &v) in pcm.iter_mut().zip(&out[..ret as usize * self.channels]) {
                *o = float2int16(v);
            }
        }
        ret
    }
}

fn soft_clip_impl(pcm: &mut [f32], n: usize, c: usize, mem: &mut [f32; 2]) {
    soft_clip(pcm, n, c, &mut mem[..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
    }

    #[test]
    fn rejects_bad_setup() {
        assert!(OpusDecoder::new(44100, 2).is_err());
        assert!(OpusDecoder::new(48000, 3).is_err());
        let mut d = OpusDecoder::new(48000, 1).unwrap();
        assert_eq!(d.set_gain(40000), OPUS_BAD_ARG);
        let mut pcm = vec![0.0; 960];
        // Concealment needs whole 2.5 ms units.
        assert_eq!(d.decode_float(None, &mut pcm, 100, false), OPUS_BAD_ARG);
        // Nothing decoded yet: concealment is silence.
        assert_eq!(d.decode_float(None, &mut pcm, 960, false), 960);
        assert!(pcm.iter().all(|&v| v == 0.0));
    }

    /// Random packets (every TOC: SILK, hybrid, CELT, mono/stereo, code 0-3) mixed with losses
    /// and FEC requests, at every rate: no panic, finite output, sane sample counts.
    #[test]
    fn garbage_packets_never_panic() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for &rate in &[48000, 24000, 16000, 12000, 8000] {
            for ch in 1..=2usize {
                let mut d = OpusDecoder::new(rate, ch).unwrap();
                let mut pcm = vec![0.0f32; 5760 * 2];
                for i in 0..1500 {
                    let len = (rng.next() % 400) as usize;
                    let mut pkt: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                    if i % 7 == 0 && !pkt.is_empty() {
                        // Keep code 0 now and then so whole frames reach the codecs.
                        pkt[0] &= !3;
                    }
                    let fec = rng.next().is_multiple_of(5);
                    let lost = rng.next().is_multiple_of(9);
                    let fs = if lost || fec {
                        d.last_packet_duration().max(rate / 400)
                    } else {
                        5760 * rate / 48000
                    };
                    let data = if lost { None } else { Some(&pkt[..]) };
                    let n = d.decode_float(data, &mut pcm, fs, fec);
                    if n > 0 {
                        assert!(n <= rate * 120 / 1000);
                        assert!(pcm[..n as usize * ch].iter().all(|v| v.is_finite()));
                    }
                    if i % 300 == 299 {
                        d.reset();
                    }
                }
            }
        }
    }
}
