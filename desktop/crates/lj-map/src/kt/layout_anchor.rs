// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LayoutAnchor.kt` (`core/smart/.../smart/cluster`): puts a freshly computed layout back into
//! the orientation of the one it replaces. t-SNE is invariant to rotation and reflection, so two
//! runs over almost the same library can come out mirrored; a closed-form 2-D orthogonal
//! Procrustes (rotation from the cross-covariance, reflection chosen by comparing the two scores)
//! undoes that. Rotation and reflection only, no scaling.

/// `LayoutAnchor.align`: an aligned copy of `candidate` (row-major `n x 2`) against `reference`
/// (the previous layout of the same rows in the same order).
pub fn align(candidate: &[f32], reference: &[f32], n: usize) -> Vec<f32> {
    if n < 2 {
        return candidate.to_vec();
    }

    let (cx, cy) = centroid(candidate, n);
    let (rx, ry) = centroid(reference, n);

    let mut sxx = 0.0f32;
    let mut sxy = 0.0f32;
    let mut syx = 0.0f32;
    let mut syy = 0.0f32;
    let mut candidate_norm = 0.0f32;
    for i in 0..n {
        let ax = candidate[i * 2] - cx;
        let ay = candidate[i * 2 + 1] - cy;
        let bx = reference[i * 2] - rx;
        let by = reference[i * 2 + 1] - ry;
        sxx += ax * bx;
        sxy += ax * by;
        syx += ay * bx;
        syy += ay * by;
        candidate_norm += ax * ax + ay * ay;
    }
    if candidate_norm < 1e-12 {
        return candidate.to_vec();
    }

    // Direct rotation: the angle whose cross-covariance trace is maximal.
    let rotation_cos = sxx + syy;
    let rotation_sin = sxy - syx;
    let rotation_scale = (rotation_cos * rotation_cos + rotation_sin * rotation_sin).sqrt();

    // Mirrored rotation: the same construction after flipping the candidate's x axis.
    let mirror_cos = sxx - syy;
    let mirror_sin = sxy + syx;
    let mirror_scale = (mirror_cos * mirror_cos + mirror_sin * mirror_sin).sqrt();

    let mirrored = mirror_scale > rotation_scale;
    let scale = if mirrored {
        mirror_scale
    } else {
        rotation_scale
    };
    if scale < 1e-12 {
        return candidate.to_vec();
    }

    // With x flipped the score is -(cos * mirrorCos + sin * mirrorSin): the opposite direction.
    let c = (if mirrored { -mirror_cos } else { rotation_cos }) / scale;
    let s = (if mirrored { -mirror_sin } else { rotation_sin }) / scale;

    let mut out = vec![0.0f32; n * 2];
    for i in 0..n {
        let ax0 = candidate[i * 2] - cx;
        let ay = candidate[i * 2 + 1] - cy;
        let ax = if mirrored { -ax0 } else { ax0 };
        out[i * 2] = (ax * c - ay * s) + rx;
        out[i * 2 + 1] = (ax * s + ay * c) + ry;
    }
    out
}

fn centroid(rows: &[f32], n: usize) -> (f32, f32) {
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    for i in 0..n {
        x += rows[i * 2];
        y += rows[i * 2 + 1];
    }
    (x / n as f32, y / n as f32)
}

#[cfg(test)]
#[path = "layout_anchor_tests.rs"]
mod tests;
