//! Mod: FilmCraft's own motion and look effects ("FilmCraft Effects" in the Effects panel):
//! Bounce+, Shake+, Glow+, Displace+ and Turbulence+. They stand in for the user's third-party
//! "Prime" plugins with the same kind of controls (modes, presets, per-axis shake, RGB split,
//! streaks, inner glow and outline, map layers, stepped timing). Only the controls' names were
//! taken from those plugins; every curve, preset value and pixel routine here is our own.

use std::f64::consts::TAU;

use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use super::{Affine, FxCtx, Image, Vec2, blur_plane, bv, chv, cv, fbm, fv, hash01, lin, luma, noise1, pv, smoothstep};

// ------------------------------------------------------------------ shared helpers

/// Edge modes, as listed in `filmcraft_project::effect::EDGE_MODES`.
const EDGE_TRANSPARENT: u32 = 0;
const EDGE_REPEAT: u32 = 1;
const EDGE_WRAP: u32 = 2;

/// Sample `src` at (x, y) (pixel centres at +0.5), filling outside the frame per `edges`.
fn fetch(src: &Image, x: f32, y: f32, edges: u32) -> [f32; 4] {
    let (w, h) = (src.w as f32, src.h as f32);
    match edges {
        EDGE_TRANSPARENT => src.sample_bilinear(x, y),
        EDGE_REPEAT => src.sample_bilinear_clamped(x, y),
        EDGE_WRAP => src.sample_bilinear_clamped(x.rem_euclid(w), y.rem_euclid(h)),
        _ => {
            let m = |v: f32, n: f32| {
                let p = v.rem_euclid(2.0 * n);
                if p < n { p } else { 2.0 * n - p }
            };
            src.sample_bilinear_clamped(m(x, w), m(y, h))
        }
    }
}

/// Move each output pixel's colour from `f(x, y)` in the source, with an edge mode.
fn warp_edges(img: &mut Image, edges: u32, f: impl Fn(f32, f32) -> (f32, f32) + Sync) {
    let src = img.clone();
    let w = img.w;
    img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let (u, v) = f(x as f32 + 0.5, y as f32 + 0.5);
            row[x * 4..x * 4 + 4].copy_from_slice(&fetch(&src, u, v, edges));
        }
    });
}

/// Draw `src` through the layer transform `m` (layer → layer), with an edge mode.
fn transformed(src: &Image, m: &Affine, edges: u32) -> Image {
    let mut out = src.clone();
    let Some(inv) = m.inverse() else { return Image::new(src.w, src.h) };
    let w = src.w;
    out.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let p = inv.apply(Vec2::new(x as f64 + 0.5, y as f64 + 0.5));
            row[x * 4..x * 4 + 4].copy_from_slice(&fetch(src, p.x as f32, p.y as f32, edges));
        }
    });
    out
}

/// The average of `n` images drawn at sub-frame offsets −0.5..0.5 (a simple shutter).
fn shutter(img: &mut Image, n: usize, f: impl Fn(&Image, f64) -> Image + Sync) {
    if n <= 1 {
        *img = f(img, 0.0);
        return;
    }
    let src = img.clone();
    let parts: Vec<Image> = (0..n).into_par_iter().map(|i| f(&src, i as f64 / (n - 1) as f64 - 0.5)).collect();
    let inv = 1.0 / n as f32;
    img.px.par_iter_mut().enumerate().for_each(|(i, v)| *v = parts.iter().map(|p| p.px[i]).sum::<f32>() * inv);
}

fn frame_rate(cx: &FxCtx) -> f64 {
    cx.env.map_or(cx.frame_rate, |env| env.frame_rate()).max(1.0)
}

/// Shear by `deg` along the axis at `axis_deg` (0 = horizontal).
fn skew(deg: f64, axis_deg: f64) -> Affine {
    let shear = Affine { c: deg.to_radians().tan(), ..Affine::IDENTITY };
    Affine::rotate_deg(axis_deg).then_apply(&shear).then_apply(&Affine::rotate_deg(-axis_deg))
}

// ------------------------------------------------------------------ Bounce+

/// The bounce curve `t` seconds into a `dur`-second bounce: 1 = the full offset, 0 = at rest.
/// Spring overshoots back and forth; Bounce Back starts at rest, kicks out and springs back;
/// Ball Drop falls in and bounces off the rest line without passing it. The curve eases to 0 over
/// the last quarter of Duration, so the layer always ends exactly in place.
pub(crate) fn bounce_curve(kind: u32, t: f64, dur: f64, freq: f64, decay: f64) -> f64 {
    if !(0.0..dur).contains(&t) {
        return 0.0;
    }
    let settle = 1.0 - f64::from(smoothstep((0.75 * dur) as f32, dur as f32, t as f32));
    let env = (-decay * t).exp() * settle;
    let w = TAU * freq * t;
    match kind {
        1 => env * w.sin(),
        2 => env * w.cos().abs(),
        _ => env * w.cos(),
    }
}

/// Bounce+: the layer bounces in at the clip's start (or out at its end) by the Bounce Position,
/// Scale, Rotation and Skew amounts, about the Anchor Point, with an optional fade and shutter.
pub fn bounce(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let kind = chv(e, "bounce_type");
    let timing = chv(e, "timing");
    let dur = f64::from(fv(e, "duration", cx)).max(1e-3);
    let freq = f64::from(fv(e, "frequency", cx));
    let decay = f64::from(fv(e, "decay", cx)).max(0.0);
    let len = cx.env.map_or(f64::INFINITY, |env| env.clip_seconds());
    let curve = |t: f64| -> f64 {
        let (a, b) = (bounce_curve(kind, t, dur, freq, decay), bounce_curve(kind, len - t, dur, freq, decay));
        match timing {
            0 => a,
            1 => b,
            _ => a + b,
        }
    };
    // opacity rises over the first fifth of Duration (falls over the last, for Out)
    let fade = |t: f64| -> f64 {
        let ramp = |s: f64| (s / (0.2 * dur)).clamp(0.0, 1.0);
        match timing {
            0 => ramp(t),
            1 => ramp(len - t),
            _ => ramp(t).min(ramp(len - t)),
        }
    };
    let k = cx.px_scale as f64;
    let pos = Vec2::new(f64::from(fv(e, "pos_x", cx)) * k, f64::from(fv(e, "pos_y", cx)) * k);
    let (sw, sh) = if bv(e, "uniform") {
        let s = f64::from(fv(e, "scale", cx)) / 100.0;
        (s, s)
    } else {
        (f64::from(fv(e, "scale_w", cx)) / 100.0, f64::from(fv(e, "scale_h", cx)) / 100.0)
    };
    let rot = f64::from(fv(e, "rotation", cx));
    let (sk, axis) = (f64::from(fv(e, "skew", cx)), f64::from(fv(e, "skew_axis", cx)));
    let anchor = pv(e, "anchor", cx, img);
    let fading = bv(e, "fade");
    let shutter_deg = f64::from(fv(e, "shutter", cx)).max(0.0);
    let at = |t: f64| (curve(t), if fading { fade(t) } else { 1.0 });
    let t0 = cx.seconds;
    let still = (0..5).all(|i| {
        let (c, o) = at(t0 + (i as f64 / 4.0 - 0.5) * shutter_deg / 360.0 / frame_rate(cx));
        c == 0.0 && o >= 1.0
    });
    if still {
        return;
    }
    let n = if shutter_deg > 0.0 { 7 } else { 1 };
    let fps = frame_rate(cx);
    shutter(img, n, |src, sub| {
        let (c, op) = at(t0 + sub * shutter_deg / 360.0 / fps);
        let m = Affine::translate(anchor.x + pos.x * c, anchor.y + pos.y * c)
            .then_apply(&Affine::rotate_deg(rot * c))
            .then_apply(&skew(sk * c, axis))
            .then_apply(&Affine::scale((1.0 + sw * c).max(1e-3), (1.0 + sh * c).max(1e-3)))
            .then_apply(&Affine::translate(-anchor.x, -anchor.y));
        let mut out = transformed(src, &m, EDGE_TRANSPARENT);
        if op < 1.0 {
            let op = op as f32;
            out.px.par_iter_mut().for_each(|v| *v *= op);
        }
        out
    });
}

