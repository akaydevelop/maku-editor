//! Mod: 8-DOF Planar Tracker (hybrid 4-point RANSAC normalized DLT + Pyramidal
//! Inverse-Compositional Lucas–Kanade with Huber IRLS) and `planar_tracker` effect renderer.
//!
//! Pure Rust + Rayon, zero external linear-algebra crates, `unsafe_code = "forbid"` & `wasm32`
//! compliant. Supports:
//! - Search region defined by union of `Add` masks minus `Subtract` occluder holdout masks.
//! - 5 motion models: `Position`, `PositionRotation`, `PositionScaleRotation`, `Affine` (6-DOF),
//!   and `Perspective` (8-DOF projective homography).
//! - Output modes: `Track Only`, `Corner Pin Insert`, `Stabilize`, and `Unwarp / Flatten`.

use filmcraft_geom::{Homography, Vec2};
use filmcraft_project::{EffectInstance, TrackMethod};
use rayon::prelude::*;

use crate::effects::FxCtx;
use crate::image::Image;
use crate::mask::{FlatMask, coverage};
use crate::track::{Gray, MAX_FEATURES, Prepared, fit_robust, klt_track_pair};

const RANSAC_ITERS: usize = 120;
const RANSAC_THRESH: f64 = 1.5;

/// Deterministic xorshift PRNG for reproducible RANSAC sampling.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Pure-Rust Gaussian elimination with partial pivoting for an `N×N` system `A x = b`.
fn solve_linear<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for col in 0..N {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (row, r_vals) in a.iter().enumerate().skip(col + 1) {
            let v = r_vals[col].abs();
            if v > best {
                best = v;
                pivot = row;
            }
        }
        if best < 1e-12 || !best.is_finite() {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        for row in (col + 1)..N {
            let factor = a[row][col] / diag;
            a[row][col] = 0.0;
            for k in (col + 1)..N {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..N).rev() {
        let mut sum = b[row];
        for k in (row + 1)..N {
            sum -= a[row][k] * x[k];
        }
        x[row] = sum / a[row][row];
        if !x[row].is_finite() {
            return None;
        }
    }
    Some(x)
}

/// Hartley isotropic point normalization: shifts centroid to origin and scales mean distance to √2.
fn normalize_points(pts: &[Vec2]) -> Option<(Homography, Vec<Vec2>)> {
    if pts.is_empty() {
        return None;
    }
    let inv_n = 1.0 / pts.len() as f64;
    let c = pts.iter().fold(Vec2::ZERO, |a, p| a + *p) * inv_n;
    let mean_d = pts.iter().map(|p| (*p - c).length()).sum::<f64>() * inv_n;
    if mean_d < 1e-9 || !mean_d.is_finite() {
        return None;
    }
    let s = std::f64::consts::SQRT_2 / mean_d;
    let norm = Homography([s, 0.0, -s * c.x, 0.0, s, -s * c.y, 0.0, 0.0, 1.0]);
    let out = pts.iter().map(|p| Vec2::new((p.x - c.x) * s, (p.y - c.y) * s)).collect();
    Some((norm, out))
}

/// Least-squares 6-DOF affine fit (`src` → `dst`) via normal equations (3×3 per axis).
pub fn fit_affine_ls(src: &[Vec2], dst: &[Vec2]) -> Option<Homography> {
    if src.len() < 3 || src.len() != dst.len() {
        return None;
    }
    let mut ata = [[0.0; 3]; 3];
    let mut atbx = [0.0; 3];
    let mut atby = [0.0; 3];
    for (s, d) in src.iter().zip(dst) {
        let row = [s.x, s.y, 1.0];
        for i in 0..3 {
            atbx[i] += row[i] * d.x;
            atby[i] += row[i] * d.y;
            for j in 0..3 {
                ata[i][j] += row[i] * row[j];
            }
        }
    }
    let px = solve_linear(ata, atbx)?;
    let py = solve_linear(ata, atby)?;
    Some(Homography([px[0], px[1], px[2], py[0], py[1], py[2], 0.0, 0.0, 1.0]))
}

/// Normalized Direct Linear Transform (Hartley 1997) for 8-DOF homography (`src` → `dst`),
/// setting `h[8] = 1` in normalized coordinates and solving the 8×8 normal equations.
pub fn fit_homography_dlt(src: &[Vec2], dst: &[Vec2]) -> Option<Homography> {
    if src.len() < 4 || src.len() != dst.len() {
        return None;
    }
    let (ts, ns) = normalize_points(src)?;
    let (td, nd) = normalize_points(dst)?;
    let mut ata = [[0.0; 8]; 8];
    let mut atb = [0.0; 8];
    for (s, d) in ns.iter().zip(&nd) {
        let (x, y, u, v) = (s.x, s.y, d.x, d.y);
        let r1 = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y];
        let r2 = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y];
        for (row, rhs) in [(r1, u), (r2, v)] {
            for i in 0..8 {
                atb[i] += row[i] * rhs;
                for j in 0..8 {
                    ata[i][j] += row[i] * row[j];
                }
            }
        }
    }
    let h = solve_linear(ata, atb)?;
    let hn = Homography([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0]);
    let td_inv = td.inverse()?;
    Some(td_inv.then_apply(&hn).then_apply(&ts))
}

