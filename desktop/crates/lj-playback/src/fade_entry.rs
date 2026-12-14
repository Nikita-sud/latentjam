// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FadeEntry.kt`. Fade entry (experimental, off by default): when the outgoing track fades
//! out on its own, the next track rises under that fade instead of the two meeting in a
//! fixed-length crossfade. The outgoing track keeps its own level (its fade does the leaving) and
//! the incoming one rises over the whole fade, from where it starts to the outgoing track's last
//! sound.
//!
//! Where the fade starts is the one open choice, so both readings are measured and kept, and
//! [`FadeEntryRule`] picks one at the seam:
//! - [`FadeEntryRule::Knee`]: where the level curve bends into the fade;
//! - [`FadeEntryRule::Visible`]: where it has fallen 3 dB and stays below for good.
//!
//! A track whose end is not a clean fade (a cold end, a dip and a recovery, a fade that comes back)
//! gets no fade entry and its seams keep the usual crossfade.

use crate::kt::{max_f64, min_f64, round_f64_to_i32};
use crate::sound_edges::{SOUND_EDGE_GUARD_MS, SOUND_THRESHOLD_DBFS};

/// The level curve's step.
pub const CURVE_HOP_S: f64 = 0.1;
const CURVE_WINDOW_S: f64 = 0.4;
const BLOCK_MS: i64 = 50;
const TAIL_KEEP_S: i64 = 120;
const MEDIAN_S: f64 = 3.0;
const REF_PERCENTILE: f64 = 90.0;
const REF_EXCLUDE_END_S: f64 = 15.0;
const FIT_WINDOW_S: f64 = 60.0;
const FIT_HOP_S: f64 = 0.5;
const MIN_TAIL_S: f64 = 2.0;
const RECOVERY_DB: f64 = 6.0;
const COME_BACK_DB: f64 = 3.0;
const MIN_FALL_DB: f64 = 9.0;
const PLATEAU_DB: f64 = 1.5;
const NO_RETURN_DB: f64 = 4.0;
const VISIBLE_DB: f64 = 3.0;
const FLOOR_DB: f64 = 6.0;

/// A fade entry reaches at most this far before the outgoing track's last sound.
pub const FADE_ENTRY_MAX_MS: i64 = 20_000;

/// Shorter than this, a fade entry is no different from a crossfade: the seam keeps the crossfade.
pub const FADE_ENTRY_MIN_MS: i64 = 1_000;

/// Which reading of a fade's start a seam uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FadeEntryRule {
    Knee,
    Visible,
}

/// A track's measured ending: `last_sound_ms`, its last sound on the fade-entry scale (mono, 50 ms
/// windows), and how long before it each rule's fade starts; `None` where that rule refused the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FadeEnd {
    pub last_sound_ms: i64,
    pub knee_lead_ms: Option<i64>,
    pub visible_lead_ms: Option<i64>,
}

impl FadeEnd {
    pub fn lead_ms(&self, rule: FadeEntryRule) -> Option<i64> {
        match rule {
            FadeEntryRule::Knee => self.knee_lead_ms,
            FadeEntryRule::Visible => self.visible_lead_ms,
        }
    }

    pub fn is_valid(&self) -> bool {
        let fits = |lead: Option<i64>| lead.is_none_or(|it| (1..=self.last_sound_ms).contains(&it));
        self.last_sound_ms > 0 && fits(self.knee_lead_ms) && fits(self.visible_lead_ms)
    }
}

/// Why a track's end gets no fade entry, or [`FadeRefusal::None`] when it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FadeRefusal {
    None,
    Short,
    Window,
    NoDecline,
    Recovers,
    ComesBack,
    Shallow,
}

/// The fade start of [`fade_start`]: `start_s` on the curve's clock, or a `refusal`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeStart {
    pub start_s: Option<f64>,
    pub refusal: FadeRefusal,
}

fn refused(refusal: FadeRefusal) -> FadeStart {
    FadeStart {
        start_s: None,
        refusal,
    }
}

