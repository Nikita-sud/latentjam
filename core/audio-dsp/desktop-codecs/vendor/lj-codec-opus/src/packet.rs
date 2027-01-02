// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, src/opus.c and the packet helpers of src/opus_decoder.c,
// Copyright (c) 2010-2011 Xiph.Org Foundation, Skype Limited, Written by Jean-Marc Valin and
// Koen Vos, BSD 3-Clause (see COPYING.libopus).

//! Opus packet parsing (RFC 6716 section 3): the TOC byte, code 0-3 framing, padding and
//! self-delimited framing, plus the float soft clipper.

/// Error codes of the reference API.
pub const OPUS_OK: i32 = 0;
pub const OPUS_BAD_ARG: i32 = -1;
pub const OPUS_BUFFER_TOO_SMALL: i32 = -2;
pub const OPUS_INTERNAL_ERROR: i32 = -3;
pub const OPUS_INVALID_PACKET: i32 = -4;
pub const OPUS_UNIMPLEMENTED: i32 = -5;

pub const OPUS_BANDWIDTH_NARROWBAND: i32 = 1101;
pub const OPUS_BANDWIDTH_MEDIUMBAND: i32 = 1102;
pub const OPUS_BANDWIDTH_WIDEBAND: i32 = 1103;
pub const OPUS_BANDWIDTH_SUPERWIDEBAND: i32 = 1104;
pub const OPUS_BANDWIDTH_FULLBAND: i32 = 1105;

pub const MODE_SILK_ONLY: i32 = 1000;
pub const MODE_HYBRID: i32 = 1001;
pub const MODE_CELT_ONLY: i32 = 1002;

/// `opus_packet_get_mode`
pub fn packet_mode(toc: u8) -> i32 {
    if toc & 0x80 != 0 {
        MODE_CELT_ONLY
    } else if toc & 0x60 == 0x60 {
        MODE_HYBRID
    } else {
        MODE_SILK_ONLY
    }
}

/// `opus_packet_get_bandwidth`
pub fn packet_bandwidth(toc: u8) -> i32 {
    if toc & 0x80 != 0 {
        let bw = OPUS_BANDWIDTH_MEDIUMBAND + ((toc >> 5) & 0x3) as i32;
        if bw == OPUS_BANDWIDTH_MEDIUMBAND {
            OPUS_BANDWIDTH_NARROWBAND
        } else {
            bw
        }
    } else if toc & 0x60 == 0x60 {
        if toc & 0x10 != 0 {
            OPUS_BANDWIDTH_FULLBAND
        } else {
            OPUS_BANDWIDTH_SUPERWIDEBAND
        }
    } else {
        OPUS_BANDWIDTH_NARROWBAND + ((toc >> 5) & 0x3) as i32
    }
}

/// `opus_packet_get_nb_channels`
pub fn packet_channels(toc: u8) -> usize {
    if toc & 0x4 != 0 {
        2
    } else {
        1
    }
}

/// `opus_packet_get_samples_per_frame`
pub fn samples_per_frame(toc: u8, fs: i32) -> i32 {
    if toc & 0x80 != 0 {
        let a = ((toc >> 3) & 0x3) as i32;
        (fs << a) / 400
    } else if toc & 0x60 == 0x60 {
        if toc & 0x08 != 0 {
            fs / 50
        } else {
            fs / 100
        }
    } else {
        let a = ((toc >> 3) & 0x3) as i32;
        if a == 3 {
            fs * 60 / 1000
        } else {
            (fs << a) / 100
        }
    }
}

/// `opus_packet_get_nb_frames`
pub fn packet_frames(packet: &[u8]) -> i32 {
    if packet.is_empty() {
        return OPUS_BAD_ARG;
    }
    match packet[0] & 0x3 {
        0 => 1,
        1 | 2 => 2,
        _ => {
            if packet.len() < 2 {
                OPUS_INVALID_PACKET
            } else {
                (packet[1] & 0x3F) as i32
            }
        }
    }
}

/// `opus_packet_get_nb_samples`: samples per channel at `fs`, or a negative error.
pub fn packet_samples(packet: &[u8], fs: i32) -> i32 {
    let count = packet_frames(packet);
    if count < 0 {
        return count;
    }
    let samples = count * samples_per_frame(packet[0], fs);
    if samples * 25 > fs * 3 {
        OPUS_INVALID_PACKET
    } else {
        samples
    }
}

/// `parse_size`: bytes used and the size (-1 when the data runs out).
fn parse_size(data: &[u8]) -> (i32, i32) {
    if data.is_empty() {
        (-1, -1)
    } else if data[0] < 252 {
        (1, data[0] as i32)
    } else if data.len() < 2 {
        (-1, -1)
    } else {
        (2, 4 * data[1] as i32 + data[0] as i32)
    }
}