/// RANSAC + refit for 6-DOF Affine or 8-DOF Perspective homography.
pub fn fit_homography_robust(method: TrackMethod, src: &[Vec2], dst: &[Vec2]) -> Option<(Homography, usize)> {
    let n = src.len();
    let k = match method {
        TrackMethod::Perspective => 4,
        TrackMethod::Affine => 3,
        _ => {
            let (aff, inl) = fit_robust(method, src, dst)?;
            return Some((Homography::from_affine(&aff), inl));
        }
    };
    if n < k {
        return None;
    }
    let fit_fn = |s: &[Vec2], d: &[Vec2]| -> Option<Homography> {
        if method == TrackMethod::Perspective { fit_homography_dlt(s, d) } else { fit_affine_ls(s, d) }
    };
    let inliers_of = |h: &Homography| -> Vec<usize> {
        (0..n).filter(|&i| h.apply(src[i]).is_some_and(|p| (p - dst[i]).length() < RANSAC_THRESH)).collect()
    };

    let mut rng = Rng(0xA076_1D64_78BD_642F ^ (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut best: Vec<usize> = Vec::new();
    let mut sample_s = Vec::with_capacity(k);
    let mut sample_d = Vec::with_capacity(k);
    let mut picked = Vec::with_capacity(k);

    let early_stop = ((n * 85) / 100).max(k + 4).min(n);
    for _ in 0..RANSAC_ITERS {
        picked.clear();
        let mut tries = 0;
        while picked.len() < k && tries < 32 {
            tries += 1;
            let idx = rng.below(n);
            if !picked.contains(&idx) {
                picked.push(idx);
            }
        }
        if picked.len() < k {
            continue;
        }
        sample_s.clear();
        sample_d.clear();
        for &idx in &picked {
            sample_s.push(src[idx]);
            sample_d.push(dst[idx]);
        }
        let Some(h) = fit_fn(&sample_s, &sample_d) else { continue };
        let inl = inliers_of(&h);
        if inl.len() > best.len() {
            best = inl;
            if best.len() >= early_stop {
                break;
            }
        }
    }
    if best.len() < k {
        return None;
    }
    for _ in 0..2 {
        let (s, d): (Vec<Vec2>, Vec<Vec2>) = best.iter().map(|&i| (src[i], dst[i])).unzip();
        let Some(h) = fit_fn(&s, &d) else { break };
        let inl = inliers_of(&h);
        if inl.len() < best.len() {
            break;
        }
        best = inl;
    }
    let (s, d): (Vec<Vec2>, Vec<Vec2>) = best.iter().map(|&i| (src[i], dst[i])).unzip();
    fit_fn(&s, &d).map(|h| (h, best.len()))
}

/// Shi–Tomasi corners inside a coverage bitmap (`cov[y*w + x] > 0.5`), respecting holdout masks.
fn features_in_mask(g: &Gray, cov: &[f32], max: usize, min_dist: f32) -> Vec<[f32; 2]> {
    let (w, h) = (g.w, g.h);
    if w < 18 || h < 18 || cov.len() != w * h {
        return Vec::new();
    }
    let mut ix = vec![0.0f32; w * h];
    let mut iy = vec![0.0f32; w * h];
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            ix[y * w + x] = (g.px[y * w + x + 1] - g.px[y * w + x - 1]) * 0.5;
            iy[y * w + x] = (g.px[(y + 1) * w + x] - g.px[(y - 1) * w + x]) * 0.5;
        }
    }
    let mut score = vec![0.0f32; w * h];
    let rad = 3i32;
    let margin = 8usize;
    score.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if y < margin || y + margin >= h {
            return;
        }
        for (x, out) in row.iter_mut().enumerate() {
            if x < margin || x + margin >= w || cov[y * w + x] < 0.5 {
                continue;
            }
            let (mut sxx, mut sxy, mut syy) = (0.0f32, 0.0f32, 0.0f32);
            for dy in -rad..=rad {
                let yy = (y as i32 + dy) as usize;
                for dx in -rad..=rad {
                    let xx = (x as i32 + dx) as usize;
                    let gx = ix[yy * w + xx];
                    let gy = iy[yy * w + xx];
                    sxx += gx * gx;
                    sxy += gx * gy;
                    syy += gy * gy;
                }
            }
            let tr = sxx + syy;
            let diff = sxx - syy;
            let disc = (diff * diff + 4.0 * sxy * sxy).sqrt();
            *out = 0.5 * (tr - disc);
        }
    });

    let peak = score.iter().copied().fold(0.0f32, f32::max);
    if peak < 1e-6 {
        return Vec::new();
    }
    let thresh = peak * 0.01;
    let mut cand: Vec<(f32, usize, usize)> = Vec::new();
    for y in margin..(h - margin) {
        for x in margin..(w - margin) {
            let s = score[y * w + x];
            if s < thresh {
                continue;
            }
            let mut is_max = true;
            'nms: for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if (dx != 0 || dy != 0) && score[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize] > s {
                        is_max = false;
                        break 'nms;
                    }
                }
            }
            if is_max {
                cand.push((s, x, y));
            }
        }
    }
    cand.sort_by(|a, b| b.0.total_cmp(&a.0));
    let d2 = min_dist * min_dist;
    let mut picked: Vec<[f32; 2]> = Vec::with_capacity(max);
    for (_, x, y) in cand {
        let p = [x as f32, y as f32];
        if picked.iter().all(|q| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) >= d2) {
            picked.push(p);
            if picked.len() >= max {
                break;
            }
        }
    }
    picked
}

