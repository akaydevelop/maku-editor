//! Lights & Glows (and the glow-like Legacy Alpha Glow, the procedural Lens Flare).

use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use super::{
    Affine, FxCtx, Image, add_light, alpha_of, blend_simple, blur_plane, bv, chv, cv, fbm, fv, generate, hash01, highlights, lerp3, lin, luma, over, pv,
    smoothstep,
};
use crate::effects::gaussian;

fn blurred(src: &Image, sigma: f32) -> Image {
    let mut g = src.clone();
    gaussian(&mut g, sigma, sigma, false);
    g
}

/// Add `light` (premultiplied linear) to `img`: Add or Screen.
fn add_image(img: &mut Image, light: &Image, gain: [f32; 3], screen: bool) {
    img.px.par_chunks_mut(4).zip(light.px.par_chunks(4)).for_each(|(p, l)| {
        let add = [l[0] * gain[0], l[1] * gain[1], l[2] * gain[2]];
        if screen {
            let a = [add[0].min(1.0), add[1].min(1.0), add[2].min(1.0)];
            for k in 0..3 {
                p[k] = p[k] + a[k] - p[k].min(1.0) * a[k];
            }
            p[3] = p[3] + (1.0 - p[3]) * a[0].max(a[1]).max(a[2]);
        } else {
            add_light(p, add);
        }
    });
}

fn saturate_image(img: &mut Image, sat: f32) {
    if (sat - 1.0).abs() < 1e-4 {
        return;
    }
    img.px.par_chunks_mut(4).for_each(|p| {
        let l = luma([p[0], p[1], p[2]]);
        for v in &mut p[..3] {
            *v = (l + (*v - l) * sat).max(0.0);
        }
    });
}

/// Replace the hue of a light buffer with `c` (keeping its luminance), by `k`.
fn tint(img: &mut Image, c: [f32; 3], k: f32) {
    if k <= 0.0 {
        return;
    }
    img.px.par_chunks_mut(4).for_each(|p| {
        let l = luma([p[0], p[1], p[2]]);
        for i in 0..3 {
            p[i] += (l * c[i] * 1.5 - p[i]) * k;
        }
    });
}