/// Where a track's ending fade starts, from its level curve: `rms_db`, 0.4 s RMS windows every
/// [`CURVE_HOP_S`] beginning `rms_start_s` (window i is centred at rms_start_s + 0.2 + i·hop), up
/// to the track's last sound `last_s`.
///
/// Steps: a 3 s running median; the last 60 s, every 0.5 s, ended where the curve settles into its
/// final floor; the knee of the better of a dB and an amplitude hinge fit, moved later to the last
/// point still on the plateau before the point of no return; then three guards: no recovery of
/// more than 6 dB after the knee (one refit from the recovery), no return to within 3 dB of the
/// track's usual level once 6 dB below it, and at least 9 dB of fall to the end.
pub fn fade_start(rms_db: &[f32], rms_start_s: f64, last_s: f64, rule: FadeEntryRule) -> FadeStart {
    // The smoothed curve over the last 90 s.
    let all_t: Vec<f64> = (0..rms_db.len())
        .map(|it| rms_start_s + 0.2 + it as f64 * CURVE_HOP_S)
        .collect();
    let keep: Vec<usize> = (0..all_t.len())
        .filter(|&it| all_t[it] >= last_s - 90.0 && all_t[it] <= last_s)
        .collect();
    if keep.len() < 50 {
        return refused(FadeRefusal::Short);
    }
    let tt: Vec<f64> = keep.iter().map(|&k| all_t[k]).collect();
    let x: Vec<f64> = keep.iter().map(|&k| rms_db[k] as f64).collect();
    let half = (round_f64_to_i32(MEDIAN_S / CURVE_HOP_S) / 2) as usize;
    let sm: Vec<f64> = (0..x.len())
        .map(|i| median(&x[i.saturating_sub(half)..x.len().min(i + half + 1)]))
        .collect();

    // The track's usual level: the 90th percentile, leaving out the last 15 s.
    let body: Vec<usize> = (0..tt.len())
        .filter(|&it| tt[it] <= last_s - REF_EXCLUDE_END_S)
        .collect();
    let reference = if body.len() >= 10 {
        percentile(
            &body.iter().map(|&b| sm[b]).collect::<Vec<_>>(),
            REF_PERCENTILE,
        )
    } else {
        percentile(&sm, REF_PERCENTILE)
    };
    // The level the track ends on: the median of its last second.
    let end_level = median(
        &(0..sm.len())
            .filter(|&i| tt[i] >= last_s - 1.0)
            .map(|i| sm[i])
            .collect::<Vec<_>>(),
    );

    // The fitted window: the last 60 s, every 0.5 s.
    let step = round_f64_to_i32(FIT_HOP_S / CURVE_HOP_S) as usize;
    let window: Vec<usize> = (0..tt.len())
        .filter(|&it| tt[it] >= last_s - FIT_WINDOW_S)
        .enumerate()
        .filter(|(j, _)| j % step == 0)
        .map(|(_, i)| i)
        .collect();
    let mut t: Vec<f64> = window.iter().map(|&w| tt[w]).collect();
    let mut c: Vec<f64> = window.iter().map(|&w| sm[w]).collect();
    if t.len() > 6 {
        // A fade into a floor: the fit ends where the curve settles within 6 dB of its end level.
        let last_above = (0..c.len()).rev().find(|&it| c[it] > end_level + FLOOR_DB);
        if let Some(last_above) = last_above {
            if last_above + 2 < t.len() {
                t.truncate(last_above + 2);
                c.truncate(last_above + 2);
            }
        }
    }
    if t.len() < 6 {
        return refused(FadeRefusal::Window);
    }

    let mut k = 0.0;
    for attempt in 0..=1 {
        k = match knee(&t, &c) {
            Some(k) => k,
            None => return refused(FadeRefusal::NoDecline),
        };
        let after: Vec<usize> = (0..t.len()).filter(|&it| t[it] >= k).collect();
        let mut low = f64::INFINITY;
        let mut best_rise = f64::NEG_INFINITY;
        let mut best_at = 0;
        for (j, &i) in after.iter().enumerate() {
            low = min_f64(low, c[i]);
            let rise = c[i] - low;
            if rise > best_rise {
                best_rise = rise;
                best_at = j;
            }
        }
        if best_rise > RECOVERY_DB {
            // A recovery after the knee: the knee sat in a dip. Fit once more from the recovery's peak.
            if attempt == 0 {
                let from = t[after[best_at]];
                let kept: Vec<usize> = (0..t.len()).filter(|&it| t[it] >= from).collect();
                if kept.len() >= 6 {
                    let kept_t: Vec<f64> = kept.iter().map(|&i| t[i]).collect();
                    c = kept.iter().map(|&i| c[i]).collect();
                    t = kept_t;
                    continue;
                }
            }
            return refused(FadeRefusal::Recovers);
        }
        break;
    }
    // Once 6 dB below the usual level after the knee, the curve never comes back to within 3 dB of it.
    let first_low = (0..t.len()).find(|&it| t[it] > k && c[it] <= reference - 6.0);
    if let Some(first_low) = first_low {
        if (first_low..c.len()).any(|it| c[it] >= reference - COME_BACK_DB) {
            return refused(FadeRefusal::ComesBack);
        }
    }
    let at_knee = c[min_by_distance(&t, k)];
    if at_knee - end_level < MIN_FALL_DB {
        return refused(FadeRefusal::Shallow);
    }
    if rule == FadeEntryRule::Visible {
        // The first point after which the curve stays 3 dB below the plateau to the end.
        let plateau = plateau_before(&t, &c, k);
        let mut i = t.len();
        while i > 0 && c[i - 1] < plateau - VISIBLE_DB {
            i -= 1;
        }
        if i < t.len() && t[i] >= k {
            k = t[i];
        }
    }
    FadeStart {
        start_s: Some(k),
        refusal: FadeRefusal::None,
    }
}