/// Pyramidal Inverse-Compositional Lucas–Kanade refinement (Baker & Matthews 2004) with Huber
/// IRLS for sub-pixel planar lock and automatic occluder rejection on low-texture surfaces.
fn refine_ic_lk(a: &Prepared, b: &Prepared, cov_base: &[f32], init: Homography, method: TrackMethod) -> Homography {
    let dof = match method {
        TrackMethod::Perspective => 8usize,
        TrackMethod::Affine => 6usize,
        _ => return init,
    };
    let n_levels = a.levels.len().min(b.levels.len());
    if n_levels == 0 || cov_base.len() != a.levels[0].w * a.levels[0].h {
        return init;
    }

    // Subsample active mask pixels into compact template points (at most ~1600 pixels for speed).
    let base_w = a.levels[0].w;
    let base_h = a.levels[0].h;
    let active_count = cov_base.iter().filter(|&&v| v > 0.5).count();
    if active_count < 36 {
        return init;
    }
    let stride = (((active_count as f64) / 900.0).sqrt().ceil() as usize).max(1);

    let mut cur = init;
    let huber_delta = 0.06f64;

    // Coarse-to-fine refinement from level min(2, n_levels-1) down to 0.
    let top_lvl = n_levels.min(3) - 1;
    for lvl in (0..=top_lvl).rev() {
        let scale = 1.0 / (1usize << lvl) as f64;
        let ga = &a.levels[lvl];
        let gb = &b.levels[lvl];
        let (lw, lh) = (ga.w, ga.h);
        if lw < 12 || lh < 12 {
            continue;
        }
        // Scale homography to pyramid level `lvl`: H_lvl = S * H * S^-1.
        let s_mat = Homography([scale, 0.0, 0.0, 0.0, scale, 0.0, 0.0, 0.0, 1.0]);
        let s_inv = Homography([1.0 / scale, 0.0, 0.0, 0.0, 1.0 / scale, 0.0, 0.0, 0.0, 1.0]);
        let mut h_lvl = s_mat.then_apply(&cur).then_apply(&s_inv);

        // Collect template pixels & steepest-descent vectors centered at template centroid.
        let mut samples: Vec<(f64, f64, f64, f64, f64)> = Vec::with_capacity(1600);
        let step_l = (stride >> lvl).max(1);
        for y in (2..(lh - 2)).step_by(step_l) {
            let by = ((y << lvl) + (1 << lvl) / 2).min(base_h - 1);
            for x in (2..(lw - 2)).step_by(step_l) {
                let bx = ((x << lvl) + (1 << lvl) / 2).min(base_w - 1);
                if cov_base[by * base_w + bx] < 0.5 {
                    continue;
                }
                let t_val = ga.px[y * lw + x] as f64;
                let gx = (ga.px[y * lw + x + 1] - ga.px[y * lw + x - 1]) as f64 * 0.5;
                let gy = (ga.px[(y + 1) * lw + x] - ga.px[(y - 1) * lw + x]) as f64 * 0.5;
                if gx * gx + gy * gy < 1e-6 {
                    continue;
                }
                samples.push((x as f64, y as f64, t_val, gx, gy));
            }
        }
        if samples.len() < 24 {
            continue;
        }
        let inv_n = 1.0 / samples.len() as f64;
        let cx = samples.iter().map(|s| s.0).sum::<f64>() * inv_n;
        let cy = samples.iter().map(|s| s.1).sum::<f64>() * inv_n;
        let norm_r = samples.iter().map(|s| (s.0 - cx).hypot(s.1 - cy)).sum::<f64>() * inv_n;
        let inv_r = if norm_r > 1.0 { 1.0 / norm_r } else { 1.0 };

        // Express warp around normalized template coordinates: W(u) = H_lvl * T_c^-1 * u.
        let to_norm = Homography([inv_r, 0.0, -cx * inv_r, 0.0, inv_r, -cy * inv_r, 0.0, 0.0, 1.0]);
        let from_norm = Homography([norm_r, 0.0, cx, 0.0, norm_r, cy, 0.0, 0.0, 1.0]);
        let mut h_norm = h_lvl.then_apply(&from_norm);

        let mut lambda = 1e-3f64;
        let iters = if lvl == 0 { 6 } else { 5 };
        for _ in 0..iters {
            let mut hess = [[0.0; 8]; 8];
            let mut rhs = [0.0; 8];
            let mut valid = 0usize;
            for &(x, y, t_val, gx, gy) in &samples {
                let nx = (x - cx) * inv_r;
                let ny = (y - cy) * inv_r;
                let Some(warped) = h_norm.apply(Vec2::new(nx, ny)) else { continue };
                if warped.x < 1.0 || warped.y < 1.0 || warped.x >= (lw - 2) as f64 || warped.y >= (lh - 2) as f64 {
                    continue;
                }
                let err = gb.sample(warped.x as f32, warped.y as f32) as f64 - t_val;
                let abs_e = err.abs();
                let w = if abs_e <= huber_delta { 1.0 } else { huber_delta / abs_e };
                // Gradient wrt normalized coordinates (dI/dnx = gx * norm_r, dI/dny = gy * norm_r).
                let jx = gx * norm_r;
                let jy = gy * norm_r;
                // Steepest descent row for SL(3) / projective increment at identity:
                // dp = [p0, p1, p2, p3, p4, p5, p6, p7]:
                // dx = p0*nx + p1*ny + p2 - p6*nx^2 - p7*nx*ny
                // dy = p3*nx + p4*ny + p5 - p6*nx*ny - p7*ny^2
                let sd = [
                    jx * nx,
                    jx * ny,
                    jx,
                    jy * nx,
                    jy * ny,
                    jy,
                    -(jx * nx * nx + jy * nx * ny),
                    -(jx * nx * ny + jy * ny * ny),
                ];
                for i in 0..dof {
                    rhs[i] += w * sd[i] * err;
                    for j in 0..dof {
                        hess[i][j] += w * sd[i] * sd[j];
                    }
                }
                valid += 1;
            }
            if valid < 20 {
                break;
            }
            for i in 0..8 {
                if i < dof {
                    hess[i][i] += lambda * hess[i][i].abs().max(1.0);
                } else {
                    hess[i][i] = 1.0;
                    rhs[i] = 0.0;
                }
            }
            let Some(dp) = solve_linear(hess, rhs) else {
                lambda *= 10.0;
                continue;
            };
            // Inverse compositional update: H_norm <- H_norm * (I + dW)^-1
            let dw = Homography([
                1.0 + dp[0],
                dp[1],
                dp[2],
                dp[3],
                1.0 + dp[4],
                dp[5],
                if dof == 8 { dp[6] } else { 0.0 },
                if dof == 8 { dp[7] } else { 0.0 },
                1.0,
            ]);
            let Some(dw_inv) = dw.inverse() else { break };
            h_norm = h_norm.then_apply(&dw_inv);
            let step_norm: f64 = dp[..dof].iter().map(|v| v * v).sum::<f64>().sqrt();
            if step_norm < 5e-4 {
                break;
            }
        }
        h_lvl = h_norm.then_apply(&to_norm);
        cur = s_inv.then_apply(&h_lvl).then_apply(&s_mat);
    }
    if cur.is_finite() { cur } else { init }
}