/// Echo Glow: glow repeated in widening echoes that fade by Decay.
pub fn echo_glow(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::Glow`)
    Glow::echo(e, cx).apply(img);
}

/// Mod: a highlight glow (Echo Glow, Wonder Glow): the highlights over `threshold` (soft by
/// `soft`), saturated by `sat` and tinted to `tint` by `tint_k`, blurred at each radius in
/// `parts` (Gaussian sigma, weight), summed, optionally re-tinted to `retint`, and added (or
/// screened) onto the picture with `gain`.
#[derive(Clone, Debug, PartialEq)]
pub struct Glow {
    pub threshold: f32,
    pub soft: f32,
    pub sat: f32,
    pub tint: [f32; 3],
    pub tint_k: f32,
    pub parts: Vec<(f32, f32)>,
    pub retint: Option<[f32; 3]>,
    pub gain: f32,
    pub screen: bool,
}

impl Glow {
    pub(crate) fn echo(e: &EffectInstance, cx: &FxCtx) -> Glow {
        let n = fv(e, "echoes", cx).clamp(1.0, 12.0) as usize;
        let r = fv(e, "radius", cx) * cx.px_scale * 0.5;
        let spread = fv(e, "spread", cx).max(1.0);
        let inten = fv(e, "intensity", cx) / 100.0;
        let decay = 1.0 - fv(e, "decay", cx) / 100.0;
        let parts: Vec<(f32, f32)> = (0..n).map(|i| (r * spread.powi(i as i32), decay.powi(i as i32))).collect();
        let gain = inten / parts.iter().map(|l| l.1).sum::<f32>().max(1e-6) * 2.0;
        Glow {
            threshold: fv(e, "threshold", cx) / 100.0,
            soft: 0.1,
            sat: 1.0,
            tint: [0.0; 3],
            tint_k: 0.0,
            parts,
            retint: Some(lin(cv(e, "color", cx))),
            gain,
            screen: false,
        }
    }

    pub(crate) fn wonder(e: &EffectInstance, cx: &FxCtx) -> Glow {
        let r = fv(e, "radius", cx) * cx.px_scale * 0.5;
        let use_color = bv(e, "use_color");
        Glow {
            threshold: fv(e, "threshold", cx) / 100.0,
            soft: 0.15,
            sat: fv(e, "saturation", cx) / 100.0,
            tint: if use_color { lin(cv(e, "color", cx)) } else { [0.0; 3] },
            tint_k: if use_color { 1.0 } else { 0.0 },
            parts: [(0.25f32, 0.45f32), (1.0, 0.35), (3.0, 0.2)].iter().map(|&(k, wgt)| (r * k, wgt)).collect(),
            retint: None,
            gain: fv(e, "intensity", cx) / 100.0 * 1.5,
            screen: chv(e, "mode") == 1,
        }
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let mut hi = highlights(img, self.threshold, self.soft);
        saturate_image(&mut hi, self.sat);
        tint(&mut hi, self.tint, self.tint_k);
        let layers: Vec<(Image, f32)> = self.parts.par_iter().map(|&(r, wgt)| (blurred(&hi, r), wgt)).collect();
        let mut acc = Image::new(img.w, img.h);
        for (l, wgt) in &layers {
            acc.px.par_iter_mut().zip(l.px.par_iter()).for_each(|(a, b)| *a += b * wgt);
        }
        if let Some(c) = self.retint {
            tint(&mut acc, c, 1.0);
        }
        add_image(img, &acc, [self.gain; 3], self.screen);
    }
}

/// Sobel edge strength of display luma.
fn edges(img: &Image) -> Vec<f32> {
    let w = img.w;
    let mut out = vec![0.0f32; img.w * img.h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let l = |dx: isize, dy: isize| {
                let p = img.get_clamped(x as isize + dx, y as isize + dy);
                filmcraft_color::linear_to_srgb(luma([p[0], p[1], p[2]]).clamp(0.0, 1.0)) * p[3].min(1.0) + 0.0
            };
            let gx = l(1, -1) + 2.0 * l(1, 0) + l(1, 1) - l(-1, -1) - 2.0 * l(-1, 0) - l(-1, 1);
            let gy = l(-1, 1) + 2.0 * l(0, 1) + l(1, 1) - l(-1, -1) - 2.0 * l(0, -1) - l(1, -1);
            *o = (gx * gx + gy * gy).sqrt() / 4.0;
        }
    });
    out
}

/// Edge Glow: coloured glow along the picture's edges.
pub fn edge_glow(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::EdgeGlow`)
    EdgeGlow::from_effect(e, cx).apply(img);
}

/// Mod: Edge Glow's parameters (`width` and `r` in working pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeGlow {
    pub threshold: f32,
    pub width: f32,
    pub r: f32,
    pub intensity: f32,
    pub color: [f32; 3],
    pub only: bool,
}

impl EdgeGlow {
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx) -> EdgeGlow {
        EdgeGlow {
            threshold: fv(e, "threshold", cx) / 100.0,
            width: fv(e, "width", cx) * cx.px_scale,
            r: fv(e, "radius", cx) * cx.px_scale * 0.5,
            intensity: fv(e, "intensity", cx) / 100.0,
            color: lin(cv(e, "color", cx)),
            only: bv(e, "only"),
        }
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let EdgeGlow { threshold: th, width, r, intensity: inten, color: col, only } = *self;
        let mut m: Vec<f32> = edges(img).into_iter().map(|v| smoothstep(th, th + 0.1, v)).collect();
        if width > 1.0 {
            m = blur_plane(&m, img.w, img.h, width * 0.5).into_iter().map(|v| (v * 3.0).min(1.0)).collect();
        }
        let core = m.clone();
        let halo = blur_plane(&m, img.w, img.h, r);
        let mut light = Image::new(img.w, img.h);
        light.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
            let v = (core[i] * 0.6 + halo[i] * 1.6) * inten;
            p.copy_from_slice(&[col[0] * v, col[1] * v, col[2] * v, v.min(1.0)]);
        });
        if only {
            *img = Image::new(img.w, img.h);
        }
        add_image(img, &light, [1.0; 3], false);
    }
}

