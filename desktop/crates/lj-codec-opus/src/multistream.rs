// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, src/opus_multistream.c and src/opus_multistream_decoder.c,
// Copyright (c) 2011 Xiph.Org Foundation, Written by Jean-Marc Valin, BSD 3-Clause
// (see COPYING.libopus).

//! The multistream decoder (RFC 7845 section 5.1.1, the `OpusMSDecoder` of libopus): several
//! mono or coupled stereo Opus streams in one packet, routed to output channels by a mapping
//! table (255 = silent channel).

use crate::decoder::OpusDecoder;
use crate::packet::*;

/// `OpusMSDecoder` with float output.
pub struct MultistreamDecoder {
    channels: usize,
    streams: usize,
    coupled: usize,
    mapping: Vec<u8>,
    decoders: Vec<OpusDecoder>,
    fs: i32,
    buf: Vec<f32>,
}

impl MultistreamDecoder {
    /// `opus_multistream_decoder_create`.
    pub fn new(
        fs: i32,
        channels: usize,
        streams: usize,
        coupled: usize,
        mapping: &[u8],
    ) -> Result<Self, i32> {
        if !(1..=255).contains(&channels)
            || coupled > streams
            || streams < 1
            || streams > 255 - coupled
            || mapping.len() < channels
        {
            return Err(OPUS_BAD_ARG);
        }
        let mapping = mapping[..channels].to_vec();
        // validate_layout
        let max_channel = streams + coupled;
        if max_channel > 255
            || mapping
                .iter()
                .any(|&m| m as usize >= max_channel && m != 255)
        {
            return Err(OPUS_BAD_ARG);
        }
        let mut decoders = Vec::with_capacity(streams);
        for s in 0..streams {
            decoders.push(OpusDecoder::new(fs, if s < coupled { 2 } else { 1 })?);
        }
        Ok(MultistreamDecoder {
            channels,
            streams,
            coupled,
            mapping,
            decoders,
            fs,
            buf: Vec::new(),
        })
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// `OPUS_RESET_STATE`
    pub fn reset(&mut self) {
        for d in self.decoders.iter_mut() {
            d.reset();
        }
    }

    /// `OPUS_SET_GAIN` on every stream.
    pub fn set_gain(&mut self, gain: i32) -> i32 {
        for d in self.decoders.iter_mut() {
            let r = d.set_gain(gain);
            if r != OPUS_OK {
                return r;
            }
        }
        OPUS_OK
    }

    /// `OPUS_GET_FINAL_RANGE`: the XOR of every stream's final range.
    pub fn final_range(&self) -> u32 {
        self.decoders.iter().fold(0, |a, d| a ^ d.final_range())
    }

    /// `OPUS_GET_LAST_PACKET_DURATION` (of the first stream).
    pub fn last_packet_duration(&self) -> i32 {
        self.decoders[0].last_packet_duration()
    }

    /// The stream decoders (for per-stream controls).
    pub fn decoders_mut(&mut self) -> &mut [OpusDecoder] {
        &mut self.decoders
    }

    fn packet_validate(&self, mut data: &[u8]) -> i32 {
        let mut samples = 0;
        for s in 0..self.streams {
            if data.is_empty() {
                return OPUS_INVALID_PACKET;
            }
            let p = match parse(data, s != self.streams - 1) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let po = p.packet_offset.min(data.len());
            let tmp = packet_samples(&data[..po], self.fs);
            if s != 0 && samples != tmp {
                return OPUS_INVALID_PACKET;
            }
            samples = tmp;
            data = &data[po..];
        }
        samples
    }

    fn channels_for(&self, s: usize, which: u8) -> impl Iterator<Item = usize> + '_ {
        // which: 0 left, 1 right, 2 mono
        let want = match which {
            0 => s * 2,
            1 => s * 2 + 1,
            _ => s + self.coupled,
        };
        self.mapping
            .iter()
            .enumerate()
            .filter(move |&(_, &m)| m as usize == want)
            .map(|(i, _)| i)
    }