/// Kotlin's `indices.minBy { abs(t[it] - k) }`: the first index of the smallest distance.
fn min_by_distance(t: &[f64], k: f64) -> usize {
    let mut best = 0;
    let mut best_distance = (t[0] - k).abs();
    for (i, &ti) in t.iter().enumerate().skip(1) {
        let distance = (ti - k).abs();
        if distance < best_distance {
            best = i;
            best_distance = distance;
        }
    }
    best
}

/// The knee: the better (lower squared error in dB) of a dB and an amplitude hinge, then moved
/// later to the last point within [`PLATEAU_DB`] of the plateau before the point of no return,
/// after which the curve stays more than [`NO_RETURN_DB`] below the plateau to the end. `None` when
/// nothing declines.
fn knee(t: &[f64], c: &[f64]) -> Option<f64> {
    let (kd, sd) = hinge_knee(t, c, false);
    let (ka, sa) = hinge_knee(t, c, true);
    let k = match (kd, ka) {
        (None, None) => return None,
        (Some(kd), None) => kd,
        (Some(kd), Some(_)) if sd <= sa => kd,
        (_, Some(ka)) => ka,
    };
    let plateau = plateau_before(t, c, k);
    let mut no_return: Option<usize> = None;
    for i in (0..t.len()).rev() {
        if c[i] >= plateau - NO_RETURN_DB {
            break;
        }
        no_return = Some(i);
    }
    let Some(no_return) = no_return.filter(|&n| t[n] >= k) else {
        return Some(k);
    };
    let on_plateau: Vec<usize> = (0..t.len())
        .filter(|&it| t[it] >= k && t[it] <= t[no_return] && c[it] >= plateau - PLATEAU_DB)
        .collect();
    if on_plateau.is_empty() {
        Some(k)
    } else {
        // Kotlin's `maxOf { t[it] }`: the first value, then Math.max over the rest.
        let mut best = t[on_plateau[0]];
        for &i in &on_plateau[1..] {
            best = max_f64(best, t[i]);
        }
        Some(best)
    }
}

/// The median level over the 10 s before `k`, or the window's first level when there is none.
fn plateau_before(t: &[f64], c: &[f64], k: f64) -> f64 {
    let pre: Vec<f64> = (0..t.len())
        .filter(|&it| t[it] >= k - 10.0 && t[it] < k)
        .map(|i| c[i])
        .collect();
    if pre.is_empty() {
        c[0]
    } else {
        median(&pre)
    }
}

/// The continuous hinge y ≈ a + s·max(0, t − k) with s < 0 that fits best, over knees at least
/// [`MIN_TAIL_S`] before the window's end; y is the curve in dB or as amplitude. The error is
/// measured in dB either way, so the two fits compare on one scale. Ties keep the earliest knee.
fn hinge_knee(t: &[f64], c: &[f64], amplitude: bool) -> (Option<f64>, f64) {
    let y: Vec<f64> = if amplitude {
        c.iter().map(|&ci| 10.0f64.powf(ci / 20.0)).collect()
    } else {
        c.to_vec()
    };
    let n = t.len();
    let mut best = f64::INFINITY;
    let mut best_k: Option<f64> = None;
    let end = t[n - 1] - MIN_TAIL_S;
    for &k in t {
        if k > end {
            continue;
        }
        // Least squares on [1, z] with z = max(0, t − k).
        let mut sz = 0.0;
        let mut sy = 0.0;
        for i in 0..n {
            sz += max_f64(0.0, t[i] - k);
            sy += y[i];
        }
        let mz = sz / n as f64;
        let my = sy / n as f64;
        let mut szz = 0.0;
        let mut szy = 0.0;
        for i in 0..n {
            let dz = max_f64(0.0, t[i] - k) - mz;
            szz += dz * dz;
            szy += dz * (y[i] - my);
        }
        if szz <= 0.0 {
            continue;
        }
        let slope = szy / szz;
        if slope >= 0.0 {
            continue;
        }
        let intercept = my - slope * mz;
        let mut error = 0.0;
        for i in 0..n {
            let p = intercept + slope * max_f64(0.0, t[i] - k);
            let p_db = if amplitude {
                20.0 * max_f64(p, 1e-4).log10()
            } else {
                p
            };
            let r = c[i] - max_f64(p_db, -80.0);
            error += r * r;
        }
        if error < best - 1e-9 {
            best = error;
            best_k = Some(k);
        }
    }
    (best_k, best)
}

