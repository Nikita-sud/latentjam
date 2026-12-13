// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from qdtsne (include/qdtsne/gaussian.hpp), Copyright (c) 2021 Aaron Lun, MIT License.

//! The perplexity search: per point, the Gaussian bandwidth whose conditional distribution over
//! its neighbours has the requested perplexity (Newton-Raphson with a bisection fallback), as
//! qdtsne does it in `f32`, with `use_newton_ = true` (the non-R-package default).

use crate::knn::NeighborList;
use crate::math;
use crate::parallel;

/// Replaces every neighbour distance with its conditional probability.
pub fn compute_gaussian_perplexity(neighbors: &mut NeighborList, perplexity: f32, threads: usize) {
    let log_perplexity = math::logf(perplexity);
    let ranges = parallel::ranges(threads, neighbors.len());
    let chunks = parallel::split(neighbors.as_mut_slice(), &ranges, 1);
    parallel::run(&ranges, chunks, |_, chunk: &mut [Vec<(u32, f32)>]| {
        let mut squared = Vec::new();
        let mut quad = Vec::new();
        let mut numerator = Vec::new();
        for current in chunk {
            one_point(
                current,
                log_perplexity,
                &mut squared,
                &mut quad,
                &mut numerator,
            );
        }
    });
}

fn one_point(
    current: &mut [(u32, f32)],
    log_perplexity: f32,
    squared_delta_dist: &mut Vec<f32>,
    quad_delta_dist: &mut Vec<f32>,
    prob_numerator: &mut Vec<f32>,
) {
    let k = current.len();
    if k == 0 {
        return;
    }
    // Slot 0 is never written, so it keeps the 0 it got when the vector first grew; it is read
    // only through back() when K == 1, which then takes the uniform branch (as in the C++).
    squared_delta_dist.resize(k, 0.0);
    quad_delta_dist.resize(k, 0.0);
    let first = current[0].1;
    let first2 = first * first;
    for m in 1..k {
        let dist = current[m].1;
        let raw = dist * dist - first2;
        squared_delta_dist[m] = raw;
        quad_delta_dist[m] = raw * raw;
    }

    let last_squared_delta = squared_delta_dist[k - 1];
    if last_squared_delta == 0.0 {
        let p = (1.0f64 / k as f64) as f32;
        for x in current.iter_mut() {
            x.1 = p;
        }
        return;
    }

    let mut beta = (3.0f64 / last_squared_delta as f64) as f32;
    let max_value = f32::MAX;
    let mut min_beta = 0f32;
    let mut max_beta = max_value;
    let mut sum_p = 0f32;
    prob_numerator.resize(k, 0.0);
    prob_numerator[0] = 1.0;

    for _ in 0..200 {
        for m in 1..k {
            prob_numerator[m] = math::expf(-beta * squared_delta_dist[m]);
        }
        sum_p = 1.0;
        for &p in &prob_numerator[1..k] {
            sum_p += p;
        }
        let mut prod = 0f32;
        for m in 1..k {
            prod += squared_delta_dist[m] * prob_numerator[m];
        }
        let entropy = beta * (prod / sum_p) + math::logf(sum_p);
        let diff = entropy - log_perplexity;
        if diff.abs() < 1e-5f32 {
            break;
        }
        if diff > 0.0 {
            min_beta = beta;
        } else {
            max_beta = beta;
        }

        let mut nr_ok = false;
        let mut prod2 = 0f32;
        for m in 1..k {
            prod2 += quad_delta_dist[m] * prob_numerator[m];
        }
        let d1 = -beta / sum_p * (prod2 - prod * prod / sum_p);
        // `if (d1)`: true for NaN as well.
        if d1 != 0.0 {
            let alt_beta = beta - (diff / d1);
            if alt_beta > min_beta && alt_beta < max_beta {
                beta = alt_beta;
                nr_ok = true;
            }
        }

        if !nr_ok {
            if diff > 0.0 {
                if max_beta == max_value {
                    beta *= 2.0;
                } else {
                    beta += (max_beta - beta) / 2.0;
                }
            } else {
                beta += (min_beta - beta) / 2.0;
            }
        }

        if beta.is_infinite() {
            for m in 1..k {
                prob_numerator[m] = if squared_delta_dist[m] == 0.0 {
                    1.0
                } else {
                    0.0
                };
            }
            sum_p = 0.0;
            for &p in &prob_numerator[..k] {
                sum_p += p;
            }
            break;
        }
    }

    for m in 0..k {
        current[m].1 = prob_numerator[m] / sum_p;
    }
}