// ------------------------------------------------------------------ Shake+

/// One axis of shake: a wave (amplitude, Hz, phase °) plus smooth random motion (amplitude, Hz).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Axis {
    wave: f64,
    wave_hz: f64,
    rand: f64,
    rand_hz: f64,
    phase: f64,
}

impl Axis {
    const fn new(wave: f64, wave_hz: f64, rand: f64, rand_hz: f64) -> Axis {
        Axis { wave, wave_hz, rand, rand_hz, phase: 0.0 }
    }
    fn at(&self, t: f64, ch: u64, seed: u64, amp: f64, freq: f64) -> f64 {
        let wave = self.wave * (TAU * self.wave_hz * freq * t + self.phase.to_radians()).sin();
        let r = self.rand_hz * freq;
        let rand = self.rand * (f64::from(noise1(t * r, ch, seed)) + 0.5 * f64::from(noise1(t * r * 2.0, ch + 50, seed))) * 1.2;
        (wave + rand) * amp
    }
}

/// How a shake preset moves in time beyond its axes.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    Smooth,
    /// A hit at the clip's start that dies away.
    Impact,
    /// Holds each random position for an eighth of a second.
    Stepped,
    /// Still, with short bursts of fast shake.
    Twitch,
}

/// X and Y in pixels (at the clip's full resolution), zoom in %, tilt in degrees.
fn shake_preset(i: u32) -> Option<([Axis; 4], Style)> {
    let a = Axis::new;
    Some(match i {
        1 => ([a(4.0, 0.4, 6.0, 1.5), a(3.0, 0.3, 5.0, 1.5), a(0.4, 0.2, 0.3, 1.0), a(0.3, 0.25, 0.4, 1.0)], Style::Smooth),
        2 => ([a(10.0, 0.15, 2.0, 0.5), a(6.0, 0.12, 1.0, 0.5), a(0.5, 0.1, 0.0, 0.0), a(0.6, 0.1, 0.1, 0.5)], Style::Smooth),
        3 => ([a(25.0, 0.05, 4.0, 0.2), a(15.0, 0.04, 3.0, 0.2), a(1.5, 0.03, 0.0, 0.0), a(0.5, 0.04, 0.0, 0.0)], Style::Smooth),
        4 => ([a(6.0, 1.0, 30.0, 9.0), a(6.0, 1.0, 25.0, 9.0), a(1.0, 1.0, 1.5, 6.0), a(0.5, 1.0, 1.5, 8.0)], Style::Smooth),
        5 => ([a(0.0, 0.0, 3.0, 3.0), a(18.0, 2.0, 4.0, 4.0), a(3.0, 2.0, 0.5, 4.0), a(0.0, 0.0, 0.3, 3.0)], Style::Smooth),
        6 => ([a(2.0, 0.5, 3.0, 2.0), a(2.0, 0.5, 3.0, 2.0), a(6.0, 1.0, 2.0, 3.0), a(0.3, 0.5, 0.3, 2.0)], Style::Smooth),
        7 => ([a(0.0, 0.0, 40.0, 12.0), a(0.0, 0.0, 40.0, 12.0), a(0.0, 0.0, 3.0, 8.0), a(0.0, 0.0, 2.0, 10.0)], Style::Impact),
        8 => ([a(30.0, 0.12, 10.0, 0.3), a(15.0, 0.18, 6.0, 0.3), a(2.0, 0.1, 0.0, 0.0), a(3.0, 0.09, 1.0, 0.3)], Style::Smooth),
        9 => ([a(8.0, 0.1, 0.0, 0.0), a(25.0, 0.12, 0.0, 0.0), a(1.0, 0.08, 0.0, 0.0), a(4.0, 0.1, 0.5, 0.3)], Style::Smooth),
        10 => ([a(0.0, 0.0, 20.0, 6.0), a(0.0, 0.0, 20.0, 6.0), a(0.0, 0.0, 1.0, 4.0), a(0.0, 0.0, 1.0, 5.0)], Style::Stepped),
        11 => ([a(0.0, 0.0, 10.0, 15.0), a(0.0, 0.0, 10.0, 15.0), a(0.0, 0.0, 0.5, 10.0), a(0.0, 0.0, 0.5, 12.0)], Style::Twitch),
        _ => return None,
    })
}

fn custom_axis(e: &EffectInstance, cx: &FxCtx, p: &str) -> Axis {
    let g = |s: &str| f64::from(fv(e, &format!("{p}_{s}"), cx));
    Axis { wave: g("wave_amp"), wave_hz: g("wave_freq"), rand: g("rand_amp"), rand_hz: g("rand_freq"), phase: g("phase") }
}

/// Shake+: a camera shake mixed from X, Y, Zoom and Tilt waves and random motion, or one of the
/// presets; optional RGB channel glitch, overscan, edge fill and motion blur.
pub fn shake(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (axes, style) = shake_preset(chv(e, "preset"))
        .unwrap_or_else(|| ([custom_axis(e, cx, "x"), custom_axis(e, cx, "y"), custom_axis(e, cx, "z"), custom_axis(e, cx, "t")], Style::Smooth));
    let amp = f64::from(fv(e, "amplitude", cx)) / 100.0;
    let freq = f64::from(fv(e, "frequency", cx)).max(0.0) / 100.0;
    let seed = fv(e, "seed", cx).max(0.0) as u64;
    let k = cx.px_scale as f64;
    let overscan = f64::from(fv(e, "zoom_cover", cx)) / 100.0;
    let edges = chv(e, "edges");
    let glitch = bv(e, "glitch");
    let rgb = [fv(e, "red_amp", cx), fv(e, "green_amp", cx), fv(e, "blue_amp", cx)].map(|v| f64::from(v) * k);
    let rgb_hz = f64::from(fv(e, "rgb_freq", cx));
    let rgb_random = f64::from(fv(e, "rgb_random", cx)) / 100.0;
    let fps = frame_rate(cx);
    let blur = if bv(e, "motion_blur") { f64::from(fv(e, "blur_length", cx)) / 100.0 } else { 0.0 };
    let gain = |t: f64| -> f64 {
        match style {
            Style::Impact => (-4.0 * t.max(0.0)).exp(),
            Style::Twitch => f64::from(smoothstep(0.35, 0.55, noise1(t * 1.3, 90, seed))),
            _ => 1.0,
        }
    };
    let time = |t: f64| if style == Style::Stepped { (t * 8.0).floor() / 8.0 } else { t };
    let c = Vec2::new(img.w as f64 / 2.0, img.h as f64 / 2.0);
    let matrix = |t: f64, extra: Vec2| -> Affine {
        let (g, tt) = (gain(t) * amp, time(t));
        let x = axes[0].at(tt, 0, seed, g, freq) * k + extra.x;
        let y = axes[1].at(tt, 1, seed, g, freq) * k + extra.y;
        let z = 1.0 + overscan + axes[2].at(tt, 2, seed, g, freq) / 100.0;
        let r = axes[3].at(tt, 3, seed, g, freq);
        Affine::translate(c.x + x, c.y + y)
            .then_apply(&Affine::rotate_deg(r))
            .then_apply(&Affine::scale(z.max(1e-3), z.max(1e-3)))
            .then_apply(&Affine::translate(-c.x, -c.y))
    };
    let channel_offset = |t: f64, ch: usize| -> Vec2 {
        let a = rgb[ch];
        if !glitch || a == 0.0 {
            return Vec2::ZERO;
        }
        let wave = (TAU * rgb_hz * t + ch as f64 * 2.1).sin();
        let rnd = f64::from(noise1(t * rgb_hz, 20 + ch as u64, seed));
        let v = (1.0 - rgb_random) * wave + rgb_random * rnd * 1.5;
        let rv = f64::from(noise1(t * rgb_hz, 30 + ch as u64, seed));
        Vec2::new(v * a, rv * a * 0.35)
    };
    let t0 = cx.seconds;
    let n = if blur > 0.0 { 6 } else { 1 };
    shutter(img, n, |src, sub| {
        let t = t0 + sub * blur / fps;
        if !glitch {
            return transformed(src, &matrix(t, Vec2::ZERO), edges);
        }
        let parts: Vec<Image> = (0..3).map(|ch| transformed(src, &matrix(t, channel_offset(t, ch)), edges)).collect();
        let mut out = parts[1].clone();
        out.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
            let (r, b) = (&parts[0].px[i * 4..i * 4 + 4], &parts[2].px[i * 4..i * 4 + 4]);
            p[0] = r[0];
            p[2] = b[2];
            p[3] = p[3].max(r[3]).max(b[3]);
        });
        out
    });
}