/// The `len` bytes at `pos` that `parse_size` may look at (the C passes the remaining length,
/// which excludes padding at the end of the packet).
fn window(packet: &[u8], pos: usize, len: i32) -> &[u8] {
    let end = pos.saturating_add(len.max(0) as usize).min(packet.len());
    packet.get(pos..end).unwrap_or(&[])
}

/// The result of [`parse`]: frame sizes and offsets inside the packet.
#[derive(Debug, Clone, Copy)]
pub struct Parsed {
    pub toc: u8,
    pub count: usize,
    pub sizes: [i16; 48],
    /// Offset of each frame's data in the packet.
    pub offsets: [usize; 48],
    /// Offset of the first frame (`payload_offset`).
    pub payload_offset: usize,
    /// Bytes of this packet including padding (`packet_offset`), for self-delimited packets.
    pub packet_offset: usize,
}

/// `opus_packet_parse_impl`. Returns the parsed packet or a negative error.
pub fn parse(packet: &[u8], self_delimited: bool) -> Result<Parsed, i32> {
    let mut p = Parsed {
        toc: 0,
        count: 0,
        sizes: [0; 48],
        offsets: [0; 48],
        payload_offset: 0,
        packet_offset: 0,
    };
    if packet.is_empty() {
        return Err(OPUS_INVALID_PACKET);
    }
    let size = &mut p.sizes;
    let framesize = samples_per_frame(packet[0], 48000);
    let mut cbr = false;
    let toc = packet[0];
    let mut pos = 1usize;
    let mut len = packet.len() as i32 - 1;
    let mut last_size = len;
    let mut pad = 0i32;
    let count: usize;
    match toc & 0x3 {
        0 => count = 1,
        1 => {
            count = 2;
            cbr = true;
            if !self_delimited {
                if len & 0x1 != 0 {
                    return Err(OPUS_INVALID_PACKET);
                }
                last_size = len / 2;
                size[0] = last_size as i16;
            }
        }
        2 => {
            count = 2;
            let (bytes, s) = parse_size(window(packet, pos, len));
            size[0] = s as i16;
            len -= bytes;
            if s < 0 || s > len {
                return Err(OPUS_INVALID_PACKET);
            }
            pos += bytes as usize;
            last_size = len - s;
        }
        _ => {
            if len < 1 {
                return Err(OPUS_INVALID_PACKET);
            }
            let ch = packet[pos];
            pos += 1;
            count = (ch & 0x3F) as usize;
            if count == 0 || framesize * count as i32 > 5760 {
                return Err(OPUS_INVALID_PACKET);
            }
            len -= 1;
            if ch & 0x40 != 0 {
                loop {
                    if len <= 0 {
                        return Err(OPUS_INVALID_PACKET);
                    }
                    let pb = packet[pos] as i32;
                    pos += 1;
                    len -= 1;
                    let tmp = if pb == 255 { 254 } else { pb };
                    len -= tmp;
                    pad += tmp;
                    if pb != 255 {
                        break;
                    }
                }
            }
            if len < 0 {
                return Err(OPUS_INVALID_PACKET);
            }
            cbr = ch & 0x80 == 0;
            if !cbr {
                last_size = len;
                for sz in size.iter_mut().take(count - 1) {
                    let (bytes, s) = parse_size(window(packet, pos, len));
                    *sz = s as i16;
                    len -= bytes;
                    if s < 0 || s > len {
                        return Err(OPUS_INVALID_PACKET);
                    }
                    pos += bytes as usize;
                    last_size -= bytes + s;
                }
                if last_size < 0 {
                    return Err(OPUS_INVALID_PACKET);
                }
            } else if !self_delimited {
                last_size = len / count as i32;
                if last_size * count as i32 != len {
                    return Err(OPUS_INVALID_PACKET);
                }
                for s in size.iter_mut().take(count - 1) {
                    *s = last_size as i16;
                }
            }
        }
    }
    if self_delimited {
        let (bytes, s) = parse_size(window(packet, pos, len));
        size[count - 1] = s as i16;
        len -= bytes;
        if s < 0 || s > len {
            return Err(OPUS_INVALID_PACKET);
        }
        pos += bytes as usize;
        if cbr {
            if s * count as i32 > len {
                return Err(OPUS_INVALID_PACKET);
            }
            let last = size[count - 1];
            size[..count - 1].fill(last);
        } else if bytes + s > last_size {
            return Err(OPUS_INVALID_PACKET);
        }
    } else {
        if last_size > 1275 {
            return Err(OPUS_INVALID_PACKET);
        }
        size[count - 1] = last_size as i16;
    }
    p.payload_offset = pos;
    for i in 0..count {
        p.offsets[i] = pos;
        pos += p.sizes[i] as usize;
    }
    p.packet_offset = (pad as usize).wrapping_add(pos);
    p.toc = toc;
    p.count = count;
    Ok(p)
}

