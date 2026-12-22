// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus lj-codec-alac's `tests/make-fixtures.sh` generates (ALAC, AAC and MP2
//! in MP4/M4A/MOV, fragmented files, CAF). Ignored: run with
//! `LJ_ALAC_FIXTURES` set and `-- --ignored`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lj_mp4::{is_not_mp4, GaplessSource, Mp4Demuxer};

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_ALAC_FIXTURES").expect("LJ_ALAC_FIXTURES is not set"))
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn info(p: &Path) -> Option<BTreeMap<String, String>> {
    let mut s = p.as_os_str().to_owned();
    s.push(".info");
    let t = fs::read_to_string(PathBuf::from(s)).ok()?;
    Some(
        t.lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by lj-codec-alac/tests/make-fixtures.sh"]
fn every_file_demuxes() {
    let dir = corpus();
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "m4a" | "mov" | "mp4" | "caf"))
        })
        .collect();
    files.sort();
    let (mut alac, mut other, mut frag) = (0, 0, 0);
    for p in files {
        let n = name(&p);
        let i = info(&p).unwrap();
        if n.ends_with(".caf") {
            match Mp4Demuxer::open(&p) {
                Err(e) => assert!(is_not_mp4(&e), "{n}: {e}"),
                Ok(_) => panic!("{n}: CAF opened as MP4"),
            }
            continue;
        }
        let mut d = Mp4Demuxer::open(&p).unwrap_or_else(|e| panic!("{n}: {e}"));
        let t = d.track().clone();
        let fi = d.file_info().clone();
        if fi.fragmented {
            frag += 1;
        }
        // Every packet lies in the file and reads.
        let mut buf = Vec::new();
        let mut bytes = 0u64;
        for k in 0..d.packet_count() {
            assert!(d.packet_in_file(k), "{n}: packet {k}");
            let pk = d.read_packet(k, &mut buf).unwrap();
            assert_eq!(buf.len(), pk.size as usize);
            bytes += pk.size as u64;
        }
        // Times are contiguous and map back to their packets.
        let mut time = 0;
        for pk in d.packets() {
            assert_eq!(pk.time, time, "{n}");
            if pk.duration > 0 {
                assert_eq!(d.packet_at(pk.time), Some(pk.index), "{n}");
                assert_eq!(
                    d.packet_at(pk.time + pk.duration as u64 - 1),
                    Some(pk.index),
                    "{n}"
                );
            }
            time += pk.duration as u64;
        }
        assert_eq!(d.total_duration(), time);
        assert_eq!(d.packet_at(time), None);
        match i["codec"].as_str() {
            "alac" => {
                assert_eq!(t.entry.codec(), *b"alac", "{n}");
                let cookie = t
                    .entry
                    .alac_cookie()
                    .unwrap_or_else(|| panic!("{n}: no cookie"));
                assert!(cookie.len() >= 24);
                let ch: u32 = i["channels"].parse().unwrap();
                let rate: u32 = i["rate"].parse().unwrap();
                let depth: u8 = i["depth"].parse().unwrap();
                assert_eq!(cookie[9] as u32, ch, "{n}: cookie channels");
                assert_eq!(cookie[5], depth, "{n}: cookie bit depth");
                assert_eq!(
                    u32::from_be_bytes([cookie[20], cookie[21], cookie[22], cookie[23]]),
                    rate
                );
                assert_eq!(t.timescale, rate, "{n}: timescale");
                let frames: u64 = i["frames"].parse().unwrap();
                let skip: u64 = i["skip"].parse().unwrap();
                let g = t.gapless;
                let (st, et) = g.map_or((0, 0), |g| (g.start_trim, g.end_trim));
                assert_eq!(st, skip, "{n}: start trim");
                if n != "cont_video.mov" {
                    assert_eq!(time - st - et, frames, "{n}: duration after trims");
                }
                if n == "gapless_smpb.m4a" {
                    assert_eq!(g.unwrap().source, GaplessSource::ITunSmpb);
                    let s = t.smpb.unwrap();
                    assert_eq!((s.delay, s.padding), (1000, 3000));
                }
                alac += 1;
                eprintln!(
                    "{n}: alac v{} {} packets, {bytes} bytes, {} fragments, edits {:?}",
                    t.entry.version,
                    d.packet_count(),
                    fi.fragments,
                    t.edits
                );
            }
            codec => {
                let packets: usize = i["packets"].parse().unwrap();
                assert_eq!(d.packet_count(), packets, "{n}: packet count");
                assert_eq!(t.entry.codec(), *b"mp4a", "{n}");
                let e = t.entry.esds().unwrap_or_else(|| panic!("{n}: no esds"));
                assert_eq!(e.stream_type, 5, "{n}");
                if codec == "aac" {
                    assert_eq!(e.object_type, 0x40, "{n}");
                    assert_eq!(
                        hex(&e.decoder_specific),
                        i["asc"],
                        "{n}: AudioSpecificConfig"
                    );
                } else {
                    assert!(
                        matches!(e.object_type, 0x69 | 0x6B),
                        "{n}: {:#x}",
                        e.object_type
                    );
                }
                let rate: u32 = i["rate"].parse().unwrap();
                assert_eq!(t.timescale, rate, "{n}");
                eprintln!(
                    "{n}: {codec} oti {:#x} asc {} {} packets, gapless {:?}, edits {:?}",
                    e.object_type,
                    hex(&e.decoder_specific),
                    d.packet_count(),
                    t.gapless,
                    t.edits
                );
                other += 1;
            }
        }
    }
    eprintln!("{alac} ALAC files, {other} other codecs, {frag} fragmented");
    assert!(alac > 100 && other >= 8 && frag >= 4);
}