// ------------------------------------------------------------------ Glow+

/// The glow's settings after its preset.
#[derive(Clone, Copy, Debug)]
struct GlowCfg {
    source: u32,
    threshold: f32,
    softness: f32,
    radius: f32,
    intensity: f32,
    color_source: u32,
    saturation: f32,
    hot_core: f32,
    streaks: u32,
    streak_len: f32,
    chroma: f32,
    pulse: f32,
    pulse_depth: f32,
    flicker: bool,
    boil: bool,
    behind: bool,
    blend: u32,
}

fn glow_cfg(e: &EffectInstance, cx: &FxCtx) -> GlowCfg {
    let k = cx.px_scale;
    let mut g = GlowCfg {
        source: chv(e, "source"),
        threshold: fv(e, "threshold", cx) / 100.0,
        softness: fv(e, "softness", cx) / 100.0,
        radius: fv(e, "radius", cx) * k,
        intensity: fv(e, "intensity", cx) / 100.0,
        color_source: chv(e, "color_source"),
        saturation: fv(e, "saturation", cx) / 100.0,
        hot_core: fv(e, "hot_core", cx) / 100.0,
        streaks: [0, 2, 4, 6, 8][chv(e, "streaks").min(4) as usize],
        streak_len: fv(e, "streak_len", cx) * k,
        chroma: fv(e, "chroma", cx) * k,
        pulse: fv(e, "pulse", cx),
        pulse_depth: fv(e, "pulse_depth", cx) / 100.0,
        flicker: false,
        boil: false,
        behind: bv(e, "behind"),
        blend: chv(e, "blend"),
    };
    // presets set the glow's character; Radius and Intensity still scale them
    match chv(e, "preset") {
        1 => (g.threshold, g.softness, g.hot_core) = (0.55, 0.5, 0.0),
        2 => {
            (g.threshold, g.softness, g.color_source, g.hot_core, g.flicker) = (0.4, 0.2, 1, 0.6, true);
            g.radius *= 0.6;
            g.intensity *= 1.8;
        }
        3 => {
            (g.source, g.color_source, g.boil, g.behind) = (1, 2, true, true);
            g.radius *= 1.5;
            g.intensity *= 1.5;
        }
        4 => {
            (g.threshold, g.softness, g.hot_core, g.streaks) = (0.85, 0.1, 0.8, 2);
            g.radius *= 0.5;
            g.intensity *= 2.5;
            g.streak_len *= 0.6;
        }
        5 => {
            (g.threshold, g.softness, g.saturation, g.blend) = (0.3, 0.7, 0.7, 1);
            g.radius *= 2.0;
            g.intensity *= 0.6;
        }
        6 => {
            (g.threshold, g.hot_core, g.color_source) = (0.7, 1.0, 2);
            g.radius *= 0.8;
            g.intensity *= 1.4;
        }
        7 => {
            (g.threshold, g.streaks) = (0.8, 4);
            g.intensity *= 1.2;
        }
        _ => {}
    }
    g
}

/// How much of each pixel feeds the glow (0..1), before blurring.
fn glow_mask(img: &Image, e: &EffectInstance, cx: &FxCtx, g: &GlowCfg) -> Vec<f32> {
    let key = lin(cv(e, "key_color", cx));
    let tol = (fv(e, "tolerance", cx) / 100.0).max(1e-3);
    let invert = bv(e, "invert");
    let (lo, hi) = ((g.threshold - g.softness * 0.5).max(0.0), (g.threshold + g.softness * 0.5).max(1e-3));
    img.px
        .par_chunks(4)
        .map(|p| {
            let a = p[3];
            let un = if a > 1e-6 { [p[0] / a, p[1] / a, p[2] / a] } else { [0.0; 3] };
            let m = match g.source {
                1 => a,
                2 => {
                    let d = ((un[0] - key[0]).powi(2) + (un[1] - key[1]).powi(2) + (un[2] - key[2]).powi(2)).sqrt();
                    (1.0 - smoothstep(tol * 0.5, tol, d)) * a
                }
                _ => {
                    let l = filmcraft_color::linear_to_srgb(luma(un).clamp(0.0, 1.0));
                    smoothstep(lo, hi.max(lo + 1e-3), l) * a
                }
            };
            if invert { a - m } else { m }
        })
        .collect()
}

