// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `lj_smart::kt::fdlibm::log` against `StrictMath.log` of a JDK 21 (HotSpot, arm64), whose
//! `Math.log` gave the same double as `StrictMath.log` for every positive finite float there.
//! tests/data/kt/strictmath_log.txt: input and output bits for 16 landmarks and ~2,000 random
//! doubles (wide exponents, [0, 4), within 1e-5 of 1, widened floats).

use lj_smart::kt::fdlibm::log;

#[test]
fn log_matches_strictmath_bits() {
    let path = format!(
        "{}/tests/data/kt/strictmath_log.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut checked = 0;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (x, want) = line.split_once(' ').expect("pair");
        let x = f64::from_bits(u64::from_str_radix(x, 16).expect("hex"));
        let want = u64::from_str_radix(want, 16).expect("hex");
        assert_eq!(log(x).to_bits(), want, "log({x:e})");
        checked += 1;
    }
    assert!(checked > 2000, "{checked} samples");
}

#[test]
fn log_follows_the_java_special_cases() {
    assert_eq!(log(0.0), f64::NEG_INFINITY);
    assert_eq!(log(-0.0), f64::NEG_INFINITY);
    assert!(log(-1.0).is_nan());
    assert!(log(f64::NAN).is_nan());
    assert_eq!(log(f64::INFINITY), f64::INFINITY);
    assert!(log(f64::NEG_INFINITY).is_nan());
    assert_eq!(log(1.0).to_bits(), 0.0f64.to_bits());
}

/// The JDK's hash over every positive finite float (FNV-1a-style over the doubles' bits of
/// `StrictMath.log`), computed by the oracle program; minutes in a debug build, so ignored.
#[test]
#[ignore = "exhaustive: every positive float, run in release by hand"]
fn log_matches_strictmath_on_every_float() {
    let mut hash: u64 = 1469598103934665603;
    for bits in 0u32..0x7f80_0000 {
        let d = f64::from(f32::from_bits(bits));
        hash = (hash ^ log(d).to_bits()).wrapping_mul(1099511628211);
    }
    assert_eq!(format!("{hash:016x}"), "0c3c695d89ccde27");
}