/// Sum of `a^k · src(p − k·d)` for k = 0…len (an exponentially decaying streak), by doubling.
/// `len` sets the decay and normalisation; `reach` (at most `len`) bounds how far the passes go.
fn streak(src: &Image, dir: (f32, f32), len: f32, reach: f32) -> Image {
    let (passes, norm) = streak_passes(dir, len, reach);
    let mut s = src.clone();
    for (dx, dy, k) in passes {
        let prev = s.clone();
        let w = s.w;
        s.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let q = prev.sample_bilinear(x as f32 + 0.5 - dx, y as f32 + 0.5 - dy);
                for c in 0..4 {
                    row[x * 4 + c] += q[c] * k;
                }
            }
        });
    }
    s.px.par_iter_mut().for_each(|v| *v *= norm);
    s
}

/// Mod: [`streak`]'s doubling passes (offset x, y and weight) and its final normalisation,
/// shared with the GPU effect op.
pub fn streak_passes(dir: (f32, f32), len: f32, reach: f32) -> (Vec<(f32, f32, f32)>, f32) {
    let a = (-1.0 / len.max(1.0)).exp();
    let mut passes = Vec::new();
    let mut n = 1.0f32;
    while n < reach * 3.0 {
        passes.push((dir.0 * n, dir.1 * n, a.powf(n)));
        n *= 2.0;
    }
    (passes, 1.0 - a)
}

/// Glint: star streaks from the brightest points.
pub fn glint(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::Glint`)
    Glint::from_effect(e, cx, img.w, img.h).apply(img);
}

/// Mod: Glint's parameters: a streak per ray direction over the highlights.
#[derive(Clone, Debug, PartialEq)]
pub struct Glint {
    pub threshold: f32,
    pub dirs: Vec<(f32, f32)>,
    pub len: f32,
    pub reach: f32,
    pub intensity: f32,
    pub color: [f32; 3],
    pub colorize: f32,
}

impl Glint {
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Glint {
        let rays = [2usize, 4, 6, 8][chv(e, "rays").min(3) as usize];
        let len = fv(e, "length", cx) * cx.px_scale;
        let rot = fv(e, "rotation", cx).to_radians();
        Glint {
            threshold: fv(e, "threshold", cx) / 100.0,
            dirs: (0..rays)
                .map(|i| {
                    let a = rot + std::f32::consts::TAU * i as f32 / rays as f32;
                    (a.cos(), a.sin())
                })
                .collect(),
            len,
            // past the picture's extent a longer streak adds nothing but more full-image passes (its weighting still uses `len`)
            reach: len.clamp(0.0, (w + h) as f32),
            intensity: fv(e, "intensity", cx) / 100.0 * 3.0,
            color: lin(cv(e, "color", cx)),
            colorize: fv(e, "colorize", cx) / 100.0,
        }
    }

    /// Add's per-channel gain.
    pub fn gain(&self) -> [f32; 3] {
        self.color.map(|c| self.intensity * c.max(0.2))
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let hi = highlights(img, self.threshold, 0.08);
        let parts: Vec<Image> = self.dirs.par_iter().map(|&d| streak(&hi, d, self.len * 0.35, self.reach * 0.35)).collect();
        let mut acc = Image::new(img.w, img.h);
        for p in &parts {
            acc.px.par_iter_mut().zip(p.px.par_iter()).for_each(|(a, b)| *a += b);
        }
        tint(&mut acc, self.color, self.colorize);
        add_image(img, &acc, self.gain(), false);
    }
}

/// Light Leaks: drifting warm coloured light washes (procedural, seeded, animated by Speed).
pub fn light_leaks(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::LightLeaks`)
    LightLeaks::from_effect(e, cx, img.w, img.h).apply(img);
}

/// Mod: Light Leaks' parameters, in working pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightLeaks {
    pub c1: [f32; 3],
    pub c2: [f32; 3],
    pub intensity: f32,
    pub scale: f32,
    pub dir: [f32; 2],
    pub t: f32,
    pub seed: u64,
    pub mode: u32,
}