/// Output of one planar tracking frame-to-frame step.
#[derive(Clone, Debug)]
pub struct PlanarStep {
    /// Maps frame A pixels to frame B pixels.
    pub homography: Homography,
    pub features: usize,
    pub tracked: usize,
    pub inliers: usize,
}

/// Sanity guard for single-frame homographies so an ill-conditioned 8-DOF fit on a tiny search
/// mask (e.g. a small eye region) can never blow up distant frame corners off-screen.
fn homography_is_sane(h: &Homography, w: f64, h_px: f64) -> bool {
    if !h.is_finite() || h.0[8].abs() < 1e-6 {
        return false;
    }
    let scale = 1.0 / h.0[8];
    let m = h.0.map(|v| v * scale);
    let corners = [Vec2::new(0.0, 0.0), Vec2::new(w, 0.0), Vec2::new(w, h_px), Vec2::new(0.0, h_px)];
    let max_shift = w.max(h_px) * 0.28;
    let mut dst = [Vec2::ZERO; 4];
    for (i, c) in corners.iter().enumerate() {
        let wp = m[6] * c.x + m[7] * c.y + 1.0;
        if !(0.60..=1.65).contains(&wp) {
            return false;
        }
        let q = Vec2::new((m[0] * c.x + m[1] * c.y + m[2]) / wp, (m[3] * c.x + m[4] * c.y + m[5]) / wp);
        if !q.x.is_finite() || !q.y.is_finite() || (q - *c).length() > max_shift {
            return false;
        }
        dst[i] = q;
    }
    // Preserve positive orientation (non-self-intersecting convex frame warp)
    let cross = |a: Vec2, b: Vec2, c: Vec2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    for i in 0..4 {
        if cross(dst[i], dst[(i + 1) % 4], dst[(i + 2) % 4]) <= 0.0 {
            return false;
        }
    }
    if let Some(j) = h.jacobian_at(Vec2::new(w * 0.5, h_px * 0.5)) {
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        if !(0.65..=1.55).contains(&det) {
            return false;
        }
    } else {
        return false;
    }
    true
}