/// Glow+: a bloom from the bright parts (or alpha, or a keyed colour) with colour, gradient, hot
/// core, streaks, chromatic fringes, pulse, inner glow and outline, composited by Add, Screen or
/// Lighten.
pub fn glow(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let g = glow_cfg(e, cx);
    let (w, h) = (img.w, img.h);
    let mut mask = glow_mask(img, e, cx, &g);
    let t = cx.seconds;
    if g.boil {
        // an animated, ragged edge for the aura
        let s = (g.radius * 0.35).max(2.0);
        mask.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, m) in row.iter_mut().enumerate() {
                let n = fbm(x as f32 / s, y as f32 / s, t as f32 * 1.5, 3.0, 11);
                *m *= (0.75 + 0.6 * n).clamp(0.0, 1.5);
            }
        });
    }
    let custom = lin(cv(e, "color", cx));
    let mut src = Image::new(w, h);
    src.px.par_chunks_mut(4).zip(img.px.par_chunks(4)).zip(mask.par_iter()).for_each(|((o, p), &m)| {
        let c = match g.color_source {
            1 | 2 => [custom[0] * m, custom[1] * m, custom[2] * m],
            _ => {
                let a = p[3].max(1e-6);
                [p[0] / a * m, p[1] / a * m, p[2] / a * m]
            }
        };
        o.copy_from_slice(&[c[0], c[1], c[2], m]);
    });
    // a soft core plus a wide falloff
    let mut glow = Image::new(w, h);
    for (frac, weight) in [(0.2_f32, 0.45_f32), (0.5, 0.35), (1.0, 0.3)] {
        let mut part = src.clone();
        crate::effects::gaussian(&mut part, (g.radius * frac * 0.5).max(0.5), (g.radius * frac * 0.5).max(0.5), false);
        glow.px.par_iter_mut().zip(part.px.par_iter()).for_each(|(o, v)| *o += v * weight);
    }
    if g.streaks > 0 && g.streak_len > 1.0 {
        let k = fv(e, "streak_int", cx) / 100.0;
        let angle = f64::from(fv(e, "streak_angle", cx));
        let s = streaks(&src, g.streaks, g.streak_len, angle);
        glow.px.par_iter_mut().zip(s.px.par_iter()).for_each(|(o, v)| *o += v * k);
    }
    if g.color_source == 2 {
        let (inner, outer) = (lin(cv(e, "grad_inner", cx)), lin(cv(e, "grad_outer", cx)));
        glow.px.par_chunks_mut(4).for_each(|p| {
            let i = p[3].clamp(0.0, 1.0);
            let f = i.sqrt();
            for c in 0..3 {
                p[c] = (outer[c] + (inner[c] - outer[c]) * f) * i;
            }
        });
    }
    if g.chroma > 0.05 {
        let src = glow.clone();
        let d = g.chroma;
        glow.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                row[x * 4] = src.sample_bilinear(fx - d, fy)[0];
                row[x * 4 + 2] = src.sample_bilinear(fx + d, fy)[2];
            }
        });
    }
    let sat = g.saturation;
    let hot = g.hot_core;
    let mut gain = g.intensity;
    if g.pulse > 0.0 {
        gain *= 1.0 - g.pulse_depth * (0.5 + 0.5 * (TAU * f64::from(g.pulse) * t).sin() as f32);
    }
    if g.flicker {
        // a neon tube's uneven buzz
        gain *= 0.85 + 0.15 * noise1(t * 9.0, 70, 3).abs() + 0.08 * noise1(t * 31.0, 71, 3);
    }
    glow.px.par_chunks_mut(4).for_each(|p| {
        let l = luma([p[0], p[1], p[2]]);
        for c in 0..3 {
            let v = l + (p[c] - l) * sat;
            p[c] = (v + (l.min(1.0) - v) * hot * l.min(1.0)).max(0.0) * gain;
        }
    });
    let alpha: Vec<f32> = img.px.par_chunks(4).map(|p| p[3]).collect();
    if bv(e, "inner") {
        let depth = (fv(e, "inner_depth", cx) * cx.px_scale).max(0.5);
        let k = fv(e, "inner_int", cx) / 100.0;
        let col = lin(cv(e, "inner_color", cx));
        let outside: Vec<f32> = alpha.iter().map(|a| 1.0 - a).collect();
        let spread = blur_plane(&outside, w, h, depth * 0.5);
        glow.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
            let v = (spread[i] * 2.0).min(1.0) * alpha[i] * k;
            for c in 0..3 {
                p[c] += col[c] * v;
            }
        });
    }
    let outline = if bv(e, "outline") {
        let width = (fv(e, "outline_w", cx) * cx.px_scale).max(0.5);
        let dist = fv(e, "outline_d", cx) * cx.px_scale;
        let soft = fv(e, "outline_soft", cx) * cx.px_scale;
        let op = fv(e, "outline_op", cx) / 100.0;
        Some(outline_ring(&alpha, w, h, dist, width, soft).into_iter().map(|v| v * op).collect::<Vec<f32>>())
    } else {
        None
    };
    let line = lin(cv(e, "color", cx));
    let protect = bv(e, "protect");
    let behind = g.behind;
    let blend = g.blend;
    img.px.par_chunks_mut(4).enumerate().for_each(|(i, p)| {
        let q = &glow.px[i * 4..i * 4 + 4];
        let cover = if behind { 1.0 - p[3] } else { 1.0 };
        let mut add = [q[0] * cover, q[1] * cover, q[2] * cover];
        if let Some(ring) = &outline {
            for c in 0..3 {
                add[c] += line[c] * ring[i] * (1.0 - p[3]);
            }
        }
        let mut lift = 0.0_f32;
        for c in 0..3 {
            let base = p[c];
            let v = match blend {
                0 => base + add[c],
                2 => base.max(add[c]),
                _ => base + add[c] - base.min(1.0) * add[c].min(1.0),
            };
            p[c] = if protect { soft_clip(v) } else { v };
            lift = lift.max(add[c]);
        }
        p[3] = (p[3] + lift.min(1.0) * (1.0 - p[3])).min(1.0);
        if let Some(ring) = &outline {
            p[3] = p[3].max(ring[i].min(1.0));
        }
    });
}

/// Values above 0.8 roll off towards 1 instead of clipping.
fn soft_clip(v: f32) -> f32 {
    if v <= 0.8 { v } else { 0.8 + 0.2 * (1.0 - (-(v - 0.8) / 0.2).exp()) }
}

/// A band `width` wide, `dist` outside the alpha edge, softened by `soft` (0..1 per pixel).
fn outline_ring(alpha: &[f32], w: usize, h: usize, dist: f32, width: f32, soft: f32) -> Vec<f32> {
    // a blurred alpha read at 0.5 grows the shape by about the blur's spread; two growths make the band
    let grow = |r: f32| -> Vec<f32> {
        if r <= 0.3 {
            return alpha.to_vec();
        }
        blur_plane(alpha, w, h, r * 0.5).into_iter().map(|v| smoothstep(0.02, 0.12, v)).collect()
    };
    let (inner, outer) = (grow(dist), grow(dist + width));
    let band: Vec<f32> = outer.iter().zip(&inner).map(|(o, i)| (o - i).clamp(0.0, 1.0)).collect();
    if soft > 0.3 { blur_plane(&band, w, h, soft * 0.5) } else { band }
}

/// Light smeared along `n` directions (n/2 axes through `angle`), fading with distance.
fn streaks(src: &Image, n: u32, len: f32, angle: f64) -> Image {
    let (w, h) = (src.w, src.h);
    let axes = (n / 2).max(1);
    let samples = 24;
    let mut out = Image::new(w, h);
    out.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut acc = [0.0_f32; 4];
            for a in 0..axes {
                let th = (angle + 180.0 * f64::from(a) / f64::from(axes)).to_radians();
                let (dx, dy) = (th.cos() as f32, th.sin() as f32);
                for s in 1..=samples {
                    let d = len * s as f32 / samples as f32;
                    let wgt = (-3.0 * s as f32 / samples as f32).exp() / samples as f32 * 1.5;
                    for sign in [-1.0_f32, 1.0] {
                        let p = src.sample_bilinear(x as f32 + 0.5 + dx * d * sign, y as f32 + 0.5 + dy * d * sign);
                        for c in 0..4 {
                            acc[c] += p[c] * wgt;
                        }
                    }
                }
            }
            row[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
    });
    out
}

// ------------------------------------------------------------------ Displace+

fn channel(p: [f32; 4], which: u32) -> f32 {
    let a = p[3];
    let un = |v: f32| if a > 1e-6 { v / a } else { 0.0 };
    match which {
        0 => filmcraft_color::linear_to_srgb(un(p[0]).clamp(0.0, 1.0)),
        1 => filmcraft_color::linear_to_srgb(un(p[1]).clamp(0.0, 1.0)),
        2 => filmcraft_color::linear_to_srgb(un(p[2]).clamp(0.0, 1.0)),
        3 => a,
        _ => filmcraft_color::linear_to_srgb(luma([un(p[0]), un(p[1]), un(p[2])]).clamp(0.0, 1.0)),
    }
}