/// Java's `Arrays.sort(double[])` order: -0.0 before 0.0, NaN last.
fn sort_doubles(v: &mut [f64]) {
    v.sort_by(|a, b| match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => a.total_cmp(b),
    });
}

/// numpy's median of `v`: the middle value, or the mean of the two middle ones. Panics on an empty
/// slice, as the Kotlin does (an index out of bounds).
fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    sort_doubles(&mut s);
    let m = s.len() / 2;
    if s.len() % 2 == 1 {
        s[m]
    } else {
        assert!(m > 0, "Index -1 out of bounds for length 0");
        (s[m - 1] + s[m]) / 2.0
    }
}

/// numpy's default (linear) percentile `q` of `v`.
fn percentile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    sort_doubles(&mut s);
    let pos = (s.len() as i32 - 1) as f64 * q / 100.0;
    let lo = pos as i32;
    let hi = (lo + 1).min(s.len() as i32 - 1);
    let (lo_u, hi_u) = (lo as usize, hi as usize);
    s[lo_u] + (s[hi_u] - s[lo_u]) * (pos - lo as f64)
}

/// The seam a fade entry gives, or `None` to keep the usual crossfade: the overlap starts that
/// many ms before the outgoing track's last sound (`outgoing_end_ms`, from the seam anchors), at
/// the rule's fade start, but never more than [`FADE_ENTRY_MAX_MS`] before it, nor more than a
/// third of the incoming track. The outgoing track keeps its own level through it.
pub fn fade_entry_overlap_ms(
    fade: Option<FadeEnd>,
    rule: FadeEntryRule,
    outgoing_end_ms: i64,
    incoming_ms: i64,
) -> Option<i64> {
    let lead = fade.filter(|it| it.is_valid())?.lead_ms(rule)?;
    if outgoing_end_ms <= 0 || incoming_ms <= 0 {
        return None;
    }
    let overlap = lead
        .min(FADE_ENTRY_MAX_MS)
        .min(incoming_ms / 3)
        .min(outgoing_end_ms / 3);
    Some(overlap).filter(|&it| it >= FADE_ENTRY_MIN_MS)
}

/// Collects a track's ending for [`fade_start`] from the PCM the full-track scan already decodes:
/// mono mean squares in 50 ms blocks, the last two minutes kept. [`FadeEndTracker::finish`] finds
/// the last sound (the last 50 ms block above −50 dBFS, its trailing silence trimmed only from 0.3
/// to 30 s, with a 0.1 s guard), then builds the 0.4 s / 0.1 s level curve over the 90 s before it
/// and measures both rules. `add` runs on every frame of every scanned track and does not allocate.
#[derive(Clone, Debug)]
pub struct FadeEndTracker {
    channels: i32,
    block_frames: i64,
    keep_blocks: i32,
    ring: Vec<f64>,
    blocks: i64,
    frames_in_block: i32,
    sum_in_block: f64,
    frames: i64,
    rate: i32,
}

impl FadeEndTracker {
    pub fn new(sample_rate: i32, channels: i32) -> FadeEndTracker {
        let keep_blocks = (TAIL_KEEP_S * 1000 / BLOCK_MS) as i32;
        FadeEndTracker {
            channels,
            block_frames: (sample_rate as i64)
                .wrapping_mul(BLOCK_MS)
                .wrapping_div(1000)
                .max(1),
            keep_blocks,
            ring: vec![0.0; keep_blocks as usize],
            blocks: 0,
            frames_in_block: 0,
            sum_in_block: 0.0,
            frames: 0,
            rate: sample_rate,
        }
    }