/// Track a plane from frame `a` to frame `b` using either flattened `masks` (supporting `Add`
/// search splines and `Subtract` occluder splines) or a fallback polygon `fallback_region`.
pub fn track_planar_step(
    a: &Prepared,
    b: &Prepared,
    masks: &[FlatMask],
    fallback_region: Option<&[Vec2]>,
    method: TrackMethod,
) -> Option<PlanarStep> {
    let base = a.base();
    let (w, h) = (base.w, base.h);
    let cov = if !masks.is_empty() {
        coverage(masks, w, h)?
    } else if let Some(poly) = fallback_region {
        let flat = FlatMask {
            pts: poly.iter().map(|p| [p.x as f32, p.y as f32]).collect(),
            feather: 0.0,
            expansion: 0.0,
            opacity: 1.0,
            inverted: false,
            mode: filmcraft_project::MaskMode::Add,
        };
        coverage(&[flat], w, h)?
    } else {
        vec![1.0f32; w * h]
    };

    // Adaptive feature spacing: small masks (e.g. eyes/logos) need denser corner sampling.
    let mask_px = cov.iter().filter(|&&v| v >= 0.5).count();
    let min_dist = if mask_px < 2500 { 2.5 } else { 5.0 };
    let mut feats = features_in_mask(base, &cov, MAX_FEATURES, min_dist);
    // Low-texture/cel-shaded regions (e.g. anime/VTuber faces) can yield < 4 strong corners:
    // fall back to a regular sample grid inside the search region so KLT + IC-LK still lock on.
    if feats.len() < 6 && mask_px >= 9 {
        let step = ((mask_px as f32 / 32.0).sqrt().round() as usize).clamp(2, 16);
        for y in (2..h.saturating_sub(2)).step_by(step) {
            for x in (2..w.saturating_sub(2)).step_by(step) {
                if cov[y * w + x] >= 0.5 {
                    feats.push([x as f32, y as f32]);
                    if feats.len() >= MAX_FEATURES {
                        break;
                    }
                }
            }
            if feats.len() >= MAX_FEATURES {
                break;
            }
        }
    }
    if feats.is_empty() {
        return None;
    }
    let pairs: Vec<(Vec2, Vec2)> = feats
        .par_iter()
        .filter_map(|&p| {
            let (p0, q0) = klt_track_pair(a, b, p)?;
            Some((Vec2::new(p0[0] as f64, p0[1] as f64), Vec2::new(q0[0] as f64, q0[1] as f64)))
        })
        .collect();
    let (src, dst): (Vec<Vec2>, Vec<Vec2>) = pairs.into_iter().unzip();
    let (wf, hf) = (w as f64, h as f64);

    // Graceful model fallback chain: Perspective -> Affine -> PSR -> Position -> IC-LK from identity.
    let fallback_pos = || {
        fit_homography_robust(TrackMethod::Position, &src, &dst)
            .filter(|(hm, _)| homography_is_sane(hm, wf, hf))
            .map(|(hm, inl)| (hm, inl, TrackMethod::Position))
    };
    let (coarse, inliers, eff_method) = match fit_homography_robust(method, &src, &dst) {
        Some((hm, inl)) if homography_is_sane(&hm, wf, hf) => (hm, inl, method),
        _ if method == TrackMethod::Perspective => match fit_homography_robust(TrackMethod::Affine, &src, &dst) {
            Some((hm, inl)) if homography_is_sane(&hm, wf, hf) => (hm, inl, TrackMethod::Affine),
            _ => match fit_homography_robust(TrackMethod::PositionScaleRotation, &src, &dst) {
                Some((hm, inl)) if homography_is_sane(&hm, wf, hf) => (hm, inl, TrackMethod::PositionScaleRotation),
                _ => fallback_pos().unwrap_or((Homography::IDENTITY, 0, TrackMethod::Affine)),
            },
        },
        _ if method == TrackMethod::Affine => match fit_homography_robust(TrackMethod::PositionScaleRotation, &src, &dst) {
            Some((hm, inl)) if homography_is_sane(&hm, wf, hf) => (hm, inl, TrackMethod::PositionScaleRotation),
            _ => fallback_pos().unwrap_or((Homography::IDENTITY, 0, TrackMethod::Affine)),
        },
        _ => fallback_pos()?,
    };

    let homography = match eff_method {
        TrackMethod::Affine | TrackMethod::Perspective => {
            let refined = refine_ic_lk(a, b, &cov, coarse, eff_method);
            if homography_is_sane(&refined, wf, hf) { refined } else { coarse }
        }
        _ => coarse,
    };
    Some(PlanarStep { homography, features: feats.len(), tracked: src.len(), inliers })
}

