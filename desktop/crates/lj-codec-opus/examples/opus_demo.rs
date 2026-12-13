// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The decode-only mode of the reference `opus_demo`, over this crate's decoder, for the
//! conformance test vectors (`run_vectors.sh` calls `opus_demo -d RATE CHANNELS IN.bit OUT`).
//!
//! `opus_demo -d RATE CH [options] IN.bit OUT`
//!   -f32            write f32le from `decode_float` (no soft clip) instead of s16le
//!   -inbandfec      decode with in-band FEC, one packet late, as opus_demo does
//!   -lossevery N    treat every Nth packet (1-based) as lost (deterministic; opus_demo's -loss
//!                   uses rand())
//!   -lossburst N K  lose packets k with k % N < K
//!   -ranges FILE    write one line per packet: decoder final range in hex
//!   -gain Q8        OPUS_SET_GAIN
//! Exits non-zero when a final range differs from the encoder's (where opus_demo checks it).

use std::fs::File;
use std::io::{BufWriter, Read, Write};

use lj_codec_opus::decoder::OpusDecoder;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 || args[1] != "-d" {
        eprintln!("usage: opus_demo -d RATE CHANNELS [options] IN.bit OUT");
        std::process::exit(2);
    }
    let rate: i32 = args[2].parse().expect("rate");
    let channels: usize = args[3].parse().expect("channels");
    let mut f32_out = false;
    let mut fec = false;
    let mut loss_every = 0usize;
    let mut burst = (0usize, 0usize);
    let mut ranges_path = None;
    let mut gain = 0;
    let mut i = 4;
    while i < args.len() - 2 {
        match args[i].as_str() {
            "-f32" => f32_out = true,
            "-inbandfec" => fec = true,
            "-lossevery" => {
                i += 1;
                loss_every = args[i].parse().expect("N");
            }
            "-lossburst" => {
                burst = (
                    args[i + 1].parse().expect("N"),
                    args[i + 2].parse().expect("K"),
                );
                i += 2;
            }
            "-ranges" => {
                i += 1;
                ranges_path = Some(args[i].clone());
            }
            "-gain" => {
                i += 1;
                gain = args[i].parse().expect("gain");
            }
            o => panic!("unknown option {o}"),
        }
        i += 1;
    }
    let mut input = Vec::new();
    File::open(&args[args.len() - 2])
        .expect("input")
        .read_to_end(&mut input)
        .expect("read");
    let mut out = BufWriter::new(File::create(&args[args.len() - 1]).expect("output"));
    let mut ranges = ranges_path.map(|p| BufWriter::new(File::create(p).expect("ranges")));
    let mut dec = OpusDecoder::new(rate, channels).expect("decoder");
    dec.set_gain(gain);
    let max_frame_size = 48000 * 2;
    let mut pcm16 = vec![0i16; max_frame_size * channels];
    let mut pcmf = vec![0f32; max_frame_size * channels];
    let use_fec = fec as usize;
    let mut data: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    let mut enc_range = [0u32; 2];
    let mut toggle = 0usize;
    let mut lost_prev = true;
    let mut count = 0usize;
    let mut pos = 0usize;
    let mut failed = false;
    let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    loop {
        if pos + 8 > input.len() {
            break;
        }
        let len = be32(&input[pos..]) as usize;
        enc_range[toggle] = be32(&input[pos + 4..]);
        pos += 8;
        if len > 1500 || pos + len > input.len() {
            break;
        }
        data[toggle] = input[pos..pos + len].to_vec();
        pos += len;
        let n = count + 1;
        let lost = data[toggle].is_empty()
            || (loss_every > 0 && n.is_multiple_of(loss_every))
            || (burst.0 > 0 && n % burst.0 < burst.1);
        let mut output_samples = if lost {
            dec.last_packet_duration()
        } else {
            max_frame_size as i32
        };
        if count >= use_fec {
            let (pkt, fec_flag): (Option<&[u8]>, bool) = if fec {
                if lost_prev {
                    output_samples = dec.last_packet_duration();
                    (if lost { None } else { Some(&data[toggle]) }, true)
                } else {
                    output_samples = max_frame_size as i32;
                    (Some(&data[1 - toggle]), false)
                }
            } else {
                (if lost { None } else { Some(&data[toggle]) }, false)
            };
            let ret = if f32_out {
                dec.decode_float(pkt, &mut pcmf, output_samples, fec_flag)
            } else {
                dec.decode_i16(pkt, &mut pcm16, output_samples, fec_flag)
            };
            if ret > 0 {
                let k = ret as usize * channels;
                if f32_out {
                    for v in &pcmf[..k] {
                        out.write_all(&v.to_le_bytes()).unwrap();
                    }
                } else {
                    for v in &pcm16[..k] {
                        out.write_all(&v.to_le_bytes()).unwrap();
                    }
                }
            } else {
                eprintln!("error decoding frame: {ret}");
            }
        }
        let dec_range = dec.final_range();
        if let Some(r) = ranges.as_mut() {
            writeln!(r, "{dec_range:08x}").unwrap();
        }
        let er = enc_range[toggle ^ use_fec];
        if er != 0 && !lost && !lost_prev && dec_range != er {
            eprintln!("Error: Range coder state mismatch between encoder and decoder in frame {count}: 0x{er:08x} vs 0x{dec_range:08x}");
            failed = true;
            break;
        }
        lost_prev = lost;
        count += 1;
        toggle = (toggle + use_fec) & 1;
    }
    out.flush().unwrap();
    if failed {
        std::process::exit(1);
    }
}