/// `opus_pcm_soft_clip`: keeps `x` (interleaved, `n` frames of `c` channels) within [-1, 1]
/// with a smooth non-linearity carried across calls in `declip_mem`.
// Indexed like the C (several positions of one channel are read per step).
#[allow(clippy::needless_range_loop)]
pub fn soft_clip(xs: &mut [f32], n: usize, c: usize, declip_mem: &mut [f32]) {
    if c < 1 || n < 1 {
        return;
    }
    for v in xs[..n * c].iter_mut() {
        let m = if 2.0f32 < *v { 2.0 } else { *v };
        *v = if -2.0f32 > m { -2.0 } else { m };
    }
    for ch in 0..c {
        let x = |i: usize| i * c + ch;
        let mut a = declip_mem[ch];
        for i in 0..n {
            let v = xs[x(i)];
            if v * a >= 0.0 {
                break;
            }
            xs[x(i)] = v + a * v * v;
        }
        let mut curr = 0usize;
        let x0 = xs[x(0)];
        loop {
            let mut i = curr;
            while i < n {
                let v = xs[x(i)];
                if v > 1.0 || v < -1.0 {
                    break;
                }
                i += 1;
            }
            if i == n {
                a = 0.0;
                break;
            }
            let mut peak_pos = i;
            let mut start = i;
            let mut end = i;
            let mut maxval = xs[x(i)].abs();
            while start > 0 && xs[x(i)] * xs[x(start - 1)] >= 0.0 {
                start -= 1;
            }
            while end < n && xs[x(i)] * xs[x(end)] >= 0.0 {
                if xs[x(end)].abs() > maxval {
                    maxval = xs[x(end)].abs();
                    peak_pos = end;
                }
                end += 1;
            }
            let special = start == 0 && xs[x(i)] * xs[x(0)] >= 0.0;
            a = (maxval - 1.0) / (maxval * maxval);
            a += a * 2.4e-7f32;
            if xs[x(i)] > 0.0 {
                a = -a;
            }
            for j in start..end {
                let v = xs[x(j)];
                xs[x(j)] = v + a * v * v;
            }
            if special && peak_pos >= 2 {
                let mut offset = x0 - xs[x(0)];
                let delta = offset / peak_pos as f32;
                for j in curr..peak_pos {
                    offset -= delta;
                    let v = xs[x(j)] + offset;
                    let m = if 1.0f32 < v { 1.0 } else { v };
                    xs[x(j)] = if -1.0f32 > m { -1.0 } else { m };
                }
            }
            curr = end;
            if curr == n {
                break;
            }
        }
        declip_mem[ch] = a;
    }
}

/// `FLOAT2INT16` with `lrintf` (round half to even, the default rounding mode).
#[inline]
pub fn float2int16(x: f32) -> i16 {
    let mut x = x * 32768.0;
    x = if x > -32768.0 { x } else { -32768.0 };
    x = if x < 32767.0 { x } else { 32767.0 };
    x.round_ties_even() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code0_one_frame() {
        let p = parse(&[0x80, 1, 2, 3], false).unwrap();
        assert_eq!(p.count, 1);
        assert_eq!(p.sizes[0], 3);
        assert_eq!(p.offsets[0], 1);
    }

    #[test]
    fn code1_needs_even_length() {
        assert!(parse(&[0x81, 1, 2, 3], false).is_err());
        let p = parse(&[0x81, 1, 2, 3, 4], false).unwrap();
        assert_eq!((p.count, p.sizes[0], p.sizes[1]), (2, 2, 2));
    }

    #[test]
    fn code2_sizes() {
        let p = parse(&[0x82, 1, 9, 8, 7], false).unwrap();
        assert_eq!((p.count, p.sizes[0], p.sizes[1]), (2, 1, 2));
        assert_eq!(p.offsets[1], 3);
    }

    #[test]
    fn code3_padding_and_vbr() {
        // 2 VBR frames, padding flag, 3 bytes of padding.
        let pkt = [0x83, 0xC2, 3, 1, 5, 6, 7, 0, 0, 0];
        let p = parse(&pkt, false).unwrap();
        assert_eq!(p.count, 2);
        assert_eq!(p.sizes[0], 1);
        assert_eq!(p.sizes[1], 2);
        assert_eq!(p.packet_offset, pkt.len());
    }

    #[test]
    fn code3_rejects_over_120ms() {
        // 20 ms CELT frames x 7 = 140 ms.
        assert!(parse(&[0x98 | 3, 7, 0, 0, 0, 0, 0, 0, 0], false).is_err());
    }

    #[test]
    fn soft_clip_bounds() {
        let mut x: Vec<f32> = (0..480).map(|i| 3.0 * (i as f32 * 0.05).sin()).collect();
        let mut mem = [0.0f32; 1];
        soft_clip(&mut x, 480, 1, &mut mem);
        assert!(x.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn rounding_matches_lrintf() {
        assert_eq!(float2int16(0.5 / 32768.0), 0);
        assert_eq!(float2int16(1.5 / 32768.0), 2);
        assert_eq!(float2int16(2.0), 32767);
        assert_eq!(float2int16(-2.0), -32768);
    }
}