/// Evaluated GPU-compatible homography for `planar_tracker` (`Stabilize` / `Unwarp`), or `None`
/// when `Corner Pin Insert` needs another track (CPU path).
pub fn eval_planar_gpu(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<crate::gpufx::FxOp> {
    let mode = crate::vfx::chv(e, "output_mode");
    match mode {
        // Track Only: identity pass-through (no-op homography).
        0 => Some(crate::gpufx::FxOp::HomographyWarp {
            inv_h: Homography::IDENTITY.to_f32(),
            src_size: [w as f32, h as f32],
            clip_unit: false,
            edges: 0,
        }),
        // Stabilize: warp current surface quad back to its reference (first keyframe or default).
        2 => {
            let cur_q = surface_quad(e, cx, w, h);
            let ref_q = reference_quad(e, cx, w, h);
            let inv = Homography::from_quads(ref_q, cur_q)?;
            Some(crate::gpufx::FxOp::HomographyWarp { inv_h: inv.to_f32(), src_size: [w as f32, h as f32], clip_unit: false, edges: 0 })
        }
        // Unwarp / Flatten: warp current surface quad onto full frame [0,0]..[w,h].
        3 => {
            let cur_q = surface_quad(e, cx, w, h);
            let full = [Vec2::new(0.0, 0.0), Vec2::new(w as f64, 0.0), Vec2::new(w as f64, h as f64), Vec2::new(0.0, h as f64)];
            let inv = Homography::from_quads(full, cur_q)?;
            Some(crate::gpufx::FxOp::HomographyWarp { inv_h: inv.to_f32(), src_size: [w as f32, h as f32], clip_unit: false, edges: 0 })
        }
        // Corner Pin Insert reads another track via FxEnv -> CPU render path.
        _ => None,
    }
}

pub fn surface_quad(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> [Vec2; 4] {
    [
        crate::vfx::pv_wh(e, "surface_tl", cx, w, h),
        crate::vfx::pv_wh(e, "surface_tr", cx, w, h),
        crate::vfx::pv_wh(e, "surface_br", cx, w, h),
        crate::vfx::pv_wh(e, "surface_bl", cx, w, h),
    ]
}

fn reference_quad(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> [Vec2; 4] {
    let ref_t = ["surface_tl", "surface_tr", "surface_br", "surface_bl"]
        .iter()
        .filter_map(|id| e.param(id)?.keyframes.first().map(|k| k.time))
        .min()
        .unwrap_or(cx.t);
    let mut ref_cx = FxCtx { ..*cx };
    ref_cx.t = ref_t;
    surface_quad(e, &ref_cx, w, h)
}

/// CPU renderer for `planar_tracker` (handles Track Only, Corner Pin Insert, Stabilize, Unwarp).
pub fn render_effect(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let mode = crate::vfx::chv(e, "output_mode");
    let (w, h) = (img.w, img.h);
    match mode {
        0 => {}
        1 => {
            // Corner Pin Insert: composite `insert_layer` warped into the 4 Planar Surface corners.
            let idx = crate::vfx::chv(e, "insert_layer") as usize;
            let Some(env) = cx.env.filter(|_| idx > 0) else { return };
            let Some(insert) = env.track(idx - 1) else { return };
            let opacity = (crate::vfx::fv(e, "insert_opacity", cx) / 100.0).clamp(0.0, 1.0);
            if opacity <= 0.0 {
                return;
            }
            let quad = surface_quad(e, cx, w, h);
            let Some(inv) = Homography::square_to_quad(quad).and_then(|h_fwd| h_fwd.inverse()) else { return };
            let (iw, ih) = (insert.w as f64, insert.h as f64);
            let clip_cov = if crate::vfx::bv(e, "clip_to_masks") && !e.masks.is_empty() {
                let flat = crate::mask::prepare(&e.masks, cx.t, cx.mask_scale);
                coverage(&flat, w, h)
            } else {
                None
            };
            img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let py = y as f64 + 0.5;
                for x in 0..w {
                    let px = x as f64 + 0.5;
                    let Some(uv) = inv.apply(Vec2::new(px, py)) else { continue };
                    if uv.x < -1e-3 || uv.y < -1e-3 || uv.x > 1.0 + 1e-3 || uv.y > 1.0 + 1e-3 {
                        continue;
                    }
                    let mut s = insert.sample_bilinear((uv.x * iw) as f32, (uv.y * ih) as f32);
                    let mask_k = clip_cov.as_ref().map_or(1.0, |c| c[y * w + x]);
                    let k = opacity * mask_k;
                    for v in &mut s {
                        *v *= k;
                    }
                    let dst = &mut row[x * 4..x * 4 + 4];
                    let inv_a = 1.0 - s[3];
                    for c in 0..4 {
                        dst[c] = s[c] + dst[c] * inv_a;
                    }
                }
            });
        }
        2 | 3 => {
            if let Some(op) = eval_planar_gpu(e, cx, w, h) {
                op.apply(img);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textured_frame(w: usize, h: usize) -> Gray {
        let mut px = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let xf = x as f32;
                let yf = y as f32;
                let v = 0.5
                    + 0.25 * (xf * 0.17).sin() * (yf * 0.19).cos()
                    + 0.15 * ((xf * 0.31 + yf * 0.23).sin())
                    + 0.10 * (((x / 9) ^ (y / 9)) % 3) as f32 * 0.3;
                px[y * w + x] = v.clamp(0.0, 1.0);
            }
        }
        Gray::new(w, h, px)
    }

    fn warp_gray(src: &Gray, fwd: &Homography) -> Gray {
        let inv = fwd.inverse().unwrap();
        let mut px = vec![0.0f32; src.w * src.h];
        for y in 0..src.h {
            for x in 0..src.w {
                if let Some(p) = inv.apply(Vec2::new(x as f64, y as f64)) {
                    px[y * src.w + x] = src.sample(p.x as f32, p.y as f32);
                }
            }
        }
        Gray::new(src.w, src.h, px)
    }

    #[test]
    fn planar_tracker_recovers_perspective_homography() {
        let a = textured_frame(200, 160);
        let src_q = [Vec2::new(40.0, 30.0), Vec2::new(160.0, 30.0), Vec2::new(160.0, 130.0), Vec2::new(40.0, 130.0)];
        let dst_q = [Vec2::new(46.0, 26.0), Vec2::new(168.0, 35.0), Vec2::new(155.0, 136.0), Vec2::new(37.0, 127.0)];
        let gt = Homography::from_quads(src_q, dst_q).unwrap();
        let b = warp_gray(&a, &gt);

        let pa = Prepared::new(a);
        let pb = Prepared::new(b);
        let step = track_planar_step(&pa, &pb, &[], Some(&src_q), TrackMethod::Perspective).unwrap();
        for (s, d) in src_q.iter().zip(&dst_q) {
            let pred = step.homography.apply(*s).unwrap();
            let err = (pred - *d).length();
            assert!(err < 0.75, "corner error too high: {err:.3} px");
        }
    }
}