    /// `opus_multistream_decode_native` with float output (`soft_clip` false: `opus_multistream_decode_float`;
    /// true: what `opus_multistream_decode` clips before rounding). `pcm` is interleaved with
    /// `channels()` channels and room for `frame_size` frames. `data` = `None` or empty conceals.
    pub fn decode_float(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [f32],
        frame_size: i32,
        decode_fec: bool,
        soft_clip: bool,
    ) -> i32 {
        if frame_size <= 0 {
            return OPUS_BAD_ARG;
        }
        let mut frame_size = frame_size.min(self.fs / 25 * 3);
        let nch = self.channels;
        if pcm.len() < frame_size as usize * nch {
            return OPUS_BAD_ARG;
        }
        let mut buf = std::mem::take(&mut self.buf);
        buf.resize(2 * frame_size as usize, 0.0);
        let data = data.unwrap_or(&[]);
        let do_plc = data.is_empty();
        if !do_plc && data.len() < 2 * self.streams - 1 {
            self.buf = buf;
            return OPUS_INVALID_PACKET;
        }
        if !do_plc {
            let ret = self.packet_validate(data);
            if ret < 0 {
                self.buf = buf;
                return ret;
            } else if ret > frame_size {
                self.buf = buf;
                return OPUS_BUFFER_TOO_SMALL;
            }
        }
        let mut rest = data;
        for s in 0..self.streams {
            if !do_plc && rest.is_empty() {
                self.buf = buf;
                return OPUS_INTERNAL_ERROR;
            }
            let mut packet_offset = 0usize;
            let ret = self.decoders[s].decode_native(
                if do_plc { None } else { Some(rest) },
                &mut buf,
                frame_size,
                decode_fec,
                s != self.streams - 1,
                Some(&mut packet_offset),
                soft_clip,
            );
            rest = &rest[packet_offset.min(rest.len())..];
            if ret <= 0 {
                self.buf = buf;
                return ret;
            }
            frame_size = ret;
            let n = frame_size as usize;
            if nch == 2 && s == 0 && self.coupled > 0 && self.mapping[..2] == [0, 1] {
                // Plain stereo is in place already; streams after the first are not heard.
                pcm[..2 * n].copy_from_slice(&buf[..2 * n]);
            } else if s < self.coupled {
                for which in 0..2u8 {
                    let chans: Vec<usize> = self.channels_for(s, which).collect();
                    for chan in chans {
                        for i in 0..n {
                            pcm[i * nch + chan] = buf[i * 2 + which as usize];
                        }
                    }
                }
            } else {
                let chans: Vec<usize> = self.channels_for(s, 2).collect();
                for chan in chans {
                    for i in 0..n {
                        pcm[i * nch + chan] = buf[i];
                    }
                }
            }
        }
        for c in 0..nch {
            if self.mapping[c] == 255 {
                for i in 0..frame_size as usize {
                    pcm[i * nch + c] = 0.0;
                }
            }
        }
        self.buf = buf;
        frame_size
    }

    /// `opus_multistream_decode` of the float build: soft clip, then 16-bit rounding.
    pub fn decode_i16(
        &mut self,
        data: Option<&[u8]>,
        pcm: &mut [i16],
        frame_size: i32,
        decode_fec: bool,
    ) -> i32 {
        let mut out = vec![0.0f32; frame_size.max(0) as usize * self.channels];
        let ret = self.decode_float(data, &mut out, frame_size, decode_fec, true);
        if ret > 0 {
            for (o, &v) in pcm.iter_mut().zip(&out[..ret as usize * self.channels]) {
                *o = float2int16(v);
            }
        }
        ret
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_checks() {
        assert!(MultistreamDecoder::new(48000, 2, 1, 1, &[0, 1]).is_ok());
        assert!(MultistreamDecoder::new(48000, 2, 1, 1, &[0, 2]).is_err());
        assert!(MultistreamDecoder::new(48000, 3, 2, 1, &[0, 255, 2]).is_ok());
        assert!(MultistreamDecoder::new(48000, 0, 1, 0, &[]).is_err());
    }

    #[test]
    fn two_channels_of_the_first_of_two_coupled_streams_are_its_own() {
        // A CELT frame of 20 ms in stereo: any bytes decode.
        let packet = |seed: u8| -> Vec<u8> {
            let body = (0..60u8).map(|i| i.wrapping_mul(37) ^ seed);
            std::iter::once(0xFC).chain(body).collect()
        };
        let (first, second) = (packet(5), packet(99));
        // All but the last stream's packets say how long they are.
        let mut both = vec![first[0], 60];
        both.extend(&first[1..]);
        both.extend(&second);
        let mut two = MultistreamDecoder::new(48000, 2, 2, 2, &[0, 1]).unwrap();
        let mut one = OpusDecoder::new(48000, 2).unwrap();
        let (mut got, mut want) = (vec![0.0f32; 1920], vec![0.0f32; 1920]);
        for _ in 0..3 {
            assert_eq!(
                two.decode_float(Some(&both), &mut got, 960, false, false),
                960
            );
            assert_eq!(one.decode_float(Some(&first), &mut want, 960, false), 960);
            assert!(want.iter().any(|&v| v != 0.0));
            assert_eq!(got, want);
        }
    }

    #[test]
    fn garbage_never_panics() {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            s.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        let mut d = MultistreamDecoder::new(48000, 6, 4, 2, &[0, 4, 1, 2, 3, 5]).unwrap();
        let mut pcm = vec![0.0f32; 5760 * 6];
        for _ in 0..2000 {
            let len = (next() % 1200) as usize;
            let pkt: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let n = d.decode_float(Some(&pkt), &mut pcm, 5760, false, false);
            if n > 0 {
                assert!(pcm[..n as usize * 6].iter().all(|v| v.is_finite()));
            }
        }
    }
}