impl LightLeaks {
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> LightLeaks {
        let dir = fv(e, "direction", cx).to_radians();
        LightLeaks {
            c1: lin(cv(e, "c1", cx)),
            c2: lin(cv(e, "c2", cx)),
            intensity: fv(e, "intensity", cx) / 100.0,
            scale: (fv(e, "scale", cx) / 100.0).max(0.05) * w.max(h) as f32 * 0.6,
            dir: [dir.cos(), dir.sin()],
            t: (cx.seconds * fv(e, "speed", cx) as f64) as f32,
            seed: fv(e, "seed", cx).max(0.0) as u64,
            mode: chv(e, "mode"),
        }
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let LightLeaks { c1, c2, intensity: inten, scale, dir: [dx, dy], t, seed, mode } = *self;
        let (w, h) = (img.w as f32, img.h as f32);
        generate(img, |x, y, p| {
            let (u, v) = (x / scale, y / scale);
            // stronger towards the edge the leak enters from
            let along = ((x / w - 0.5) * dx + (y / h - 0.5) * dy) * 2.0;
            let bias = smoothstep(-0.2, 1.0, -along);
            let n = fbm(u + dx * t * 0.3, v + dy * t * 0.3, t * 0.15, 3.0, seed) * 0.5 + 0.5;
            let m = fbm(u * 0.7 + 5.2, v * 0.7, t * 0.1 + 9.0, 2.0, seed) * 0.5 + 0.5;
            let k = smoothstep(0.35, 0.85, n) * bias * inten;
            let light = lerp3(c1, c2, m).map(|c| c * k);
            let base = Image::unpremul(p);
            let o = match mode {
                1 => [base[0] + light[0], base[1] + light[1], base[2] + light[2]],
                2 => blend_simple(4, base, lerp3(base, light.map(|q| q + 0.5), k.min(1.0))),
                _ => blend_simple(2, base, light),
            };
            let a = p[3] + (1.0 - p[3]) * k.min(1.0);
            [o[0] * a, o[1] * a, o[2] * a, a]
        });
    }
}

/// RGB Split: red and blue sampled from opposite offsets (linear or radial from a centre).
pub fn rgb_split(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let amt = fv(e, "amount", cx) * cx.px_scale;
    if amt.abs() < 1e-3 {
        return;
    }
    let radial = chv(e, "mode") == 1;
    let ang = fv(e, "angle", cx).to_radians();
    let c = pv(e, "center", cx, img);
    let blend = fv(e, "blend", cx) / 100.0;
    rgb_split_px(img, amt, radial, ang, [c.x as f32, c.y as f32], blend);
}

/// RGB Split's pass with evaluated parameters (`amt` in working pixels, `ang` in radians, `c` the
/// radial centre); also the CPU reference of the GPU op.
pub(crate) fn rgb_split_px(img: &mut Image, amt: f32, radial: bool, ang: f32, c: [f32; 2], blend: f32) {
    if amt.abs() < 1e-3 {
        return;
    }
    let maxd = ((img.w as f64).hypot(img.h as f64) / 2.0) as f32;
    let src = img.clone();
    let w = img.w;
    img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (ox, oy) = if radial {
                let (dx, dy) = (px - c[0], py - c[1]);
                (dx / maxd * amt, dy / maxd * amt)
            } else {
                (ang.cos() * amt, ang.sin() * amt)
            };
            let r = src.sample_bilinear(px - ox, py - oy);
            let g = src.get(x, y);
            let b = src.sample_bilinear(px + ox, py + oy);
            let o = [r[0], g[1], b[2], r[3].max(g[3]).max(b[3])];
            for k in 0..4 {
                row[x * 4 + k] = o[k] + (g[k] - o[k]) * blend;
            }
        }
    });
}