    /// `frame_count` frames of `channels` interleaved samples each from the start of `samples`.
    pub fn add(&mut self, samples: &[f32], frame_count: i32) {
        let per_block = self.block_frames as i32;
        let scale = 1.0 / self.channels.wrapping_mul(self.channels) as f64;
        let mut index = 0usize;
        let mut frame = 0i32;
        while frame < frame_count {
            // Up to the end of the current block, then close it.
            let run = (frame_count - frame).min(per_block - self.frames_in_block);
            let mut sum = 0.0;
            if self.channels == 2 {
                for _ in 0..run {
                    let mono = samples[index] as f64 + samples[index + 1] as f64;
                    sum += mono * mono;
                    index += 2;
                }
            } else {
                for _ in 0..run {
                    let mut mono = 0.0;
                    for _ in 0..self.channels {
                        mono += samples[index] as f64;
                        index += 1;
                    }
                    sum += mono * mono;
                }
            }
            self.sum_in_block += sum * scale;
            self.frames_in_block += run;
            frame += run;
            if self.frames_in_block == per_block {
                self.close_block();
            }
        }
        self.frames = self.frames.wrapping_add(frame_count as i64);
    }

    fn close_block(&mut self) {
        let slot = (self.blocks % self.keep_blocks as i64) as usize;
        self.ring[slot] = self.sum_in_block;
        self.blocks += 1;
        self.frames_in_block = 0;
        self.sum_in_block = 0.0;
    }

    fn block(&self, b: i64) -> f64 {
        self.ring[(b % self.keep_blocks as i64) as usize]
    }

    pub fn finish(&self) -> Option<FadeEnd> {
        // The partial block at the end is left out, as the research rule leaves out a partial window.
        if self.blocks == 0 {
            return None;
        }
        let duration_s = self.frames as f64 / self.rate as f64;
        let first = 0i64.max(self.blocks - self.keep_blocks as i64);
        let threshold = 10.0f64.powf(SOUND_THRESHOLD_DBFS / 10.0) * self.block_frames as f64;
        let loud = (first..self.blocks)
            .rev()
            .find(|&b| self.block(b) > threshold)?;
        let end_s = (loud + 1) as f64 * BLOCK_MS as f64 / 1000.0;
        let trail = duration_s - (end_s + SOUND_EDGE_GUARD_MS as f64 / 1000.0);
        let last_s = if (0.3..=30.0).contains(&trail) {
            duration_s - trail
        } else {
            duration_s
        };
        let from_s = max_f64(first as f64 * BLOCK_MS as f64 / 1000.0, last_s - 90.0);
        // 0.4 s windows every 0.1 s from from_s (on the 50 ms block grid) up to last_s.
        let start_block = (round_f64_to_i32(from_s * 1000.0 / BLOCK_MS as f64) as i64).max(first);
        let end_block = self.blocks.min((last_s * 1000.0 / BLOCK_MS as f64) as i64);
        let window_blocks = round_f64_to_i32(CURVE_WINDOW_S * 1000.0 / BLOCK_MS as f64);
        let hop_blocks = round_f64_to_i32(CURVE_HOP_S * 1000.0 / BLOCK_MS as f64);
        let count = if end_block - start_block < window_blocks as i64 {
            0
        } else {
            1 + ((end_block - start_block - window_blocks as i64) / hop_blocks as i64) as i32
        };
        if count <= 0 {
            return Some(FadeEnd {
                last_sound_ms: ms_of(last_s),
                knee_lead_ms: None,
                visible_lead_ms: None,
            });
        }
        let curve: Vec<f32> = (0..count)
            .map(|i| {
                let mut sum = 0.0;
                let b0 = start_block + i as i64 * hop_blocks as i64;
                for b in b0..b0 + window_blocks as i64 {
                    sum += self.block(b);
                }
                let mean = sum / (window_blocks as i64 * self.block_frames) as f64;
                (20.0 * (mean.sqrt() + 1e-12).log10()) as f32
            })
            .collect();
        let curve_start_s = start_block as f64 * BLOCK_MS as f64 / 1000.0;
        let lead = |rule: FadeEntryRule| -> Option<i64> {
            fade_start(&curve, curve_start_s, last_s, rule)
                .start_s
                .map(|it| ms_of(last_s) - ms_of(it))
                .filter(|&it| it > 0)
        };
        Some(FadeEnd {
            last_sound_ms: ms_of(last_s),
            knee_lead_ms: lead(FadeEntryRule::Knee),
            visible_lead_ms: lead(FadeEntryRule::Visible),
        })
    }
}

fn ms_of(seconds: f64) -> i64 {
    round_f64_to_i32(seconds * 1000.0) as i64
}

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod tests;