/// Displace+: pixels move by a map: another track's picture (channels, fit, offset, scroll and
/// smoothing) or a built-in animated map (heat haze, water ripple, frosted glass, glitch bands,
/// or the layer's own picture), up to the Max displacement, with an edge fill.
pub fn displace(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let k = cx.px_scale;
    let (mh, mv) = (fv(e, "max_h", cx) * k, fv(e, "max_v", cx) * k);
    if mh.abs() < 1e-4 && mv.abs() < 1e-4 {
        return;
    }
    let edges = chv(e, "edges");
    let size = (fv(e, "size", cx) * k).max(1.0);
    let speed = fv(e, "speed", cx);
    let seed = fv(e, "seed", cx).max(0.0) as u64;
    let t = cx.seconds as f32;
    let (w, h) = (img.w, img.h);
    match chv(e, "mode") {
        0 => {
            let idx = chv(e, "map") as usize;
            let Some(env) = cx.env.filter(|_| idx > 0) else { return };
            let Some(mut map) = env.track(idx - 1) else { return };
            let smooth = fv(e, "map_smooth", cx) * k;
            if smooth > 0.3 {
                crate::effects::gaussian(&mut map, smooth * 0.5, smooth * 0.5, true);
            }
            let to_out = env.layer_to_output();
            let (ch_h, ch_v) = (chv(e, "map_h"), chv(e, "map_v"));
            let fit = chv(e, "map_fit");
            let off = (fv(e, "map_off_x", cx) * k + fv(e, "map_scroll_x", cx) * k * t, fv(e, "map_off_y", cx) * k + fv(e, "map_scroll_y", cx) * k * t);
            let (ow, oh) = (map.w as f32, map.h as f32);
            warp_edges(img, edges, |x, y| {
                let o = to_out.apply(Vec2::new(f64::from(x), f64::from(y)));
                let (mut u, mut v) = (o.x as f32 - off.0, o.y as f32 - off.1);
                if fit == 2 {
                    (u, v) = (u.rem_euclid(ow), v.rem_euclid(oh));
                }
                let p = if fit == 1 { map.sample_bilinear(u, v) } else { map.sample_bilinear_clamped(u, v) };
                let (dh, dv) = if p[3] <= 0.0 && fit == 1 { (0.5, 0.5) } else { (channel(p, ch_h), channel(p, ch_v)) };
                (x - (dh - 0.5) * 2.0 * mh, y - (dv - 0.5) * 2.0 * mv)
            });
        }
        1 => warp_edges(img, edges, |x, y| {
            // rising shimmer, stronger towards the top
            let (u, v) = (x / size, y / size + t * speed);
            let lift = 0.4 + 0.6 * (1.0 - y / h as f32);
            (x + fbm(u, v, t * 0.4, 3.0, seed) * mh * lift, y + fbm(u + 19.1, v, t * 0.4, 3.0, seed + 1) * mv * lift)
        }),
        2 => warp_edges(img, edges, |x, y| {
            let ph = t * speed * std::f32::consts::TAU;
            let (u, v) = (x / size * std::f32::consts::TAU, y / size * std::f32::consts::TAU);
            let dx = (v + ph).sin() * 0.7 + (u * 0.37 + v * 0.61 + ph * 1.3).sin() * 0.3;
            let dy = (u + ph * 0.8).sin() * 0.7 + (u * 0.53 - v * 0.29 + ph * 1.1).sin() * 0.3;
            (x + dx * mh, y + dy * mv)
        }),
        3 => {
            let cell = (size / 30.0).max(1.0);
            warp_edges(img, edges, |x, y| {
                let (cx_, cy_) = ((x / cell) as i64, (y / cell) as i64);
                let rx = hash01(cx_, cy_, 0, seed) * 2.0 - 1.0;
                let ry = hash01(cx_, cy_, 1, seed) * 2.0 - 1.0;
                (x + rx * mh, y + ry * mv)
            })
        }
        4 => {
            // bands that jump sideways now and then
            let band = (size / 4.0).max(2.0);
            let step = (t * speed.max(0.01) * 6.0).floor() as i64;
            warp_edges(img, edges, |x, y| {
                let b = (y / band) as i64;
                let on = hash01(b, step, 2, seed) > 0.7;
                if !on {
                    return (x, y);
                }
                let dx = (hash01(b, step, 3, seed) * 2.0 - 1.0) * mh;
                let dy = (hash01(b, step, 4, seed) * 2.0 - 1.0) * mv * 0.2;
                (x + dx, y + dy)
            })
        }
        _ => {
            // the picture's own soft luminance pushes it about, like liquid
            let lum: Vec<f32> = img.px.par_chunks(4).map(|p| channel([p[0], p[1], p[2], p[3]], 4)).collect();
            let soft = blur_plane(&lum, w, h, size * 0.25);
            let at = |x: f32, y: f32| soft[(y.clamp(0.0, h as f32 - 1.0) as usize) * w + x.clamp(0.0, w as f32 - 1.0) as usize];
            let ph = (t * speed).sin() * 0.5 + 1.0;
            warp_edges(img, edges, |x, y| {
                let gx = at(x + 1.0, y) - at(x - 1.0, y);
                let gy = at(x, y + 1.0) - at(x, y - 1.0);
                (x - gx * mh * 8.0 * ph, y - gy * mv * 8.0 * ph)
            })
        }
    }
}

// ------------------------------------------------------------------ Turbulence+

/// (amount px, size px, complexity, speed, timing, poses, animation fps) for a preset.
fn turbulence_preset(i: u32) -> Option<(f32, f32, f32, f32, u32, f32, f32)> {
    Some(match i {
        1 => (2.5, 6.0, 1.0, 1.0, 3, 3.0, 8.0),
        2 => (4.0, 12.0, 2.0, 1.0, 1, 3.0, 12.0),
        3 => (3.0, 20.0, 2.0, 1.0, 3, 4.0, 6.0),
        4 => (25.0, 250.0, 1.0, 1.5, 0, 3.0, 12.0),
        5 => (6.0, 40.0, 3.0, 2.0, 0, 3.0, 12.0),
        6 => (10.0, 120.0, 1.0, 0.8, 0, 3.0, 12.0),
        7 => (12.0, 80.0, 1.0, 1.0, 2, 3.0, 12.0),
        _ => return None,
    })
}

/// Turbulence+: a noise warp for boiling lines, sketchy jitter, hand-drawn loops, jelly wobble,
/// haze or ripples; smooth or held on 2s/4s or cycling a few poses, pinned at the edges if asked.
pub fn turbulence(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    const DEFAULT_AMOUNT: f32 = 6.0;
    const DEFAULT_SIZE: f32 = 40.0;
    let k = cx.px_scale;
    let (amount_in, size_in) = (fv(e, "amount", cx), fv(e, "size", cx));
    let (amount, size, cplx, speed, timing, poses, anim_fps) = match turbulence_preset(chv(e, "preset")) {
        // the sliders scale a preset (at their defaults it is the preset as designed)
        Some((a, s, c, sp, ti, po, fps)) => (a * amount_in / DEFAULT_AMOUNT, s * size_in / DEFAULT_SIZE, c, sp * fv(e, "speed", cx), ti, po, fps),
        None => (amount_in, size_in, fv(e, "complexity", cx), fv(e, "speed", cx), chv(e, "timing"), fv(e, "poses", cx), fv(e, "frame_rate", cx)),
    };
    let amount = amount * k;
    if amount.abs() < 1e-4 {
        return;
    }
    let size = (size * k).max(0.5);
    let t = cx.seconds;
    let fps = frame_rate(cx);
    let tau = match timing {
        1 => (t * fps / 2.0).floor() * 2.0 / fps * f64::from(speed),
        2 => (t * fps / 4.0).floor() * 4.0 / fps * f64::from(speed),
        3 => {
            let pose = (t * f64::from(anim_fps.max(0.1))).floor().rem_euclid(f64::from(poses.max(2.0).round()));
            pose * 3.71
        }
        _ => t * f64::from(speed),
    } as f32
        + fv(e, "evolution", cx) / 360.0;
    let seed = fv(e, "seed", cx).max(0.0) as u64;
    let (w, h) = (img.w as f32, img.h as f32);
    let off = pv(e, "offset", cx, img);
    let (ox, oy) = ((off.x as f32 - w / 2.0) / size, (off.y as f32 - h / 2.0) / size);
    let dir = chv(e, "direction");
    let pin = chv(e, "pinning");
    let edges = chv(e, "edges");
    let fall = size.max(8.0);
    warp_edges(img, edges, |x, y| {
        let (u, v) = (x / size + ox, y / size + oy);
        let mut dx = fbm(u, v, tau, cplx, seed) * amount;
        let mut dy = fbm(u + 31.7, v - 17.3, tau, cplx, seed + 1) * amount;
        match dir {
            1 => dy = 0.0,
            2 => dx = 0.0,
            _ => {}
        }
        let lr = smoothstep(0.0, fall, x.min(w - x));
        let tb = smoothstep(0.0, fall, y.min(h - y));
        let keep = match pin {
            1 => lr * tb,
            2 => lr,
            3 => tb,
            _ => 1.0,
        };
        (x + dx * keep, y + dy * keep)
    });
}