/// Volumetric Rays: light shafts radiating from a source point (radial blur of the highlights).
pub fn volumetric_rays(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::VolumetricRays`)
    VolumetricRays::from_effect(e, cx, img.w, img.h).apply(img);
}

/// Mod: Volumetric Rays' parameters (`c` in working pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumetricRays {
    pub c: [f64; 2],
    pub len: f32,
    pub intensity: f32,
    pub color: [f32; 3],
    pub only: bool,
    pub threshold: f32,
}

/// Samples along each ray.
pub const RAY_SAMPLES: usize = 48;

impl VolumetricRays {
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> VolumetricRays {
        let c = super::pv_wh(e, "center", cx, w, h);
        VolumetricRays {
            c: [c.x, c.y],
            len: fv(e, "length", cx) / 100.0,
            intensity: fv(e, "intensity", cx) / 100.0,
            color: lin(cv(e, "color", cx)),
            only: bv(e, "only"),
            threshold: fv(e, "threshold", cx) / 100.0,
        }
    }

    /// The light's gain per channel.
    pub fn gain(&self) -> [f32; 3] {
        self.color.map(|v| v * self.intensity * 2.5)
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let VolumetricRays { c, len, only, threshold, .. } = *self;
        let mut hi = highlights(img, threshold, 0.1);
        let (fw, fh) = (img.w, img.h);
        let mut down = 1.0;
        while hi.w > 960 {
            hi = hi.downsample2();
            down *= 2.0;
        }
        let (ccx, ccy) = ((c[0] / down) as f32, (c[1] / down) as f32);
        const N: usize = RAY_SAMPLES;
        let src = hi.clone();
        let w = hi.w;
        hi.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut acc = [0.0f32; 4];
                let mut wsum = 0.0;
                for i in 0..N {
                    let t = i as f32 / N as f32 * len;
                    let s = src.sample_bilinear(px + (ccx - px) * t, py + (ccy - py) * t);
                    let wgt = 1.0 - i as f32 / N as f32 * 0.6;
                    for k in 0..4 {
                        acc[k] += s[k] * wgt;
                    }
                    wsum += wgt;
                }
                for k in 0..4 {
                    row[x * 4 + k] = acc[k] / wsum;
                }
            }
        });
        let rays = if down > 1.0 { hi.transformed(fw, fh, &Affine::scale(fw as f64 / hi.w as f64, fh as f64 / hi.h as f64)) } else { hi };
        if only {
            *img = Image::new(fw, fh);
        }
        add_image(img, &rays, self.gain(), false);
    }
}

/// Wonder Glow: a rich multi-scale glow (three radii) with saturation and colour controls.
pub fn wonder_glow(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::Glow`)
    Glow::wonder(e, cx).apply(img);
}