// ------------------------------------------------------------------ GPU-evaluated parameter structs

/// Evaluated multi-sample inverse affine warp used on GPU by `fc_bounce` and `fc_shake`.
/// Each sample is `(inv_affine [a, c, e, b, d, f], opacity_weight)`.
/// When `glitch_rgb` is true, samples come in triples `(R, G, B)` per shutter subframe.
#[derive(Clone, Debug, PartialEq)]
pub struct CraftShutterAffine {
    pub samples: Vec<([f32; 6], f32)>,
    pub glitch_rgb: bool,
    pub edges: u32,
}

impl CraftShutterAffine {
    pub fn from_bounce(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<Self> {
        let kind = chv(e, "bounce_type");
        let timing = chv(e, "timing");
        let dur = f64::from(fv(e, "duration", cx)).max(1e-3);
        let freq = f64::from(fv(e, "frequency", cx));
        let decay = f64::from(fv(e, "decay", cx)).max(0.0);
        let len = cx.env.map_or(f64::INFINITY, |env| env.clip_seconds());
        if timing != 0 && !len.is_finite() {
            return None;
        }
        let curve = |t: f64| -> f64 {
            let (a, b) = (bounce_curve(kind, t, dur, freq, decay), bounce_curve(kind, len - t, dur, freq, decay));
            match timing {
                0 => a,
                1 => b,
                _ => a + b,
            }
        };
        let fade = |t: f64| -> f64 {
            let ramp = |s: f64| (s / (0.2 * dur)).clamp(0.0, 1.0);
            match timing {
                0 => ramp(t),
                1 => ramp(len - t),
                _ => ramp(t).min(ramp(len - t)),
            }
        };
        let k = cx.px_scale as f64;
        let pos = Vec2::new(f64::from(fv(e, "pos_x", cx)) * k, f64::from(fv(e, "pos_y", cx)) * k);
        let (sw, sh) = if bv(e, "uniform") {
            let s = f64::from(fv(e, "scale", cx)) / 100.0;
            (s, s)
        } else {
            (f64::from(fv(e, "scale_w", cx)) / 100.0, f64::from(fv(e, "scale_h", cx)) / 100.0)
        };
        let rot = f64::from(fv(e, "rotation", cx));
        let (sk, axis) = (f64::from(fv(e, "skew", cx)), f64::from(fv(e, "skew_axis", cx)));
        let anchor = super::pv_wh(e, "anchor", cx, w, h);
        let fading = bv(e, "fade");
        let shutter_deg = f64::from(fv(e, "shutter", cx)).max(0.0);
        let at = |t: f64| (curve(t), if fading { fade(t) } else { 1.0 });
        let t0 = cx.seconds;
        let fps = frame_rate(cx);
        let still = (0..5).all(|i| {
            let (c, o) = at(t0 + (i as f64 / 4.0 - 0.5) * shutter_deg / 360.0 / fps);
            c == 0.0 && o >= 1.0
        });
        if still {
            return Some(Self { samples: Vec::new(), glitch_rgb: false, edges: EDGE_TRANSPARENT });
        }
        let n = if shutter_deg > 0.0 { 7 } else { 1 };
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let sub = if n <= 1 { 0.0 } else { i as f64 / (n - 1) as f64 - 0.5 };
            let (c, op) = at(t0 + sub * shutter_deg / 360.0 / fps);
            let m = Affine::translate(anchor.x + pos.x * c, anchor.y + pos.y * c)
                .then_apply(&Affine::rotate_deg(rot * c))
                .then_apply(&skew(sk * c, axis))
                .then_apply(&Affine::scale((1.0 + sw * c).max(1e-3), (1.0 + sh * c).max(1e-3)))
                .then_apply(&Affine::translate(-anchor.x, -anchor.y));
            let inv = m.inverse()?;
            samples.push(([inv.a as f32, inv.c as f32, inv.e as f32, inv.b as f32, inv.d as f32, inv.f as f32], op as f32));
        }
        Some(Self { samples, glitch_rgb: false, edges: EDGE_TRANSPARENT })
    }

    pub fn from_shake(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<Self> {
        let (axes, style) = shake_preset(chv(e, "preset"))
            .unwrap_or_else(|| ([custom_axis(e, cx, "x"), custom_axis(e, cx, "y"), custom_axis(e, cx, "z"), custom_axis(e, cx, "t")], Style::Smooth));
        let amp = f64::from(fv(e, "amplitude", cx)) / 100.0;
        let freq = f64::from(fv(e, "frequency", cx)).max(0.0) / 100.0;
        let seed = fv(e, "seed", cx).max(0.0) as u64;
        let k = cx.px_scale as f64;
        let overscan = f64::from(fv(e, "zoom_cover", cx)) / 100.0;
        let edges = chv(e, "edges");
        let glitch = bv(e, "glitch");
        let rgb = [fv(e, "red_amp", cx), fv(e, "green_amp", cx), fv(e, "blue_amp", cx)].map(|v| f64::from(v) * k);
        let rgb_hz = f64::from(fv(e, "rgb_freq", cx));
        let rgb_random = f64::from(fv(e, "rgb_random", cx)) / 100.0;
        let fps = frame_rate(cx);
        let blur = if bv(e, "motion_blur") { f64::from(fv(e, "blur_length", cx)) / 100.0 } else { 0.0 };
        let gain = |t: f64| -> f64 {
            match style {
                Style::Impact => (-4.0 * t.max(0.0)).exp(),
                Style::Twitch => f64::from(smoothstep(0.35, 0.55, noise1(t * 1.3, 90, seed))),
                _ => 1.0,
            }
        };
        let time = |t: f64| if style == Style::Stepped { (t * 8.0).floor() / 8.0 } else { t };
        let c = Vec2::new(w as f64 / 2.0, h as f64 / 2.0);
        let matrix = |t: f64, extra: Vec2| -> Affine {
            let (g, tt) = (gain(t) * amp, time(t));
            let x = axes[0].at(tt, 0, seed, g, freq) * k + extra.x;
            let y = axes[1].at(tt, 1, seed, g, freq) * k + extra.y;
            let z = 1.0 + overscan + axes[2].at(tt, 2, seed, g, freq) / 100.0;
            let r = axes[3].at(tt, 3, seed, g, freq);
            Affine::translate(c.x + x, c.y + y)
                .then_apply(&Affine::rotate_deg(r))
                .then_apply(&Affine::scale(z.max(1e-3), z.max(1e-3)))
                .then_apply(&Affine::translate(-c.x, -c.y))
        };
        let channel_offset = |t: f64, ch: usize| -> Vec2 {
            let a = rgb[ch];
            if !glitch || a == 0.0 {
                return Vec2::ZERO;
            }
            let wave = (TAU * rgb_hz * t + ch as f64 * 2.1).sin();
            let rnd = f64::from(noise1(t * rgb_hz, 20 + ch as u64, seed));
            let v = (1.0 - rgb_random) * wave + rgb_random * rnd * 1.5;
            let rv = f64::from(noise1(t * rgb_hz, 30 + ch as u64, seed));
            Vec2::new(v * a, rv * a * 0.35)
        };
        let t0 = cx.seconds;
        let n = if blur > 0.0 { 6 } else { 1 };
        let mut samples = Vec::with_capacity(if glitch { n * 3 } else { n });
        for i in 0..n {
            let sub = if n <= 1 { 0.0 } else { i as f64 / (n - 1) as f64 - 0.5 };
            let t = t0 + sub * blur / fps;
            if !glitch {
                let inv = matrix(t, Vec2::ZERO).inverse()?;
                samples.push(([inv.a as f32, inv.c as f32, inv.e as f32, inv.b as f32, inv.d as f32, inv.f as f32], 1.0));
            } else {
                for ch in 0..3 {
                    let inv = matrix(t, channel_offset(t, ch)).inverse()?;
                    samples.push(([inv.a as f32, inv.c as f32, inv.e as f32, inv.b as f32, inv.d as f32, inv.f as f32], 1.0));
                }
            }
        }
        Some(Self { samples, glitch_rgb: glitch, edges })
    }

    pub fn apply(&self, img: &mut Image) {
        if self.samples.is_empty() {
            return;
        }
        let src = img.clone();
        let w = img.w;
        let edges = self.edges;
        if !self.glitch_rgb {
            let inv_n = 1.0 / self.samples.len() as f32;
            img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let py = y as f32 + 0.5;
                for x in 0..w {
                    let px = x as f32 + 0.5;
                    let mut acc = [0.0_f32; 4];
                    for &(m, op) in &self.samples {
                        let u = m[0] * px + m[1] * py + m[2];
                        let v = m[3] * px + m[4] * py + m[5];
                        let s = fetch(&src, u, v, edges);
                        for c in 0..4 {
                            acc[c] += s[c] * op;
                        }
                    }
                    for c in 0..4 {
                        row[x * 4 + c] = acc[c] * inv_n;
                    }
                }
            });
        } else {
            let subframes = (self.samples.len() / 3).max(1);
            let inv_n = 1.0 / subframes as f32;
            img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                let py = y as f32 + 0.5;
                for x in 0..w {
                    let px = x as f32 + 0.5;
                    let mut acc = [0.0_f32; 4];
                    for s_idx in 0..subframes {
                        let mr = self.samples[s_idx * 3].0;
                        let mg = self.samples[s_idx * 3 + 1].0;
                        let mb = self.samples[s_idx * 3 + 2].0;
                        let sr = fetch(&src, mr[0] * px + mr[1] * py + mr[2], mr[3] * px + mr[4] * py + mr[5], edges);
                        let sg = fetch(&src, mg[0] * px + mg[1] * py + mg[2], mg[3] * px + mg[4] * py + mg[5], edges);
                        let sb = fetch(&src, mb[0] * px + mb[1] * py + mb[2], mb[3] * px + mb[4] * py + mb[5], edges);
                        acc[0] += sr[0];
                        acc[1] += sg[1];
                        acc[2] += sb[2];
                        acc[3] += sg[3].max(sr[3]).max(sb[3]);
                    }
                    for c in 0..4 {
                        row[x * 4 + c] = acc[c] * inv_n;
                    }
                }
            });
        }
    }
}

/// Evaluated parameters for `fc_turbulence` on GPU & CPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CraftTurbulence {
    pub amount: f32,
    pub size: f32,
    pub cplx: f32,
    pub tau: f32,
    pub seed: u64,
    pub ox: f32,
    pub oy: f32,
    pub dir: u32,
    pub pin: u32,
    pub edges: u32,
}

impl CraftTurbulence {
    pub fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<Self> {
        const DEFAULT_AMOUNT: f32 = 6.0;
        const DEFAULT_SIZE: f32 = 40.0;
        let k = cx.px_scale;
        let (amount_in, size_in) = (fv(e, "amount", cx), fv(e, "size", cx));
        let (amount, size, cplx, speed, timing, poses, anim_fps) = match turbulence_preset(chv(e, "preset")) {
            Some((a, s, c, sp, ti, po, fps)) => (a * amount_in / DEFAULT_AMOUNT, s * size_in / DEFAULT_SIZE, c, sp * fv(e, "speed", cx), ti, po, fps),
            None => (amount_in, size_in, fv(e, "complexity", cx), fv(e, "speed", cx), chv(e, "timing"), fv(e, "poses", cx), fv(e, "frame_rate", cx)),
        };
        let amount = amount * k;
        let size = (size * k).max(0.5);
        let t = cx.seconds;
        let fps = frame_rate(cx);
        let tau = match timing {
            1 => (t * fps / 2.0).floor() * 2.0 / fps * f64::from(speed),
            2 => (t * fps / 4.0).floor() * 4.0 / fps * f64::from(speed),
            3 => {
                let pose = (t * f64::from(anim_fps.max(0.1))).floor().rem_euclid(f64::from(poses.max(2.0).round()));
                pose * 3.71
            }
            _ => t * f64::from(speed),
        } as f32
            + fv(e, "evolution", cx) / 360.0;
        let seed = fv(e, "seed", cx).max(0.0) as u64;
        let off = super::pv_wh(e, "offset", cx, w, h);
        let (ox, oy) = ((off.x as f32 - w as f32 / 2.0) / size, (off.y as f32 - h as f32 / 2.0) / size);
        Some(Self { amount, size, cplx, tau, seed, ox, oy, dir: chv(e, "direction"), pin: chv(e, "pinning"), edges: chv(e, "edges") })
    }

    pub fn apply(&self, img: &mut Image) {
        if self.amount.abs() < 1e-4 {
            return;
        }
        let (w, h) = (img.w as f32, img.h as f32);
        let fall = self.size.max(8.0);
        warp_edges(img, self.edges, |x, y| {
            let (u, v) = (x / self.size + self.ox, y / self.size + self.oy);
            let mut dx = fbm(u, v, self.tau, self.cplx, self.seed) * self.amount;
            let mut dy = fbm(u + 31.7, v - 17.3, self.tau, self.cplx, self.seed + 1) * self.amount;
            match self.dir {
                1 => dy = 0.0,
                2 => dx = 0.0,
                _ => {}
            }
            let lr = smoothstep(0.0, fall, x.min(w - x));
            let tb = smoothstep(0.0, fall, y.min(h - y));
            let keep = match self.pin {
                1 => lr * tb,
                2 => lr,
                3 => tb,
                _ => 1.0,
            };
            (x + dx * keep, y + dy * keep)
        });
    }
}

/// Evaluated procedural modes (1..=4) of `fc_displace` for GPU & CPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CraftDisplace {
    pub mode: u32,
    pub mh: f32,
    pub mv: f32,
    pub size: f32,
    pub speed: f32,
    pub t: f32,
    pub seed: u64,
    pub edges: u32,
}

impl CraftDisplace {
    pub fn from_effect(e: &EffectInstance, cx: &FxCtx) -> Option<Self> {
        let mode = chv(e, "mode");
        if !matches!(mode, 1..=4) {
            return None;
        }
        let k = cx.px_scale;
        let (mh, mv) = (fv(e, "max_h", cx) * k, fv(e, "max_v", cx) * k);
        Some(Self {
            mode,
            mh,
            mv,
            size: (fv(e, "size", cx) * k).max(1.0),
            speed: fv(e, "speed", cx),
            t: cx.seconds as f32,
            seed: fv(e, "seed", cx).max(0.0) as u64,
            edges: chv(e, "edges"),
        })
    }