/// Lens Flare (26.5 rebuild): core glow, halo, ghosts along the line through the frame centre and
/// a lens-type-dependent streak; tinted by Flare Color, scaled by Size.
pub fn lens_flare(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::LensFlare`)
    LensFlare::from_effect(e, cx, img.w, img.h).apply(img);
}

/// Mod: Lens Flare's parameters for a `w`×`h` image, in working pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct LensFlare {
    pub c: [f64; 2],
    pub scale: f64,
    pub core_k: f64,
    pub lens: u32,
    /// Light gain: Brightness × (1 − Blend).
    pub k: f32,
    pub tint: [f32; 3],
    /// Ghost centres, radii (in units of `scale`) and colours.
    pub ghosts: Vec<([f64; 2], f64, [f32; 3])>,
}

impl LensFlare {
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> LensFlare {
        let c = super::pv_wh(e, "center", cx, w, h);
        let br = fv(e, "brightness", cx) / 100.0;
        let blend = fv(e, "blend", cx) / 100.0;
        let lens = chv(e, "lens_type");
        let size = (fv(e, "size", cx) / 100.0).max(0.05) as f64;
        let n = fv(e, "ghosts", cx).clamp(0.0, 8.0) as usize;
        let (w, h) = (w as f64, h as f64);
        let (mx, my) = (w / 2.0, h / 2.0);
        let ghosts = (0..n)
            .map(|i| {
                let t = 0.35 + i as f64 * 0.42 + hash01(i as i64, lens as i64, 0, 7) as f64 * 0.2;
                let r = 0.02 + hash01(i as i64, lens as i64, 1, 7) as f64 * 0.07;
                let hue = [[0.4, 0.6, 1.0], [1.0, 0.5, 0.3], [0.4, 1.0, 0.5], [0.9, 0.4, 1.0]][i % 4];
                ([c.x + (mx - c.x) * 2.0 * t, c.y + (my - c.y) * 2.0 * t], r, hue)
            })
            .collect();
        LensFlare {
            c: [c.x, c.y],
            scale: w.max(h) * size,
            core_k: [18.0, 26.0, 14.0, 22.0][lens.min(3) as usize],
            lens,
            k: br * (1.0 - blend),
            tint: lin(cv(e, "color", cx)),
            ghosts,
        }
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let LensFlare { c, scale, core_k, lens, k, tint: tintc, ghosts } = self;
        let (c, scale, core_k, lens, k) = (c, *scale, *core_k, *lens, *k);
        let wi = img.w;
        img.px.par_chunks_mut(wi * 4).enumerate().for_each(|(y, row)| {
            for x in 0..wi {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let d = (px - c[0]).hypot(py - c[1]) / scale;
                let core = 0.35 * (-d * core_k).exp() + 0.08 * (-d * 3.0).exp();
                let mut add = [core as f32; 3];
                if lens == 1 || lens == 2 {
                    let ring = (1.0 - ((d - 0.12) / 0.012).abs()).max(0.0) * 0.08;
                    for (k, v) in add.iter_mut().enumerate() {
                        *v += (ring * [0.6, 0.8, 1.0][k]) as f32;
                    }
                }
                if lens == 3 {
                    // anamorphic: long horizontal streak
                    let s = (-((py - c[1]).abs() / scale) * 160.0).exp() * (-((px - c[0]).abs() / scale) * 2.0).exp() * 0.5;
                    add[0] += s as f32 * 0.5;
                    add[1] += s as f32 * 0.7;
                    add[2] += s as f32;
                }
                for (gc, rad, hue) in ghosts {
                    let dd = (px - gc[0]).hypot(py - gc[1]) / scale;
                    let g = ((1.0 - ((dd - rad) / 0.01).abs()).max(0.0) * 0.12 + if dd < *rad { 0.05 } else { 0.0 }) as f32;
                    for k in 0..3 {
                        add[k] += hue[k] * g;
                    }
                }
                let p = &mut row[x * 4..x * 4 + 4];
                add_light(p, [add[0] * tintc[0] * k, add[1] * tintc[1] * k, add[2] * tintc[2] * k]);
            }
        });
    }
}

/// Alpha Glow (Legacy): glow outward from the alpha edges, Start Color fading to End Color.
pub fn alpha_glow(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    // Mod: parameters shared with the GPU effect op (`gpufx::FxOp::AlphaGlow`)
    if let Some(g) = AlphaGlow::from_effect(e, cx) {
        g.apply(img);
    }
}

/// Mod: Alpha Glow's parameters (`r`: the Gaussian sigma of the alpha blur, in working pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlphaGlow {
    pub r: f32,
    pub bright: f32,
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub use_end: bool,
    pub fade: bool,
}

impl AlphaGlow {
    /// None when the glow is under a third of a pixel (no glow).
    pub(crate) fn from_effect(e: &EffectInstance, cx: &FxCtx) -> Option<AlphaGlow> {
        let r = fv(e, "glow", cx) * cx.px_scale * 0.5;
        (r > 0.3).then(|| AlphaGlow {
            r,
            bright: fv(e, "brightness", cx) / 255.0,
            start: lin(cv(e, "start_color", cx)),
            end: lin(cv(e, "end_color", cx)),
            use_end: bv(e, "use_end"),
            fade: bv(e, "fade_out"),
        })
    }

    pub(crate) fn apply(&self, img: &mut Image) {
        let AlphaGlow { r, bright, start: sc, end: ec, use_end, fade } = *self;
        let a = alpha_of(img);
        let g = blur_plane(&a, img.w, img.h, r);
        img.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
            let gv = (g[i] * 2.0).min(1.0);
            let k = if fade {
                gv * bright
            } else if gv > 0.02 {
                bright
            } else {
                0.0
            };
            if k <= 0.0 || p[3] >= 1.0 {
                return;
            }
            let col = if use_end { lerp3(ec, sc, gv) } else { sc };
            // glow behind the layer
            let under = [col[0] * k, col[1] * k, col[2] * k, k];
            let front = [p[0], p[1], p[2], p[3]];
            let mut o = under;
            over(&mut o, front);
            p.copy_from_slice(&o);
        });
    }
}