    pub fn apply(&self, img: &mut Image) {
        if self.mh.abs() < 1e-4 && self.mv.abs() < 1e-4 {
            return;
        }
        let h = img.h as f32;
        match self.mode {
            1 => warp_edges(img, self.edges, |x, y| {
                let (u, v) = (x / self.size, y / self.size + self.t * self.speed);
                let lift = 0.4 + 0.6 * (1.0 - y / h);
                (x + fbm(u, v, self.t * 0.4, 3.0, self.seed) * self.mh * lift, y + fbm(u + 19.1, v, self.t * 0.4, 3.0, self.seed + 1) * self.mv * lift)
            }),
            2 => warp_edges(img, self.edges, |x, y| {
                let ph = self.t * self.speed * std::f32::consts::TAU;
                let (u, v) = (x / self.size * std::f32::consts::TAU, y / self.size * std::f32::consts::TAU);
                let dx = (v + ph).sin() * 0.7 + (u * 0.37 + v * 0.61 + ph * 1.3).sin() * 0.3;
                let dy = (u + ph * 0.8).sin() * 0.7 + (u * 0.53 - v * 0.29 + ph * 1.1).sin() * 0.3;
                (x + dx * self.mh, y + dy * self.mv)
            }),
            3 => {
                let cell = (self.size / 30.0).max(1.0);
                warp_edges(img, self.edges, |x, y| {
                    let (cx_, cy_) = ((x / cell) as i64, (y / cell) as i64);
                    let rx = hash01(cx_, cy_, 0, self.seed) * 2.0 - 1.0;
                    let ry = hash01(cx_, cy_, 1, self.seed) * 2.0 - 1.0;
                    (x + rx * self.mh, y + ry * self.mv)
                });
            }
            _ => {
                let band = (self.size / 4.0).max(2.0);
                let step = (self.t * self.speed.max(0.01) * 6.0).floor() as i64;
                warp_edges(img, self.edges, |x, y| {
                    let b = (y / band) as i64;
                    if hash01(b, step, 2, self.seed) <= 0.7 {
                        return (x, y);
                    }
                    let dx = (hash01(b, step, 3, self.seed) * 2.0 - 1.0) * self.mh;
                    let dy = (hash01(b, step, 4, self.seed) * 2.0 - 1.0) * self.mv * 0.2;
                    (x + dx, y + dy)
                });
            }
        }
    }
}

/// Evaluated standard Glow+ parameters (fast-path when boil/streaks/inner/outline are off).
#[derive(Clone, Debug, PartialEq)]
pub struct CraftGlow {
    pub source: u32,
    pub lo: f32,
    pub hi: f32,
    pub key: [f32; 3],
    pub tol: f32,
    pub invert: bool,
    pub color_source: u32,
    pub custom: [f32; 3],
    pub grad_inner: [f32; 3],
    pub grad_outer: [f32; 3],
    pub radius: f32,
    pub chroma: f32,
    pub sat: f32,
    pub hot: f32,
    pub gain: f32,
    pub behind: bool,
    pub blend: u32,
    pub protect: bool,
}

impl CraftGlow {
    pub fn from_effect(e: &EffectInstance, cx: &FxCtx) -> Option<Self> {
        let g = glow_cfg(e, cx);
        if g.boil || g.streaks > 0 || bv(e, "inner") || bv(e, "outline") {
            return None;
        }
        let t = cx.seconds;
        let mut gain = g.intensity;
        if g.pulse > 0.0 {
            gain *= 1.0 - g.pulse_depth * (0.5 + 0.5 * (TAU * f64::from(g.pulse) * t).sin() as f32);
        }
        if g.flicker {
            gain *= 0.85 + 0.15 * noise1(t * 9.0, 70, 3).abs() + 0.08 * noise1(t * 31.0, 71, 3);
        }
        let lo = (g.threshold - g.softness * 0.5).max(0.0);
        let hi = (g.threshold + g.softness * 0.5).max(lo + 1e-3);
        Some(Self {
            source: g.source,
            lo,
            hi,
            key: lin(cv(e, "key_color", cx)),
            tol: (fv(e, "tolerance", cx) / 100.0).max(1e-3),
            invert: bv(e, "invert"),
            color_source: g.color_source,
            custom: lin(cv(e, "color", cx)),
            grad_inner: lin(cv(e, "grad_inner", cx)),
            grad_outer: lin(cv(e, "grad_outer", cx)),
            radius: g.radius,
            chroma: g.chroma,
            sat: g.saturation,
            hot: g.hot_core,
            gain,
            behind: g.behind,
            blend: g.blend,
            protect: bv(e, "protect"),
        })
    }

    pub fn apply(&self, img: &mut Image) {
        let (w, h) = (img.w, img.h);
        let mut src = Image::new(w, h);
        src.px.par_chunks_mut(4).zip(img.px.par_chunks(4)).for_each(|(o, p)| {
            let a = p[3];
            let un = if a > 1e-6 { [p[0] / a, p[1] / a, p[2] / a] } else { [0.0; 3] };
            let m0 = match self.source {
                1 => a,
                2 => {
                    let d = ((un[0] - self.key[0]).powi(2) + (un[1] - self.key[1]).powi(2) + (un[2] - self.key[2]).powi(2)).sqrt();
                    (1.0 - smoothstep(self.tol * 0.5, self.tol, d)) * a
                }
                _ => {
                    let l = filmcraft_color::linear_to_srgb(luma(un).clamp(0.0, 1.0));
                    smoothstep(self.lo, self.hi, l) * a
                }
            };
            let m = if self.invert { a - m0 } else { m0 };
            let c = match self.color_source {
                1 | 2 => [self.custom[0] * m, self.custom[1] * m, self.custom[2] * m],
                _ => [un[0] * m, un[1] * m, un[2] * m],
            };
            o.copy_from_slice(&[c[0], c[1], c[2], m]);
        });
        let mut acc = Image::new(w, h);
        for (frac, weight) in [(0.2_f32, 0.45_f32), (0.5, 0.35), (1.0, 0.3)] {
            let mut part = src.clone();
            let r = (self.radius * frac * 0.5).max(0.5);
            crate::effects::gaussian(&mut part, r, r, false);
            acc.px.par_iter_mut().zip(part.px.par_iter()).for_each(|(o, v)| *o += v * weight);
        }
        let blurred = acc.clone();
        img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let idx = (y * w + x) * 4;
                let mut q = [blurred.px[idx], blurred.px[idx + 1], blurred.px[idx + 2], blurred.px[idx + 3]];
                if self.color_source == 2 {
                    let iv = q[3].clamp(0.0, 1.0);
                    let f = iv.sqrt();
                    for c in 0..3 {
                        q[c] = (self.grad_outer[c] + (self.grad_inner[c] - self.grad_outer[c]) * f) * iv;
                    }
                }
                if self.chroma > 0.05 {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let mut qr = blurred.sample_bilinear(fx - self.chroma, fy);
                    let mut qb = blurred.sample_bilinear(fx + self.chroma, fy);
                    if self.color_source == 2 {
                        let ir = qr[3].clamp(0.0, 1.0);
                        qr[0] = (self.grad_outer[0] + (self.grad_inner[0] - self.grad_outer[0]) * ir.sqrt()) * ir;
                        let ib = qb[3].clamp(0.0, 1.0);
                        qb[2] = (self.grad_outer[2] + (self.grad_inner[2] - self.grad_outer[2]) * ib.sqrt()) * ib;
                    }
                    q[0] = qr[0];
                    q[2] = qb[2];
                }
                let l = luma([q[0], q[1], q[2]]);
                for c in 0..3 {
                    let v = l + (q[c] - l) * self.sat;
                    q[c] = (v + (l.min(1.0) - v) * self.hot * l.min(1.0)).max(0.0) * self.gain;
                }
                let p = &mut row[x * 4..x * 4 + 4];
                let cover = if self.behind { 1.0 - p[3] } else { 1.0 };
                let add = [q[0] * cover, q[1] * cover, q[2] * cover];
                let mut lift = 0.0_f32;
                for c in 0..3 {
                    let base = p[c];
                    let v = match self.blend {
                        0 => base + add[c],
                        2 => base.max(add[c]),
                        _ => base + add[c] - base.min(1.0) * add[c].min(1.0),
                    };
                    p[c] = if self.protect { soft_clip(v) } else { v };
                    lift = lift.max(add[c]);
                }
                p[3] = (p[3] + lift.min(1.0) * (1.0 - p[3])).min(1.0);
            }
        });
    }
}
