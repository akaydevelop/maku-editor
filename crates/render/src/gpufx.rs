//! Standard effects with a GPU implementation (`filmcraft_gpu` runs them in WGSL).
//!
//! Each effect here is evaluated in two steps: [`FxOp::eval`] reads the effect's parameters at a
//! time (keyframes, defaults, `px_scale`, the working image size) into plain numbers, and
//! [`FxOp::apply`] runs the CPU reference on a working [`Image`]. `effects::apply` uses exactly
//! these two steps, so the CPU render and the GPU plan agree on every parameter (and on how
//! hostile values are clamped) by construction. The GPU compositor receives the evaluated
//! [`FxOp`]s in a [`crate::plan::LayerFx`] and reproduces `apply` per pixel; the plan only hands an
//! op to the GPU when [`FxOp::gpu_ok`] says the shader covers it (finite numbers, no minifying
//! resample), otherwise the clip is rendered on the CPU as before.

use filmcraft_color::{hsl_to_rgb, linear_to_srgb, luma709, rgb_to_hsl};
use filmcraft_geom::Affine;
use filmcraft_project::EffectInstance;
use rayon::prelude::*;

use crate::effects::{FxCtx, b, choice, color, dec, enc, f, gaussian_boxes, grade_space, lift_scale, on, point, text};
use crate::image::Image;

/// A bilinear resample of the working image through an affine map (`Image::transformed`, including
/// `levels` 2×2 box halvings when minifying by ≥ 2×).
#[derive(Clone, Debug, PartialEq)]
pub struct Resample {
    /// Number of 2×2 box halvings (`Image::downsample2`) applied before sampling.
    pub levels: u32,
    /// Destination pixel → (halved) source pixel (None: singular map, the result is transparent).
    pub inv: Option<Affine>,
    /// Destination pixels written: x0..x1, y0..y1 (the rest becomes transparent).
    pub rect: [u32; 4],
    /// Alpha scale applied afterwards (Transform's Opacity; 1 = none).
    pub opacity: f32,
}

impl Resample {
    /// True when this resample leaves a `w`×`h` image unchanged.
    pub fn is_identity(&self, w: u32, h: u32) -> bool {
        self.levels == 0
            && self.rect == [0, w, 0, h]
            && (self.opacity - 1.0).abs() < 1e-6
            && self.inv.as_ref().is_some_and(|m| {
                (m.a - 1.0).abs() < 1e-6 && (m.d - 1.0).abs() < 1e-6 && m.b.abs() < 1e-6 && m.c.abs() < 1e-6 && m.e.abs() < 1e-5 && m.f.abs() < 1e-5
            })
    }
}

/// One evaluated effect.
#[derive(Clone, Debug, PartialEq)]
pub enum FxOp {
    BrightnessContrast {
        br: f32,
        co: f32,
    },
    ProcAmp {
        br: f32,
        co: f32,
        hue: f32,
        sat: f32,
    },
    Tint {
        black: [f32; 3],
        white: [f32; 3],
        amount: f32,
    },
    BlackWhite,
    ColorBalance {
        sh: [f32; 3],
        md: [f32; 3],
        hi: [f32; 3],
        preserve: bool,
    },
    /// Three-Way Color Corrector: per tonal range an encoded-RGB offset (the wheel) and a level
    /// shift (`[r, g, b, level]`), the range edges `[shadow lo, shadow hi, highlight lo,
    /// highlight hi]` on encoded luma, and a saturation factor.
    ThreeWay {
        sh: [f32; 4],
        md: [f32; 4],
        hi: [f32; 4],
        range: [f32; 4],
        sat: f32,
    },
    LeaveColor {
        amount: f32,
        key_hue: f32,
        tol: f32,
        soft: f32,
    },
    ChangeToColor {
        from_hue: f32,
        to_hue: f32,
        tol: f32,
        soft: f32,
    },
    ColorPass {
        key: [f32; 3],
        sim: f32,
        reverse: bool,
    },
    Gamma {
        g: f32,
    },
    Levels {
        ib: f32,
        iw: f32,
        ob: f32,
        ow: f32,
        g: f32,
    },
    Extract {
        lo: f32,
        hi: f32,
        soft: f32,
        invert: bool,
    },
    Invert {
        channel: u32,
        blend: f32,
    },
    Posterize {
        n: f32,
    },
    /// Three box passes per axis approximating a Gaussian (radii per pass; empty: axis untouched).
    Gaussian {
        rx: Vec<u32>,
        ry: Vec<u32>,
        repeat: bool,
    },
    /// `steps` bilinear (edge-clamped) taps along `(dx, dy)` centred on the pixel.
    DirectionalBlur {
        dx: f32,
        dy: f32,
        steps: u32,
    },
    /// Bokeh Blur: `levels` halvings of the working image, highlights boosted (`boost` × a
    /// smoothstep from `threshold`), an iris-shaped gather of `rings` rings out to radius `rr`
    /// (`sides` 0 = circle, rotated by `rot` radians), then scaled back up. `rings` 0: no-op.
    Bokeh {
        levels: u32,
        boost: f32,
        threshold: f32,
        sides: u32,
        rot: f32,
        rr: f32,
        rings: u32,
    },
    /// Unsharp mask over a repeat-edge Gaussian of the given box radii (per axis).
    Unsharp {
        rx: Vec<u32>,
        ry: Vec<u32>,
        amount: f32,
        threshold: f32,
    },
    /// Crop / Edge Feather: alpha falloff `feather` px inside the rectangle (0: half-pixel AA).
    Crop {
        x0: f32,
        x1: f32,
        y0: f32,
        y1: f32,
        feather: f32,
    },
    Resample(Resample),
    /// Motion-blurred resample (Transform with shutter-angle override): mean of `samples`,
    /// sampling from the working image halved `levels` times (`Image::downsample2`).
    MotionResample {
        levels: u32,
        samples: Vec<Resample>,
    },
    HFlip,
    VFlip,
    Mirror {
        cx: f32,
        cy: f32,
        nx: f32,
        ny: f32,
    },
    /// Wrap-around shift (dx, dy already reduced into 0..w, 0..h), mixed with the original.
    Offset {
        dx: f32,
        dy: f32,
        blend: f32,
    },
    /// ASC CDL on display-encoded colour (slope, offset, power, saturation).
    AscCdl {
        slope: [f32; 3],
        offset: [f32; 3],
        power: [f32; 3],
        sat: f32,
    },
    /// Channel Mixer: rows (r, g, b, constant) per output channel, on display-encoded colour.
    ChannelMix {
        m: [[f32; 4]; 3],
    },
    /// Color Replace: `sim` already ×1.2; `replace_hsl` the HSL of the replacement colour.
    ColorReplace {
        sim: f32,
        solid: bool,
        target: [f32; 3],
        replace: [f32; 3],
        replace_hsl: [f32; 3],
    },
    AlphaAdjust {
        opacity: f32,
        ignore: bool,
        invert: bool,
        mask_only: bool,
    },
    Vignette {
        amount: f32,
        midpoint: f32,
        roundness: f32,
        feather: f32,
        target: [f32; 3],
    },
    VideoLimiter {
        max: f32,
        comp: f32,
        axis: u32,
        warn: bool,
        warning_color: [f32; 3],
    },
    Lumetri {
        gains: [f32; 3],
        exposure: f32,
        contrast: f32,
        hl: f32,
        sh: f32,
        wh: f32,
        bl: f32,
        sat: f32,
        creative_on: bool,
        faded: f32,
        vib: f32,
        st: [f32; 3],
        ht: [f32; 3],
        vignette_on: bool,
        va: f32,
        vmid: f32,
        vround: f32,
        vfeather: f32,
        aspect: f32,
        gpu_capable: bool,
    },
    /// Mod: RGB Split (`vfx::rgb_split_px`): red and blue sampled `amt` working pixels either side
    /// along `ang` (or away from `center`, radial), mixed back with the original by `blend`.
    RgbSplit {
        amt: f32,
        radial: bool,
        ang: f32,
        center: [f32; 2],
        blend: f32,
    },
    /// Mod: Mosaic (`vfx::mosaic_px`): `bx`×`by` blocks, `soft` 0..1.
    Mosaic {
        bx: u32,
        by: u32,
        soft: f32,
    },
    /// Mod: Noise (`vfx::noise_px`): `amt` 0..1, grain size in working pixels, hash seed `frame`.
    Noise {
        amt: f32,
        colored: bool,
        clip: bool,
        grain: f32,
        frame: u64,
    },
    /// Mod: Channel Blur: Gaussian box radii (x, y) per R, G, B, A (`vfx::blur::channel_blur`).
    ChannelBlur {
        radii: [(Vec<u32>, Vec<u32>); 4],
        repeat: bool,
    },
    /// Mod: a coordinate warp sampled bilinearly, transparent outside (Twirl, Wave Warp, Lens
    /// Distortion, Spherize).
    Warp(WarpMap),
    /// Mod: Alpha Glow: the alpha blurred by the Gaussian boxes `boxes` (both axes), glowing
    /// behind the layer; `None` when it is too small to show.
    AlphaGlow {
        glow: Option<crate::vfx::AlphaGlow>,
        boxes: Vec<u32>,
    },
    /// Mod: Lens Flare, light added per pixel.
    LensFlare(crate::vfx::LensFlare),
    /// Mod: the Gradient generator (on the GPU without Scatter).
    Gradient(crate::vfx::Gradient),
    /// Mod: the Checkerboard generator (on the GPU in its Normal and Over modes).
    Checkerboard(crate::vfx::Checkerboard),
    /// Mod: the Ellipse generator.
    Ellipse(crate::vfx::Ellipse),
    /// Mod: a highlight glow (Echo Glow, Wonder Glow), with each part's Gaussian boxes (x, y).
    Glow {
        glow: crate::vfx::Glow,
        boxes: Vec<(Vec<u32>, Vec<u32>)>,
    },
    /// Mod: Edge Glow, with the Gaussian boxes of its width and its halo.
    EdgeGlow {
        glow: crate::vfx::EdgeGlow,
        width_boxes: (Vec<u32>, Vec<u32>),
        halo_boxes: (Vec<u32>, Vec<u32>),
    },
    /// Mod: Glint, streaks of the highlights along each ray.
    Glint(crate::vfx::Glint),
    /// Mod: Magnify (and Magnify (Legacy)).
    Magnify(crate::vfx::Magnify),
    /// Mod: Turbulent Displace (`None`: no displacement).
    Turbulent(Option<crate::vfx::Turbulent>),
    /// Mod: the Cell Pattern generator.
    CellPattern(crate::vfx::CellPattern),
    /// Mod: Light Leaks.
    LightLeaks(crate::vfx::LightLeaks),
    /// Mod: Volumetric Rays.
    VolumetricRays(crate::vfx::VolumetricRays),
    /// Mod: Color Emboss.
    ColorEmboss(crate::vfx::ColorEmboss),
    /// Mod: Long Shadow (`None`: no shadow), with the boxes softening its edge.
    LongShadow {
        shadow: Option<crate::vfx::LongShadow>,
        soften: (Vec<u32>, Vec<u32>),
    },
    /// Mod: Block Dissolve.
    BlockDissolve(crate::vfx::BlockDissolve),
    /// Mod: Linear Wipe (Legacy).
    LinearWipe(crate::vfx::LinearWipe),
    /// Mod: Roughen Edges (`None`: no border), with the boxes blurring the alpha into its depth.
    RoughenEdges {
        edges: Option<crate::vfx::RoughenEdges>,
        boxes: (Vec<u32>, Vec<u32>),
    },
    /// Mod: Brush Strokes (`None`: no strokes).
    BrushStrokes(Option<crate::vfx::BrushStrokes>),
    /// Mod: Gradient Wipe (Legacy) by the layer's own luminance (another layer's stays on the CPU).
    GradientWipe {
        completion: f32,
        soft: f32,
        invert: bool,
    },
    /// Mod: 3×3 projective warp (`corner_pin` and `planar_tracker` Stabilize/Unwarp).
    HomographyWarp {
        inv_h: [f32; 9],
        src_size: [f32; 2],
        clip_unit: bool,
        edges: u32,
    },
    /// Mod: multi-sample affine shutter warp (`fc_bounce` and `fc_shake`, with optional RGB glitch).
    ShutterAffine(crate::vfx::CraftShutterAffine),
    /// Mod: Turbulence+ (`fc_turbulence`) procedural noise warp with stepped timing & pinning.
    CraftTurbulence(crate::vfx::CraftTurbulence),
    /// Mod: Displace+ (`fc_displace`) procedural modes 1..=4.
    CraftDisplace(crate::vfx::CraftDisplace),
    /// Mod: Glow+ (`fc_glow`) multi-pass bloom (standard fast-path without boil/streaks/inner/outline).
    CraftGlow {
        glow: crate::vfx::CraftGlow,
        boxes: [(Vec<u32>, Vec<u32>); 3],
    },
    /// Mod: GPU opacity mask multiplication (`filmcraft_render::mask::FlatMask` parity in WGSL).
    OpacityMasks {
        masks: Vec<crate::mask::FlatMask>,
    },
}

/// Mod: where each output pixel of a warp effect samples its source, in working pixels; the CPU
/// path (`effects::warp`) and the GPU op both go by it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WarpMap {
    /// Twirl: `ang` radians at the centre, easing to 0 at `rad`.
    Twirl { c: [f64; 2], ang: f64, rad: f64 },
    /// Wave Warp: a sine of height `hgt` and wavelength `wid` along `(ux, uy)`.
    Wave { hgt: f64, wid: f64, phase: f64, u: [f64; 2] },
    /// Lens Distortion: radial `1 − k·r²` about `c`, `r` in units of `norm`.
    Lens { k: f64, c: [f64; 2], norm: f64 },
    /// Spherize: a sphere of radius `r` about `c`.
    Spherize { c: [f64; 2], r: f64 },
}

impl WarpMap {
    /// The map for effect `e` on a `w`×`h` image (`None` for other effects).
    pub fn from_effect(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<WarpMap> {
        Some(match e.effect.as_str() {
            "twirl" => {
                let c = crate::effects::point_wh(e, "center", cx, w, h);
                let ang = (f(e, "angle", cx) as f64).to_radians();
                let rad = f(e, "radius", cx) as f64 / 100.0 * (w.min(h) as f64);
                WarpMap::Twirl { c: [c.x, c.y], ang, rad }
            }
            "wave_warp" => {
                let hgt = f(e, "height", cx) as f64 * cx.px_scale as f64;
                let wid = (f(e, "width", cx) as f64 * cx.px_scale as f64).max(1.0);
                let dir = (f(e, "direction", cx) as f64).to_radians();
                let phase = cx.seconds * f(e, "speed", cx) as f64 * std::f64::consts::TAU;
                WarpMap::Wave { hgt, wid, phase, u: [dir.sin(), -dir.cos()] }
            }
            "lens_distortion" => {
                let k = f(e, "curvature", cx) as f64 / 100.0;
                let c = [
                    w as f64 / 2.0 + f(e, "h_decentering", cx) as f64 / 100.0 * w as f64 / 2.0,
                    h as f64 / 2.0 + f(e, "v_decentering", cx) as f64 / 100.0 * h as f64 / 2.0,
                ];
                WarpMap::Lens { k, c, norm: (w as f64 / 2.0).hypot(h as f64 / 2.0) }
            }
            "spherize" => {
                let r = (crate::vfx::fv(e, "radius", cx) * cx.px_scale) as f64;
                // under half a pixel it leaves the image as it is: radius 0 maps every point to itself
                let r = if r < 0.5 { 0.0 } else { r };
                let c = crate::vfx::pv_wh(e, "center", cx, w, h);
                WarpMap::Spherize { c: [c.x, c.y], r }
            }
            _ => return None,
        })
    }

    /// The source point output pixel centre `(x, y)` samples.
    #[inline]
    pub fn map(&self, x: f64, y: f64) -> (f64, f64) {
        match *self {
            WarpMap::Twirl { c, ang, rad } => {
                let (dx, dy) = (x - c[0], y - c[1]);
                let d = (dx * dx + dy * dy).sqrt();
                if d >= rad {
                    return (x, y);
                }
                let k = 1.0 - d / rad;
                let (s, co) = (ang * k * k).sin_cos();
                (c[0] + dx * co - dy * s, c[1] + dx * s + dy * co)
            }
            WarpMap::Wave { hgt, wid, phase, u } => {
                let along = x * u[0] + y * u[1];
                let off = hgt * (along / wid * std::f64::consts::TAU - phase).sin();
                (x - u[1] * off, y + u[0] * off)
            }
            WarpMap::Lens { k, c, norm } => {
                let (dx, dy) = ((x - c[0]) / norm, (y - c[1]) / norm);
                let s = 1.0 - k * (dx * dx + dy * dy);
                (c[0] + dx * s * norm, c[1] + dy * s * norm)
            }
            WarpMap::Spherize { c, r } => {
                let (dx, dy) = (x - c[0], y - c[1]);
                let d = dx.hypot(dy);
                if d >= r || d < 1e-9 {
                    return (x, y);
                }
                let n = d / r;
                let k = 1.0 - 0.5 * (1.0 - n * n).sqrt();
                (c[0] + dx * k, c[1] + dy * k)
            }
        }
    }

    fn finite(&self) -> bool {
        let v: &[f64] = match self {
            WarpMap::Twirl { c, ang, rad } => &[c[0], c[1], *ang, *rad],
            WarpMap::Wave { hgt, wid, phase, u } => &[*hgt, *wid, *phase, u[0], u[1]],
            WarpMap::Lens { k, c, norm } => &[*k, c[0], c[1], *norm],
            WarpMap::Spherize { c, r } => &[c[0], c[1], *r],
        };
        v.iter().all(|x| x.is_finite())
    }
}

/// Effect ids [`FxOp::eval`] understands (the GPU-capable standard effects).
pub const GPU_EFFECTS: &[&str] = &[
    "brightness_contrast",
    "proc_amp",
    "tint",
    "black_white",
    "color_balance",
    "three_way_color",
    "leave_color",
    "change_to_color",
    "color_pass",
    "gamma_correction",
    "levels",
    "extract",
    "invert",
    "posterize",
    "gaussian_blur",
    "gaussian_blur_legacy",
    "camera_blur",
    "directional_blur",
    "directional_blur_legacy",
    "bokeh_blur",
    "sharpen",
    "unsharp_mask",
    "crop",
    "edge_feather",
    "transform",
    "horizontal_flip",
    "vertical_flip",
    "mirror",
    "offset",
    "asc_cdl",
    "channel_mix",
    "color_replace",
    "alpha_adjust",
    "vignette",
    "video_limiter",
    "lumetri",
    // Mod: CPU-only before; same CPU result, now also in the GPU effect stage
    "rgb_split",
    "mosaic",
    "mosaic_legacy",
    "noise",
    "noise_legacy",
    "channel_blur",
    "twirl",
    "wave_warp",
    "lens_distortion",
    "spherize",
    "alpha_glow",
    "lens_flare",
    "gradient",
    "checkerboard",
    "ellipse",
    "echo_glow",
    "wonder_glow",
    "edge_glow",
    "glint",
    "magnify",
    "magnify_legacy",
    "turbulent_displace",
    "cell_pattern",
    "light_leaks",
    "volumetric_rays",
    "color_emboss",
    "long_shadow",
    "block_dissolve",
    "linear_wipe_legacy",
    "roughen_edges",
    "brush_strokes",
    "gradient_wipe_legacy",
    // Mod: Maku flagship VFX + projective corner pin
    "corner_pin",
    "fc_bounce",
    "fc_shake",
    "fc_glow",
    "fc_displace",
    "fc_turbulence",
    "planar_tracker",
];

fn affine_finite(m: &Affine) -> bool {
    [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite())
}

/// Number of `Image::downsample2` halvings `Image::transformed` takes for `m` on a `w`×`h` image.
fn mip_levels(m: &Affine, mut w: usize, mut h: usize) -> u32 {
    if !affine_finite(m) || m.inverse().is_none() {
        return 0;
    }
    let mut cur = *m;
    let mut levels = 0u32;
    while w >= 4 && h >= 4 {
        let sx = (cur.a * cur.a + cur.b * cur.b).sqrt();
        let sy = (cur.c * cur.c + cur.d * cur.d).sqrt();
        let minify = 1.0 / sx.min(sy).max(1e-6);
        if !minify.is_finite() || minify < 2.0 {
            break;
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        cur = cur.then_apply(&Affine::scale(2.0, 2.0));
        levels += 1;
    }
    levels
}

/// `Image::transformed` at a fixed mip `levels`: the destination rectangle it writes and the inverse
/// from destination pixels to halved-source pixels.
fn resample_at_level(w: usize, h: usize, m: &Affine, opacity: f32, levels: u32) -> Resample {
    if !affine_finite(m) {
        // Non-finite map: keep off GPU (`rect[0] == u32::MAX` marks CPU-only fallback).
        return Resample { levels: 0, inv: Some(*m), rect: [u32::MAX; 4], opacity };
    }
    let (mut sw, mut sh) = (w, h);
    let mut m_mip = *m;
    for _ in 0..levels {
        if sw < 2 || sh < 2 {
            break;
        }
        sw = (sw / 2).max(1);
        sh = (sh / 2).max(1);
        m_mip = m_mip.then_apply(&Affine::scale(2.0, 2.0));
    }
    let Some(inv) = m_mip.inverse() else { return Resample { levels: 0, inv: None, rect: [0; 4], opacity } };
    let b = m_mip.bounds(&filmcraft_geom::Rect::new(0.0, 0.0, sw as f64, sh as f64));
    let y0 = (b.y.floor().max(0.0) as usize).min(h);
    let y1 = (b.bottom().ceil().max(0.0) as usize).min(h);
    let x0 = (b.x.floor().max(0.0) as usize).min(w);
    let x1 = (b.right().ceil().max(0.0) as usize).min(w);
    Resample { levels, inv: Some(inv), rect: [x0 as u32, x1 as u32, y0.min(y1) as u32, y1 as u32], opacity }
}

/// `Image::transformed` including its mip halving path: the halving count, destination rectangle,
/// and inverse map.
fn resample(w: usize, h: usize, m: &Affine, opacity: f32) -> Resample {
    let levels = mip_levels(m, w, h);
    resample_at_level(w, h, m, opacity, levels)
}

fn resample_gpu_ok(r: &Resample) -> bool {
    r.rect[0] != u32::MAX
        && r.opacity.is_finite()
        && r.inv.as_ref().is_none_or(|m| [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite() && v.abs() < 1e7))
}

impl FxOp {
    /// A Three-Way Color Corrector with neutral controls (and any other op: false): it leaves the
    /// image untouched, HDR values included.
    pub fn is_identity_three_way(&self) -> bool {
        matches!(self, FxOp::ThreeWay { sh, md, hi, sat, .. }
            if [sh, md, hi].iter().all(|w| w.iter().all(|v| *v == 0.0)) && *sat == 1.0)
    }

    /// Evaluate `e` at `cx.t` for a `w`×`h` working image. None for effects without a GPU
    /// implementation (and for disabled effects).
    pub fn eval(e: &EffectInstance, cx: &FxCtx, w: usize, h: usize) -> Option<FxOp> {
        if !e.enabled {
            return None;
        }
        Some(match e.effect.as_str() {
            "brightness_contrast" => FxOp::BrightnessContrast { br: f(e, "brightness", cx) / 100.0 * 0.4, co: 1.0 + f(e, "contrast", cx) / 100.0 },
            "proc_amp" => FxOp::ProcAmp {
                br: f(e, "brightness", cx) / 100.0 * 0.4,
                co: f(e, "contrast", cx) / 100.0,
                hue: f(e, "hue", cx) / 360.0,
                sat: f(e, "saturation", cx) / 100.0,
            },
            "tint" => {
                let (bl, wh) = (color(e, "black", cx), color(e, "white", cx));
                FxOp::Tint { black: [bl[0], bl[1], bl[2]], white: [wh[0], wh[1], wh[2]], amount: f(e, "amount", cx) / 100.0 }
            }
            "black_white" => FxOp::BlackWhite,
            "color_balance" => {
                let g = |k: &str| f(e, k, cx) / 100.0 * 0.25;
                FxOp::ColorBalance {
                    sh: [g("shadow_r"), g("shadow_g"), g("shadow_b")],
                    md: [g("mid_r"), g("mid_g"), g("mid_b")],
                    hi: [g("hi_r"), g("hi_g"), g("hi_b")],
                    preserve: b(e, "preserve"),
                }
            }
            "three_way_color" => {
                // a wheel: its hue as an RGB direction without the grey component, scaled by Balance
                let wheel = |hue: &str, bal: &str, lvl: &str| {
                    let h = f(e, hue, cx).rem_euclid(360.0) / 360.0;
                    let c = filmcraft_color::hsl_to_rgb(h, 1.0, 0.5);
                    let m = (c[0] + c[1] + c[2]) / 3.0;
                    let k = f(e, bal, cx).clamp(0.0, 100.0) / 100.0 * 0.5;
                    [(c[0] - m) * k, (c[1] - m) * k, (c[2] - m) * k, f(e, lvl, cx) / 100.0 * 0.25]
                };
                // the edges of a range: the threshold ± half its softness, on 0..1 luma
                let edges = |thr: &str, soft: &str| {
                    let (t, s) = (f(e, thr, cx).clamp(0.0, 100.0) / 100.0, f(e, soft, cx).clamp(0.0, 100.0) / 100.0 * 0.5);
                    ((t - s).clamp(0.0, 1.0), (t + s).clamp(0.0, 1.0))
                };
                let (s0, s1) = edges("shadow_threshold", "shadow_softness");
                let (h0, h1) = edges("hi_threshold", "hi_softness");
                FxOp::ThreeWay {
                    sh: wheel("shadow_hue", "shadow_balance", "shadow_level"),
                    md: wheel("mid_hue", "mid_balance", "mid_level"),
                    hi: wheel("hi_hue", "hi_balance", "hi_level"),
                    range: [s0, s1, h0, h1],
                    sat: f(e, "saturation", cx) / 100.0,
                }
            }
            "leave_color" => {
                let key = color(e, "color", cx);
                FxOp::LeaveColor {
                    amount: f(e, "amount", cx) / 100.0,
                    key_hue: rgb_to_hsl(key[0], key[1], key[2])[0],
                    tol: f(e, "tolerance", cx) / 100.0,
                    soft: f(e, "softness", cx) / 100.0 + 1e-4,
                }
            }
            "change_to_color" => {
                let (from, to) = (color(e, "from", cx), color(e, "to", cx));
                FxOp::ChangeToColor {
                    from_hue: rgb_to_hsl(from[0], from[1], from[2])[0],
                    to_hue: rgb_to_hsl(to[0], to[1], to[2])[0],
                    tol: f(e, "hue_tol", cx) / 100.0,
                    soft: f(e, "softness", cx) / 100.0 * 0.3 + 1e-4,
                }
            }
            "color_pass" => {
                let key = color(e, "color", cx);
                FxOp::ColorPass { key: [key[0], key[1], key[2]], sim: f(e, "similarity", cx) / 100.0, reverse: b(e, "reverse") }
            }
            "gamma_correction" => FxOp::Gamma { g: f(e, "gamma", cx) / 10.0 },
            "levels" => {
                let ib = f(e, "in_black", cx) / 255.0;
                FxOp::Levels {
                    ib,
                    iw: (f(e, "in_white", cx) / 255.0).max(ib + 1e-3),
                    ob: f(e, "out_black", cx) / 255.0,
                    ow: f(e, "out_white", cx) / 255.0,
                    g: 100.0 / f(e, "gamma", cx).max(1.0),
                }
            }
            "extract" => {
                let softness = f(e, "softness", cx);
                FxOp::Extract {
                    lo: f(e, "black", cx) / 255.0,
                    hi: f(e, "white", cx) / 255.0,
                    // Zero softness is a hard cutoff. A tiny substitute fade amplifies
                    // CPU/GPU transfer-function rounding and introduces unwanted grey edges.
                    soft: if softness <= 0.0 { 0.0 } else { softness / 100.0 * 0.2 + 1e-4 },
                    invert: b(e, "invert"),
                }
            }
            "invert" => FxOp::Invert { channel: choice(e, "channel"), blend: f(e, "blend", cx) / 100.0 },
            "posterize" => FxOp::Posterize { n: f(e, "levels", cx).max(2.0) - 1.0 },
            "gaussian_blur" | "gaussian_blur_legacy" => {
                let r = f(e, "blurriness", cx) * cx.px_scale * 0.5;
                let dims = choice(e, "dimensions");
                let (rx, ry) = gaussian_boxes(w, h, if dims == 2 { 0.0 } else { r }, if dims == 1 { 0.0 } else { r });
                FxOp::Gaussian { rx, ry, repeat: b(e, "repeat_edge") }
            }
            "camera_blur" => {
                let r = f(e, "percent", cx) * cx.px_scale * 0.3;
                let (rx, ry) = gaussian_boxes(w, h, r, r);
                FxOp::Gaussian { rx, ry, repeat: true }
            }
            "directional_blur" | "directional_blur_legacy" => {
                let len = f(e, "length", cx) * cx.px_scale * 2.0;
                let dir = (f(e, "direction", cx) as f64).to_radians();
                if len < 0.5 {
                    FxOp::DirectionalBlur { dx: 0.0, dy: 0.0, steps: 0 }
                } else {
                    let steps = (len.ceil() as usize).clamp(2, 64) as u32;
                    FxOp::DirectionalBlur { dx: (dir.sin() as f32) * len, dy: (-dir.cos() as f32) * len, steps }
                }
            }
            "bokeh_blur" => {
                let r = f(e, "amount", cx) * cx.px_scale;
                if !r.is_finite() || r < 0.5 {
                    return Some(FxOp::Bokeh { levels: 0, boost: 0.0, threshold: 0.0, sides: 0, rot: 0.0, rr: 0.0, rings: 0 });
                }
                // Large radii work on a halved (and halved again…) image: the result is smooth.
                let (mut ww, mut wh, mut down, mut levels) = (w, h, 1.0f32, 0u32);
                while r / down > 12.0 && ww >= 8 && wh >= 8 {
                    (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
                    down *= 2.0;
                    levels += 1;
                }
                let rr = r / down;
                FxOp::Bokeh {
                    levels,
                    boost: f(e, "highlight", cx) / 100.0 * 6.0,
                    threshold: f(e, "threshold", cx) / 100.0,
                    sides: [0u32, 3, 4, 5, 6, 8][crate::vfx::chv(e, "shape").min(5) as usize],
                    rot: f(e, "rotation", cx).to_radians(),
                    rr,
                    rings: (rr.ceil() as usize).clamp(1, 12) as u32,
                }
            }
            "sharpen" => {
                // below a sigma of ~0.58 the three boxes all round to radius 0 and the mask is a
                // no-op, so Sharpen vanished at 1/2 playback resolution and below (#1351)
                let r = cx.px_scale.max(0.6);
                let (rx, ry) = gaussian_boxes(w, h, r, r);
                FxOp::Unsharp { rx, ry, amount: f(e, "amount", cx) / 100.0, threshold: 0.0 }
            }
            "unsharp_mask" => {
                let r = f(e, "radius", cx) * cx.px_scale;
                let (rx, ry) = gaussian_boxes(w, h, r, r);
                FxOp::Unsharp { rx, ry, amount: f(e, "amount", cx) / 100.0, threshold: f(e, "threshold", cx) / 255.0 }
            }
            "crop" => {
                let l = f(e, "left", cx) / 100.0;
                let t = f(e, "top", cx) / 100.0;
                let r = f(e, "right", cx) / 100.0;
                let bt = f(e, "bottom", cx) / 100.0;
                if b(e, "zoom") && l + r < 0.99 && t + bt < 0.99 {
                    let (fw, fh) = (w as f64, h as f64);
                    let m = Affine::scale(1.0 / (1.0 - (l + r) as f64), 1.0 / (1.0 - (t + bt) as f64))
                        .then_apply(&Affine::translate(-(l as f64) * fw, -(t as f64) * fh));
                    FxOp::Resample(resample(w, h, &m, 1.0))
                } else {
                    FxOp::crop_rect(w, h, l, t, r, bt, f(e, "feather", cx) * cx.px_scale)
                }
            }
            "edge_feather" => {
                let amt = f(e, "amount", cx) / 100.0 * (w.min(h) as f32) * 0.5;
                FxOp::crop_rect(w, h, 0.0, 0.0, 0.0, 0.0, amt)
            }
            "transform" => {
                let eval_at = |cx2: &FxCtx| -> (Affine, f32) {
                    let img = Image { w, h, px: Vec::new() };
                    let anchor = point(e, "anchor", cx2, &img);
                    let pos = point(e, "position", cx2, &img);
                    let sh = f(e, "scale_height", cx2) as f64 / 100.0;
                    let sw = if b(e, "uniform_scale") { sh } else { f(e, "scale_width", cx2) as f64 / 100.0 };
                    let rot = f(e, "rotation", cx2) as f64;
                    let skew = (f(e, "skew", cx2) as f64).to_radians().tan();
                    let skew_axis = f(e, "skew_axis", cx2) as f64;
                    let op = f(e, "opacity", cx2) / 100.0;
                    let sk = Affine::rotate_deg(skew_axis)
                        .then_apply(&Affine { a: 1.0, b: 0.0, c: skew, d: 1.0, e: 0.0, f: 0.0 })
                        .then_apply(&Affine::rotate_deg(-skew_axis));
                    let m = Affine::translate(pos.x, pos.y)
                        .then_apply(&Affine::rotate_deg(rot))
                        .then_apply(&sk)
                        .then_apply(&Affine::scale(sw, sh))
                        .then_apply(&Affine::translate(-anchor.x, -anchor.y));
                    (m, op)
                };
                let angle = crate::vfx::fv(e, "shutter_angle", cx);
                let animated = ["anchor", "position", "scale_height", "scale_width", "rotation", "skew", "skew_axis", "opacity"]
                    .iter()
                    .any(|k| e.param(k).is_some_and(|p| !p.keyframes.is_empty()));
                if crate::vfx::bv(e, "shutter_override") && angle > 0.5 && animated {
                    const N: usize = 7;
                    let span = (angle as f64 / 360.0) / cx.frame_rate.max(1.0);
                    let mut raw = Vec::with_capacity(N);
                    for i in 0..N {
                        let k = i as f64 / (N - 1) as f64 - 0.5;
                        let cx2 = FxCtx {
                            t: cx.t + filmcraft_time::Tick::from_seconds_f64(k * span),
                            px_scale: cx.px_scale,
                            mask_scale: cx.mask_scale,
                            seconds: cx.seconds + k * span,
                            timecode: cx.timecode,
                            clip_name: cx.clip_name,
                            project: cx.project,
                            env: cx.env,
                            frame_rate: cx.frame_rate,
                            working: cx.working,
                        };
                        raw.push(eval_at(&cx2));
                    }
                    let (mc, opc) = raw[N / 2];
                    let corners = [(0.0, 0.0), (w as f64, 0.0), (0.0, h as f64), (w as f64, h as f64)];
                    let moving = raw.iter().any(|(m, op)| {
                        (op - opc).abs() > 1e-4
                            || !affine_finite(m)
                            || corners.iter().any(|&(x, y)| {
                                let p0 = mc.apply(filmcraft_geom::Vec2::new(x, y));
                                let p1 = m.apply(filmcraft_geom::Vec2::new(x, y));
                                (p1.x - p0.x).hypot(p1.y - p0.y) > 0.15
                            })
                    });
                    if !moving {
                        FxOp::Resample(resample(w, h, &mc, opc))
                    } else {
                        let levels = raw.iter().map(|(m, _)| mip_levels(m, w, h)).min().unwrap_or(0);
                        let samples = raw.into_iter().map(|(m, op)| resample_at_level(w, h, &m, op, levels)).collect();
                        FxOp::MotionResample { levels, samples }
                    }
                } else {
                    let (m, op) = eval_at(cx);
                    FxOp::Resample(resample(w, h, &m, op))
                }
            }
            "horizontal_flip" => FxOp::HFlip,
            "vertical_flip" => FxOp::VFlip,
            "mirror" => {
                let img = Image { w, h, px: Vec::new() };
                let c = point(e, "center", cx, &img);
                let ang = (f(e, "angle", cx) as f64).to_radians();
                FxOp::Mirror { cx: c.x as f32, cy: c.y as f32, nx: ang.cos() as f32, ny: ang.sin() as f32 }
            }
            "offset" => {
                let img = Image { w, h, px: Vec::new() };
                let s = point(e, "shift", cx, &img);
                let (dx, dy) = (s.x - w as f64 / 2.0, s.y - h as f64 / 2.0);
                FxOp::Offset { dx: dx.rem_euclid(w.max(1) as f64) as f32, dy: dy.rem_euclid(h.max(1) as f64) as f32, blend: f(e, "blend", cx) / 100.0 }
            }
            "asc_cdl" => {
                use crate::vfx::fv;
                FxOp::AscCdl {
                    slope: [fv(e, "r_slope", cx), fv(e, "g_slope", cx), fv(e, "b_slope", cx)],
                    offset: [fv(e, "r_offset", cx), fv(e, "g_offset", cx), fv(e, "b_offset", cx)],
                    power: [fv(e, "r_power", cx), fv(e, "g_power", cx), fv(e, "b_power", cx)],
                    sat: fv(e, "saturation", cx),
                }
            }
            "channel_mix" => {
                use crate::vfx::{bv, fv};
                let g = |k: &str| fv(e, k, cx) / 100.0;
                let mut m = [[g("rr"), g("rg"), g("rb"), g("rc")], [g("gr"), g("gg"), g("gb"), g("gc")], [g("br"), g("bg"), g("bb"), g("bc")]];
                if bv(e, "monochrome") {
                    m = [m[0]; 3];
                }
                FxOp::ChannelMix { m }
            }
            "color_replace" => {
                use crate::vfx::{bv, cv, fv};
                let t = cv(e, "target", cx);
                let r = cv(e, "replace", cx);
                FxOp::ColorReplace {
                    sim: fv(e, "similarity", cx) / 100.0 * 1.2,
                    solid: bv(e, "solid"),
                    target: [t[0], t[1], t[2]],
                    replace: [r[0], r[1], r[2]],
                    replace_hsl: rgb_to_hsl(r[0], r[1], r[2]),
                }
            }
            "alpha_adjust" => {
                use crate::vfx::{bv, fv};
                FxOp::AlphaAdjust { opacity: fv(e, "opacity", cx) / 100.0, ignore: bv(e, "ignore"), invert: bv(e, "invert"), mask_only: bv(e, "mask_only") }
            }
            "vignette" => {
                use crate::vfx::{cv, fv};
                let amt = fv(e, "amount", cx) / 100.0;
                let mid = fv(e, "midpoint", cx) / 100.0;
                let round = fv(e, "roundness", cx) / 100.0;
                let raw_feather = fv(e, "feather", cx);
                let feather = if raw_feather.is_finite() { (raw_feather / 100.0).max(0.01) } else { raw_feather };
                let col = cv(e, "color", cx);
                let target = if amt < 0.0 { [col[0], col[1], col[2]] } else { [1.0; 3] };
                FxOp::Vignette { amount: amt, midpoint: mid, roundness: round, feather, target }
            }
            "video_limiter" => {
                use crate::vfx::{bv, cv};
                use filmcraft_project::ParamValue;
                let clip_level = match e.param("clip_level").map(|p| p.value.clone()).or_else(|| crate::vfx::def_value(e, "clip_level")) {
                    Some(ParamValue::Choice(c)) => c as f32,
                    Some(ParamValue::Float(f)) => f as f32,
                    _ => 0.0,
                };
                let comp_val = match e.param("compression").map(|p| p.value.clone()).or_else(|| crate::vfx::def_value(e, "compression")) {
                    Some(ParamValue::Choice(c)) => [0.0, 0.03, 0.05, 0.10, 0.20][(c as usize).min(4)],
                    Some(ParamValue::Float(f)) => f as f32,
                    _ => 0.03,
                };
                let axis = match e.param("axis").map(|p| p.value.clone()).or_else(|| crate::vfx::def_value(e, "axis")) {
                    Some(ParamValue::Choice(c)) => c,
                    Some(ParamValue::Float(f)) => {
                        if f.is_nan() {
                            u32::MAX
                        } else {
                            f as u32
                        }
                    }
                    _ => 3,
                };
                let warn = bv(e, "gamut_warning");
                let c = cv(e, "warning_color", cx);
                let wc = dec([c[0], c[1], c[2]]);
                FxOp::VideoLimiter { max: 1.0 + clip_level / 100.0, comp: comp_val, axis, warn, warning_color: wc }
            }
            "lumetri" => {
                use crate::effects::{curve_param, is_identity_curve, wheel_rgb};
                let (basic_on, creative_on, vignette_on) = (on(e, "basic_on"), on(e, "creative_on"), on(e, "vignette_on"));
                let gs = grade_space(e, cx, "hdr_white");
                let is_hdr = gs.is_hdr();
                let has_input_lut = basic_on && !text(e, "input_lut").is_empty();
                let has_look_lut = creative_on && !text(e, "look_lut").is_empty();
                let look = if creative_on && !has_look_lut { choice(e, "look") } else { 0 };
                let sharpen = if creative_on { f(e, "sharpen", cx) / 100.0 } else { 0.0 };

                let curves_on = on(e, "curves_on");
                let has_curves = curves_on && {
                    ["curve_luma", "curve_red", "curve_green", "curve_blue"].iter().any(|id| curve_param(e, id).is_some_and(|c| !is_identity_curve(&c)))
                        || ["hue_vs_sat", "hue_vs_hue", "hue_vs_luma", "luma_vs_sat", "sat_vs_sat"]
                            .iter()
                            .any(|id| curve_param(e, id).is_some_and(|c| !c.is_empty()))
                };

                let wheels_on = on(e, "wheels_on");
                let has_wheels = wheels_on && {
                    let v2 = |id: &str| e.param(id).map(|p| p.vec2_at(cx.t)).unwrap_or_default();
                    let (ws, wm, wh) = (wheel_rgb(v2("wheel_shadows")), wheel_rgb(v2("wheel_midtones")), wheel_rgb(v2("wheel_highlights")));
                    let (ls, lm, lh) = (f(e, "wheel_shadows_l", cx) / 100.0, f(e, "wheel_midtones_l", cx) / 100.0, f(e, "wheel_highlights_l", cx) / 100.0);
                    ws.iter().chain(&wm).chain(&wh).any(|v| v.abs() > 1e-5) || (ls.abs() + lm.abs() + lh.abs() > 1e-5)
                };

                let hsl_on = b(e, "hsl_on");

                let gpu_capable = !is_hdr && !has_input_lut && !has_look_lut && look == 0 && sharpen.abs() <= 1e-3 && !has_curves && !has_wheels && !hsl_on;

                let bf = |id: &str| if basic_on { f(e, id, cx) } else { 0.0 };
                let temp = bf("temperature") / 100.0;
                let tint = bf("tint") / 100.0;
                let exposure = 2f32.powf(bf("exposure"));
                let contrast = bf("contrast") / 100.0;
                let hl = bf("highlights") / 100.0;
                let sh = bf("shadows") / 100.0;
                let wh = bf("whites") / 100.0;
                let bl = bf("blacks") / 100.0;
                let sat = if basic_on { f(e, "saturation", cx) / 100.0 } else { 1.0 } * if creative_on { f(e, "creative_sat", cx) / 100.0 } else { 1.0 };
                let vib = if creative_on { f(e, "vibrance", cx) / 100.0 } else { 0.0 };
                let faded = if creative_on { f(e, "faded_film", cx) / 100.0 } else { 0.0 };
                let st = color(e, "shadow_tint", cx);
                let ht = color(e, "highlight_tint", cx);
                let va = if vignette_on { f(e, "vignette_amount", cx) } else { 0.0 };
                let vmid = f(e, "vignette_midpoint", cx) / 100.0;
                let vround = f(e, "vignette_roundness", cx) / 100.0;
                let vfeather = f(e, "vignette_feather", cx) / 100.0;
                let gains = [1.0 + 0.35 * temp, 1.0 - 0.3 * tint, 1.0 - 0.35 * temp];
                let aspect = if h > 0 { (w as f32 / h as f32).max(1e-4) } else { 1.0 };

                FxOp::Lumetri {
                    gains,
                    exposure,
                    contrast,
                    hl,
                    sh,
                    wh,
                    bl,
                    sat,
                    creative_on,
                    faded,
                    vib,
                    st: [st[0], st[1], st[2]],
                    ht: [ht[0], ht[1], ht[2]],
                    vignette_on,
                    va,
                    vmid,
                    vround,
                    vfeather,
                    aspect,
                    gpu_capable,
                }
            }
            "rgb_split" => FxOp::RgbSplit {
                amt: crate::vfx::fv(e, "amount", cx) * cx.px_scale,
                radial: crate::vfx::chv(e, "mode") == 1,
                ang: crate::vfx::fv(e, "angle", cx).to_radians(),
                center: {
                    let c = crate::vfx::pv_wh(e, "center", cx, w, h);
                    [c.x as f32, c.y as f32]
                },
                blend: crate::vfx::fv(e, "blend", cx) / 100.0,
            },
            "mosaic" | "mosaic_legacy" => FxOp::Mosaic {
                bx: crate::vfx::fv(e, "horizontal", cx).max(1.0) as u32,
                by: crate::vfx::fv(e, "vertical", cx).max(1.0) as u32,
                soft: (crate::vfx::fv(e, "softness", cx) / 100.0).clamp(0.0, 1.0),
            },
            "noise" | "noise_legacy" => FxOp::Noise {
                amt: crate::vfx::fv(e, "amount", cx) / 100.0,
                colored: crate::vfx::bv(e, "color"),
                clip: crate::vfx::bv(e, "clip"),
                grain: (crate::vfx::fv(e, "grain_size", cx).max(1.0) * cx.px_scale).max(1.0),
                frame: crate::effects::noise_frame_seed(cx),
            },
            "channel_blur" => {
                let dims = crate::vfx::chv(e, "dimensions");
                let radii = ["red", "green", "blue", "alpha"].map(|id| {
                    let s = crate::vfx::fv(e, id, cx) * cx.px_scale * 0.5;
                    crate::effects::gaussian_boxes(w, h, if dims == 2 { 0.0 } else { s }, if dims == 1 { 0.0 } else { s })
                });
                FxOp::ChannelBlur { radii, repeat: crate::vfx::bv(e, "repeat_edge") }
            }
            "twirl" | "wave_warp" | "lens_distortion" | "spherize" => FxOp::Warp(WarpMap::from_effect(e, cx, w, h)?),
            "alpha_glow" => {
                let glow = crate::vfx::AlphaGlow::from_effect(e, cx);
                FxOp::AlphaGlow { glow, boxes: glow.map(|g| gaussian_boxes(w, h, g.r, g.r).0).unwrap_or_default() }
            }
            "lens_flare" => FxOp::LensFlare(crate::vfx::LensFlare::from_effect(e, cx, w, h)),
            "gradient" => FxOp::Gradient(crate::vfx::Gradient::from_effect(e, cx, w, h)),
            "checkerboard" => FxOp::Checkerboard(crate::vfx::Checkerboard::from_effect(e, cx, w, h)),
            "ellipse" => FxOp::Ellipse(crate::vfx::Ellipse::from_effect(e, cx, w, h)),
            "echo_glow" | "wonder_glow" => {
                let glow = if e.effect == "echo_glow" { crate::vfx::Glow::echo(e, cx) } else { crate::vfx::Glow::wonder(e, cx) };
                let boxes = glow.parts.iter().map(|&(r, _)| gaussian_boxes(w, h, r, r)).collect();
                FxOp::Glow { glow, boxes }
            }
            "turbulent_displace" => FxOp::Turbulent(crate::vfx::Turbulent::from_effect(e, cx, w, h)),
            "cell_pattern" => FxOp::CellPattern(crate::vfx::CellPattern::from_effect(e, cx)),
            "light_leaks" => FxOp::LightLeaks(crate::vfx::LightLeaks::from_effect(e, cx, w, h)),
            "volumetric_rays" => FxOp::VolumetricRays(crate::vfx::VolumetricRays::from_effect(e, cx, w, h)),
            // by another layer it needs that track, which only the CPU path sees: None keeps it there
            "gradient_wipe_legacy" if crate::vfx::chv(e, "layer") == 0 => FxOp::GradientWipe {
                completion: crate::vfx::fv(e, "completion", cx) / 100.0,
                soft: crate::vfx::fv(e, "softness", cx) / 100.0,
                invert: crate::vfx::bv(e, "invert"),
            },
            "brush_strokes" => FxOp::BrushStrokes(crate::vfx::BrushStrokes::from_effect(e, cx)),
            "block_dissolve" => FxOp::BlockDissolve(crate::vfx::BlockDissolve::from_effect(e, cx)),
            "linear_wipe_legacy" => FxOp::LinearWipe(crate::vfx::LinearWipe::from_effect(e, cx, w, h)),
            "roughen_edges" => {
                let edges = crate::vfx::RoughenEdges::from_effect(e, cx);
                FxOp::RoughenEdges { edges, boxes: edges.map(|r| gaussian_boxes(w, h, r.border * 0.5, r.border * 0.5)).unwrap_or_default() }
            }
            "color_emboss" => FxOp::ColorEmboss(crate::vfx::ColorEmboss::from_effect(e, cx)),
            "long_shadow" => FxOp::LongShadow {
                shadow: crate::vfx::LongShadow::from_effect(e, cx, w, h),
                soften: gaussian_boxes(w, h, crate::vfx::LONG_SHADOW_SOFTEN, crate::vfx::LONG_SHADOW_SOFTEN),
            },
            "magnify" | "magnify_legacy" => FxOp::Magnify(crate::vfx::Magnify::from_effect(e, cx, w, h)),
            "glint" => FxOp::Glint(crate::vfx::Glint::from_effect(e, cx, w, h)),
            "edge_glow" => {
                let glow = crate::vfx::EdgeGlow::from_effect(e, cx);
                let width_boxes = if glow.width > 1.0 { gaussian_boxes(w, h, glow.width * 0.5, glow.width * 0.5) } else { Default::default() };
                FxOp::EdgeGlow { glow, width_boxes, halo_boxes: gaussian_boxes(w, h, glow.r, glow.r) }
            }
            "corner_pin" => {
                let q = [
                    crate::effects::point_wh(e, "upper_left", cx, w, h),
                    crate::effects::point_wh(e, "upper_right", cx, w, h),
                    crate::effects::point_wh(e, "lower_right", cx, w, h),
                    crate::effects::point_wh(e, "lower_left", cx, w, h),
                ];
                let h_fwd = filmcraft_geom::Homography::square_to_quad(q)?;
                let inv = h_fwd.inverse()?;
                FxOp::HomographyWarp { inv_h: inv.to_f32(), src_size: [w as f32, h as f32], clip_unit: true, edges: 0 }
            }
            "fc_bounce" => FxOp::ShutterAffine(crate::vfx::CraftShutterAffine::from_bounce(e, cx, w, h)?),
            "fc_shake" => FxOp::ShutterAffine(crate::vfx::CraftShutterAffine::from_shake(e, cx, w, h)?),
            "fc_turbulence" => FxOp::CraftTurbulence(crate::vfx::CraftTurbulence::from_effect(e, cx, w, h)?),
            "fc_displace" => FxOp::CraftDisplace(crate::vfx::CraftDisplace::from_effect(e, cx)?),
            "fc_glow" => {
                let glow = crate::vfx::CraftGlow::from_effect(e, cx)?;
                let b0 = gaussian_boxes(w, h, (glow.radius * 0.2 * 0.5).max(0.5), (glow.radius * 0.2 * 0.5).max(0.5));
                let b1 = gaussian_boxes(w, h, (glow.radius * 0.5 * 0.5).max(0.5), (glow.radius * 0.5 * 0.5).max(0.5));
                let b2 = gaussian_boxes(w, h, (glow.radius * 1.0 * 0.5).max(0.5), (glow.radius * 1.0 * 0.5).max(0.5));
                FxOp::CraftGlow { glow, boxes: [b0, b1, b2] }
            }
            "planar_tracker" => crate::planar::eval_planar_gpu(e, cx, w, h)?,
            _ => return None,
        })
    }

    fn crop_rect(w: usize, h: usize, l: f32, t: f32, r: f32, b: f32, feather: f32) -> FxOp {
        let (w, h) = (w as f32, h as f32);
        FxOp::Crop { x0: l * w, x1: w * (1.0 - r), y0: t * h, y1: h * (1.0 - b), feather: feather.max(0.0) }
    }

    /// Whether the GPU shader reproduces [`apply`](Self::apply) for this op: every number finite
    /// (the CPU's NaN / infinity behaviour is left to the CPU) and resamples that the CPU does
    /// not pre-filter.
    pub fn gpu_ok(&self) -> bool {
        let fin = |v: &[f32]| v.iter().all(|x| x.is_finite());
        match self {
            FxOp::BrightnessContrast { br, co } => fin(&[*br, *co]),
            FxOp::ProcAmp { br, co, hue, sat } => fin(&[*br, *co, *hue, *sat]),
            FxOp::Tint { black, white, amount } => fin(black) && fin(white) && amount.is_finite(),
            FxOp::BlackWhite | FxOp::HFlip | FxOp::VFlip => true,
            FxOp::ColorBalance { sh, md, hi, .. } => fin(sh) && fin(md) && fin(hi),
            FxOp::ThreeWay { sh, md, hi, range, sat } => fin(sh) && fin(md) && fin(hi) && fin(range) && sat.is_finite(),
            FxOp::LeaveColor { amount, key_hue, tol, soft } => fin(&[*amount, *key_hue, *tol, *soft]),
            FxOp::ChangeToColor { from_hue, to_hue, tol, soft } => fin(&[*from_hue, *to_hue, *tol, *soft]),
            FxOp::ColorPass { key, sim, .. } => fin(key) && sim.is_finite(),
            FxOp::Gamma { g } => g.is_finite(),
            FxOp::Levels { ib, iw, ob, ow, g } => fin(&[*ib, *iw, *ob, *ow, *g]),
            FxOp::Extract { lo, hi, soft, .. } => fin(&[*lo, *hi, *soft]),
            FxOp::Invert { blend, .. } => blend.is_finite(),
            FxOp::Posterize { n } => n.is_finite(),
            FxOp::Gaussian { .. } => true,
            FxOp::DirectionalBlur { dx, dy, .. } => fin(&[*dx, *dy]),
            FxOp::Bokeh { boost, threshold, sides, rot, rr, rings, .. } => fin(&[*boost, *threshold, *rot, *rr]) && *sides <= 8 && *rings <= 12,
            FxOp::Unsharp { amount, threshold, .. } => fin(&[*amount, *threshold]),
            FxOp::Crop { x0, x1, y0, y1, feather } => fin(&[*x0, *x1, *y0, *y1, *feather]),
            FxOp::Resample(r) => resample_gpu_ok(r),
            FxOp::MotionResample { samples, .. } => samples.len() <= 21 && samples.iter().all(resample_gpu_ok),
            FxOp::Mirror { cx, cy, nx, ny } => fin(&[*cx, *cy, *nx, *ny]),
            FxOp::Offset { dx, dy, blend } => fin(&[*dx, *dy, *blend]),
            FxOp::AscCdl { slope, offset, power, sat } => fin(slope) && fin(offset) && fin(power) && sat.is_finite(),
            FxOp::ChannelMix { m } => m.iter().all(|r| fin(r)),
            FxOp::ColorReplace { sim, target, replace, replace_hsl, .. } => sim.is_finite() && fin(target) && fin(replace) && fin(replace_hsl),
            FxOp::AlphaAdjust { opacity, .. } => opacity.is_finite(),
            FxOp::Vignette { amount, midpoint, roundness, feather, target } => fin(&[*amount, *midpoint, *roundness, *feather]) && fin(target),
            FxOp::VideoLimiter { max, comp, axis, warning_color, .. } => *axis <= 3 && max.is_finite() && comp.is_finite() && fin(warning_color),
            FxOp::Lumetri { gains, exposure, contrast, hl, sh, wh, bl, sat, faded, vib, st, ht, va, vmid, vround, vfeather, aspect, gpu_capable, .. } => {
                *gpu_capable
                    && fin(gains)
                    && fin(&[*exposure, *contrast, *hl, *sh, *wh, *bl, *sat, *faded, *vib])
                    && fin(st)
                    && fin(ht)
                    && fin(&[*va, *vmid, *vround, *vfeather, *aspect])
            }
            FxOp::RgbSplit { amt, ang, center, blend, .. } => fin(&[*amt, *ang, *blend]) && fin(center),
            // the shader keeps a tile's index in u32 and a block size in f32
            FxOp::Mosaic { bx, by, soft } => *bx <= 1 << 20 && *by <= 1 << 20 && soft.is_finite(),
            FxOp::Noise { amt, grain, .. } => amt.is_finite() && grain.is_finite(),
            FxOp::ChannelBlur { .. } => true,
            FxOp::Warp(m) => m.finite(),
            FxOp::AlphaGlow { glow, .. } => glow.is_none_or(|g| [g.r, g.bright].iter().chain(&g.start).chain(&g.end).all(|v| v.is_finite())),
            FxOp::Gradient(g) => {
                g.scatter.is_finite()
                    && [g.start, g.v].iter().flatten().chain(&g.start_color).chain(&g.end_color).chain(&[g.gamma, g.blend]).all(|v| v.is_finite())
            }
            FxOp::Checkerboard(c) => c.anchor.iter().chain(&c.cell).chain(&c.color).chain(&[c.feather, c.opacity]).all(|v| v.is_finite()),
            FxOp::Ellipse(el) => el.center.iter().chain(&el.radii).chain(&el.inside).chain(&el.outside).chain(&[el.thickness, el.soft]).all(|v| v.is_finite()),
            FxOp::Glow { glow: g, .. } => {
                [g.threshold, g.soft, g.sat, g.tint_k, g.gain].iter().chain(&g.tint).chain(g.retint.iter().flatten()).all(|v| v.is_finite())
                    && g.parts.iter().all(|(r, wgt)| r.is_finite() && wgt.is_finite())
            }
            // the shader's noise lattice and pixel hash work in i32 cells
            FxOp::Turbulent(t) => t.is_none_or(|t| {
                [t.amount, t.size, t.cplx, t.wh[0], t.wh[1]].iter().chain(&t.o).chain(&t.ev).all(|v| v.is_finite())
                    && (t.wh[0] / t.size + t.o[0].abs() + t.ev[0].abs()).abs() < 1e8
                    && (t.wh[1] / t.size + t.o[1].abs() + t.ev[1].abs()).abs() < 1e8
            }),
            FxOp::CellPattern(c) => {
                [c.contrast, c.disperse, c.size, c.evo].iter().chain(&c.off).all(|v| v.is_finite()) && c.off.iter().all(|o| (o / c.size).abs() < 1e8)
            }
            FxOp::GradientWipe { completion, soft, .. } => completion.is_finite() && soft.is_finite(),
            FxOp::BrushStrokes(b) => b.is_none_or(|b| [b.angle, b.size, b.len, b.rnd, b.blend, b.cell].iter().all(|v| v.is_finite())),
            FxOp::BlockDissolve(b) => [b.completion, b.feather, b.block[0], b.block[1]].iter().all(|v| v.is_finite()) && b.block.iter().all(|v| *v < 1e8),
            FxOp::LinearWipe(l) => [l.completion, l.d[0], l.d[1], l.lo, l.ext, l.soft].iter().all(|v| v.is_finite()),
            FxOp::RoughenEdges { edges, .. } => edges.is_none_or(|r| {
                [r.border, r.sharp, r.infl, r.scale, r.stretch, r.cplx, r.evo].iter().chain(&r.off).chain(&r.edge_color).all(|v| v.is_finite())
                    && r.off.iter().all(|o| o.abs() < 1e7)
            }),
            FxOp::ColorEmboss(c) => [c.d[0], c.d[1], c.contrast, c.blend].iter().all(|v| v.is_finite()),
            FxOp::LongShadow { shadow, .. } => shadow.is_none_or(|l| [l.d[0], l.d[1], l.len, l.reach, l.opacity].iter().chain(&l.color).all(|v| v.is_finite())),
            FxOp::VolumetricRays(v) => v.c.iter().all(|x| x.is_finite()) && [v.len, v.intensity, v.threshold].iter().chain(&v.color).all(|x| x.is_finite()),
            FxOp::LightLeaks(l) => [l.intensity, l.scale, l.t].iter().chain(&l.c1).chain(&l.c2).chain(&l.dir).all(|v| v.is_finite()) && l.t.abs() < 1e7,
            FxOp::Magnify(m) => [m.c[0], m.c[1], m.m].iter().all(|v| v.is_finite()) && [m.r, m.feather, m.opacity].iter().all(|v| v.is_finite()),
            FxOp::Glint(g) => {
                [g.threshold, g.len, g.reach, g.intensity, g.colorize].iter().chain(&g.color).all(|v| v.is_finite())
                    && g.dirs.iter().all(|d| d.0.is_finite() && d.1.is_finite())
            }
            FxOp::EdgeGlow { glow: g, .. } => [g.threshold, g.width, g.r, g.intensity].iter().chain(&g.color).all(|v| v.is_finite()),
            FxOp::LensFlare(l) => {
                l.k.is_finite()
                    && l.tint.iter().all(|v| v.is_finite())
                    && [l.c[0], l.c[1], l.scale].iter().all(|v| v.is_finite())
                    && l.ghosts.iter().all(|(c, r, _)| c[0].is_finite() && c[1].is_finite() && r.is_finite())
            }
            FxOp::HomographyWarp { inv_h, src_size, .. } => inv_h.iter().all(|v| v.is_finite()) && src_size.iter().all(|v| v.is_finite()),
            FxOp::ShutterAffine(s) => s.samples.iter().all(|(m, op)| m.iter().all(|v| v.is_finite()) && op.is_finite()),
            FxOp::CraftTurbulence(t) => [t.amount, t.size, t.cplx, t.tau, t.ox, t.oy].iter().all(|v| v.is_finite()) && t.size > 0.0,
            FxOp::CraftDisplace(d) => [d.mh, d.mv, d.size, d.speed, d.t].iter().all(|v| v.is_finite()) && d.size > 0.0,
            FxOp::CraftGlow { glow: g, .. } => {
                [g.lo, g.hi, g.tol, g.radius, g.chroma, g.sat, g.hot, g.gain]
                    .iter()
                    .chain(&g.key)
                    .chain(&g.custom)
                    .chain(&g.grad_inner)
                    .chain(&g.grad_outer)
                    .all(|v| v.is_finite())
            }
            FxOp::OpacityMasks { masks } => {
                let total_pts: usize = masks.iter().map(|m| m.pts.len()).sum();
                total_pts <= 4096 && masks.len() <= 64
            }
        }
    }

    /// The CPU reference.
    pub fn apply(&self, img: &mut Image) {
        if img.w == 0 || img.h == 0 {
            return;
        }
        match self {
            FxOp::RgbSplit { amt, radial, ang, center, blend } => crate::vfx::rgb_split_px(img, *amt, *radial, *ang, *center, *blend),
            FxOp::Mosaic { bx, by, soft } => crate::vfx::mosaic_px(img, *bx as usize, *by as usize, *soft),
            FxOp::Noise { amt, colored, clip, grain, frame } => crate::vfx::noise_px(img, *amt, *colored, *clip, *grain, *frame),
            FxOp::Warp(m) => crate::effects::warp(img, |x, y| m.map(x, y)),
            FxOp::AlphaGlow { glow, .. } => {
                if let Some(g) = glow {
                    g.apply(img);
                }
            }
            FxOp::LensFlare(l) => l.apply(img),
            FxOp::Gradient(g) => g.apply(img),
            FxOp::Checkerboard(c) => c.apply(img),
            FxOp::Ellipse(el) => el.apply(img),
            FxOp::Glow { glow, .. } => glow.apply(img),
            FxOp::EdgeGlow { glow, .. } => glow.apply(img),
            FxOp::Glint(g) => g.apply(img),
            FxOp::Magnify(m) => m.apply(img),
            FxOp::Turbulent(t) => {
                if let Some(t) = t {
                    crate::effects::warp(img, |x, y| t.map(x, y));
                }
            }
            FxOp::CellPattern(c) => c.apply(img),
            FxOp::LightLeaks(l) => l.apply(img),
            FxOp::VolumetricRays(v) => v.apply(img),
            FxOp::ColorEmboss(c) => c.apply(img),
            FxOp::GradientWipe { completion: c, soft, invert } => {
                if *c > 0.0 {
                    img.px.par_chunks_mut(4).for_each(|p| {
                        let mut g = linear_to_srgb(luma709(p[0], p[1], p[2]).clamp(0.0, 1.0));
                        if *invert {
                            g = 1.0 - g;
                        }
                        let a = crate::vfx::wipe_alpha(g, *c, *soft);
                        for v in p.iter_mut() {
                            *v *= a;
                        }
                    });
                }
            }
            FxOp::BrushStrokes(b) => {
                if let Some(b) = b {
                    b.apply(img);
                }
            }
            FxOp::BlockDissolve(b) => b.apply(img),
            FxOp::LinearWipe(l) => l.apply(img),
            FxOp::RoughenEdges { edges, .. } => {
                if let Some(r) = edges {
                    r.apply(img);
                }
            }
            FxOp::LongShadow { shadow, .. } => {
                if let Some(l) = shadow {
                    l.apply(img);
                }
            }
            FxOp::HomographyWarp { inv_h, src_size, clip_unit, edges } => {
                let src = img.clone();
                let w = img.w;
                let (sw, sh) = (src_size[0], src_size[1]);
                img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    let py = y as f32 + 0.5;
                    for x in 0..w {
                        let px = x as f32 + 0.5;
                        let denom = inv_h[6] * px + inv_h[7] * py + inv_h[8];
                        if denom.abs() < 1e-6 {
                            row[x * 4..x * 4 + 4].fill(0.0);
                            continue;
                        }
                        let u = (inv_h[0] * px + inv_h[1] * py + inv_h[2]) / denom;
                        let v = (inv_h[3] * px + inv_h[4] * py + inv_h[5]) / denom;
                        if *clip_unit {
                            if u < -1e-3 || v < -1e-3 || u > 1.0 + 1e-3 || v > 1.0 + 1e-3 {
                                row[x * 4..x * 4 + 4].fill(0.0);
                            } else {
                                row[x * 4..x * 4 + 4].copy_from_slice(&src.sample_bilinear(u * sw, v * sh));
                            }
                        } else {
                            let sampled = match *edges {
                                1 => src.sample_bilinear_clamped(u, v),
                                _ => src.sample_bilinear(u, v),
                            };
                            row[x * 4..x * 4 + 4].copy_from_slice(&sampled);
                        }
                    }
                });
            }
            FxOp::ShutterAffine(s) => s.apply(img),
            FxOp::CraftTurbulence(t) => t.apply(img),
            FxOp::CraftDisplace(d) => d.apply(img),
            FxOp::CraftGlow { glow, .. } => glow.apply(img),
            FxOp::OpacityMasks { masks } => {
                if let Some(cov) = crate::mask::coverage(masks, img.w, img.h) {
                    img.px.par_chunks_mut(4).zip(cov.par_iter()).for_each(|(p, &c)| {
                        for v in p.iter_mut() {
                            *v *= c;
                        }
                    });
                }
            }
            FxOp::ChannelBlur { radii, repeat } => {
                for (ch, (rx, ry)) in radii.iter().enumerate() {
                    if rx.is_empty() && ry.is_empty() {
                        continue;
                    }
                    // `vfx::blur::blur_channel`: the channel alone as an image, blurred, put back
                    let mut plane = Image { w: img.w, h: img.h, px: img.px.as_chunks::<4>().0.iter().flat_map(|p| [p[ch], 0.0, 0.0, 0.0]).collect() };
                    crate::effects::box_blur(&mut plane, rx, ry, *repeat);
                    img.px.par_chunks_mut(4).zip(plane.px.par_chunks(4)).for_each(|(p, q)| p[ch] = q[0]);
                }
            }
            FxOp::BrightnessContrast { br, co } => {
                let (br, co) = (*br, *co);
                img.map_rgb(|c, _, _| {
                    let c = enc(c);
                    dec(c.map(|v| (v - 0.5) * co + 0.5 + br))
                });
            }
            FxOp::ProcAmp { br, co, hue, sat } => {
                let (br, co, hue, sat) = (*br, *co, *hue, *sat);
                img.map_rgb(|c, _, _| {
                    let c = enc(c);
                    let mut hsl = rgb_to_hsl(c[0], c[1], c[2]);
                    hsl[0] = (hsl[0] + hue).rem_euclid(1.0);
                    hsl[1] = (hsl[1] * sat).clamp(0.0, 1.0);
                    let c = hsl_to_rgb(hsl[0], hsl[1], hsl[2]);
                    dec(c.map(|v| (v - 0.5) * co + 0.5 + br))
                });
            }
            FxOp::Tint { black: bl, white: wh, amount } => {
                let amt = *amount;
                img.map_rgb(|c, _, _| {
                    let l = linear_to_srgb(luma709(c[0], c[1], c[2]).max(0.0));
                    let t = [bl[0] + (wh[0] - bl[0]) * l, bl[1] + (wh[1] - bl[1]) * l, bl[2] + (wh[2] - bl[2]) * l];
                    let e = enc(c);
                    dec([e[0] + (t[0] - e[0]) * amt, e[1] + (t[1] - e[1]) * amt, e[2] + (t[2] - e[2]) * amt])
                });
            }
            FxOp::BlackWhite => img.map_rgb(|c, _, _| {
                let l = luma709(c[0], c[1], c[2]);
                [l, l, l]
            }),
            FxOp::ColorBalance { sh, md, hi, preserve } => {
                let preserve = *preserve;
                img.map_rgb(|c, _, _| {
                    let c = enc(c);
                    let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                    let ws = (1.0 - l).powi(2);
                    let wh = l.powi(2);
                    let wm = 1.0 - ws - wh;
                    let mut o = [0.0; 3];
                    for k in 0..3 {
                        o[k] = c[k] + sh[k] * ws + md[k] * wm.max(0.0) + hi[k] * wh;
                    }
                    if preserve {
                        let l2 = 0.2126 * o[0] + 0.7152 * o[1] + 0.0722 * o[2];
                        let d = l - l2;
                        o = o.map(|v| v + d);
                    }
                    dec(o)
                });
            }
            FxOp::ThreeWay { sh, md, hi, range, sat } => {
                if self.is_identity_three_way() {
                    return;
                }
                let (sh, md, hi, range, sat) = (*sh, *md, *hi, *range, *sat);
                let ramp = |l: f32, lo: f32, hi: f32| {
                    let t = ((l - lo) / (hi - lo).max(1e-4)).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                };
                img.map_rgb(|c, _, _| {
                    let e = enc(c);
                    let l = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
                    let (mut ws, mut wh) = (1.0 - ramp(l, range[0], range[1]), ramp(l, range[2], range[3]));
                    // overlapping ranges (shadow edge above the highlight edge) share the pixel: weights sum to 1
                    let wm = (1.0 - ws - wh).max(0.0);
                    let total = ws + wm + wh;
                    ws /= total;
                    wh /= total;
                    let wm = wm / total;
                    let lvl = sh[3] * ws + md[3] * wm + hi[3] * wh;
                    let mut o = [0.0; 3];
                    for k in 0..3 {
                        o[k] = e[k] + sh[k] * ws + md[k] * wm + hi[k] * wh + lvl;
                    }
                    let l2 = 0.2126 * o[0] + 0.7152 * o[1] + 0.0722 * o[2];
                    // decoded without the upper clamp: values above 1 (HDR) keep their headroom
                    o.map(|v| filmcraft_color::srgb_to_linear((l2 + (v - l2) * sat).max(0.0)))
                });
            }
            FxOp::LeaveColor { amount, key_hue, tol, soft } => {
                let (amt, kh, tol, soft) = (*amount, *key_hue, *tol, *soft);
                img.map_rgb(|c, _, _| {
                    let ec = enc(c);
                    let h = rgb_to_hsl(ec[0], ec[1], ec[2])[0];
                    let d = (h - kh).abs().min(1.0 - (h - kh).abs()) * 2.0;
                    let keep = 1.0 - ((d - tol) / soft).clamp(0.0, 1.0);
                    let l = luma709(c[0], c[1], c[2]);
                    let k = amt * (1.0 - keep);
                    [c[0] + (l - c[0]) * k, c[1] + (l - c[1]) * k, c[2] + (l - c[2]) * k]
                });
            }
            FxOp::ChangeToColor { from_hue: fh, to_hue: th, tol, soft } => {
                let (fh, th, tol, soft) = (*fh, *th, *tol, *soft);
                img.map_rgb(|c, _, _| {
                    let ec = enc(c);
                    let mut hsl = rgb_to_hsl(ec[0], ec[1], ec[2]);
                    let d = (hsl[0] - fh).abs().min(1.0 - (hsl[0] - fh).abs());
                    let w = 1.0 - ((d - tol) / soft).clamp(0.0, 1.0);
                    hsl[0] = (hsl[0] + (th - fh) * w).rem_euclid(1.0);
                    dec(hsl_to_rgb(hsl[0], hsl[1], hsl[2]))
                });
            }
            FxOp::ColorPass { key, sim, reverse } => {
                let (sim, rev) = (*sim, *reverse);
                img.map_rgb(|c, _, _| {
                    let ec = enc(c);
                    let d = ((ec[0] - key[0]).powi(2) + (ec[1] - key[1]).powi(2) + (ec[2] - key[2]).powi(2)).sqrt();
                    let pass = (d <= sim * 1.2) != rev;
                    if pass {
                        c
                    } else {
                        let l = luma709(c[0], c[1], c[2]);
                        [l, l, l]
                    }
                });
            }
            FxOp::Gamma { g } => {
                let g = *g;
                img.map_rgb(|c, _, _| dec(enc(c).map(|v| v.max(0.0).powf(g))));
            }
            FxOp::Levels { ib, iw, ob, ow, g } => {
                let (ib, iw, ob, ow, g) = (*ib, *iw, *ob, *ow, *g);
                img.map_rgb(|c, _, _| dec(enc(c).map(|v| ob + (((v - ib) / (iw - ib)).clamp(0.0, 1.0)).powf(g) * (ow - ob))));
            }
            FxOp::Extract { lo, hi, soft, invert } => {
                let (lo, hi, soft, inv) = (*lo, *hi, *soft, *invert);
                img.map_rgb(|c, _, _| {
                    let l = linear_to_srgb(luma709(c[0], c[1], c[2]).max(0.0));
                    let inside = if soft <= 0.0 {
                        // Match the feathered function's limiting value at the cutoffs.
                        if l > lo && l < hi { 1.0 } else { 0.0 }
                    } else {
                        ((l - lo) / soft).clamp(0.0, 1.0).min(((hi - l) / soft).clamp(0.0, 1.0))
                    };
                    let v = if inv { 1.0 - inside } else { inside };
                    [v, v, v]
                });
            }
            FxOp::Invert { channel, blend } => {
                let (ch, blend) = (*channel, *blend);
                if ch == 4 {
                    img.px.par_chunks_mut(4).for_each(|p| {
                        let a = p[3];
                        let na = 1.0 - a;
                        let k = if a > 1e-6 { na / a } else { 0.0 };
                        for c in &mut p[..3] {
                            *c *= k;
                        }
                        p[3] = na * (1.0 - blend) + a * blend;
                    });
                } else {
                    img.map_rgb(|c, _, _| {
                        let ec = enc(c);
                        let mut o = ec;
                        for k in 0..3 {
                            if ch == 0 || ch as usize == k + 1 {
                                o[k] = 1.0 - ec[k];
                            }
                        }
                        dec([o[0] + (ec[0] - o[0]) * blend, o[1] + (ec[1] - o[1]) * blend, o[2] + (ec[2] - o[2]) * blend])
                    });
                }
            }
            FxOp::Posterize { n } => {
                let n = *n;
                img.map_rgb(|c, _, _| dec(enc(c).map(|v| (v * n).round() / n)));
            }
            FxOp::Gaussian { rx, ry, repeat } => crate::effects::box_blur(img, rx, ry, *repeat),
            FxOp::DirectionalBlur { dx, dy, steps } => crate::effects::directional_taps(img, *dx, *dy, *steps as usize),
            FxOp::Bokeh { levels, boost, threshold, sides, rot, rr, rings } => {
                if *rings > 0 {
                    crate::vfx::bokeh(img, *levels, *boost, *threshold, *sides, *rot, *rr, *rings);
                }
            }
            FxOp::Unsharp { rx, ry, amount, threshold } => crate::effects::unsharp_boxes(img, rx, ry, *amount, *threshold),
            FxOp::Crop { x0, x1, y0, y1, feather } => crate::effects::crop_px(img, *x0, *x1, *y0, *y1, *feather),
            FxOp::Resample(r) => {
                if r.is_identity(img.w as u32, img.h as u32) {
                    return;
                }
                let out = match (&r.inv, r.rect[0]) {
                    (Some(m), u32::MAX) => img.transformed(img.w, img.h, m), // non-finite fallback (CPU only)
                    (Some(inv), _) => resample_cpu(img, r.levels, inv, r.rect),
                    (None, _) => Image::new(img.w, img.h),
                };
                *img = out;
                img.scale_alpha(r.opacity);
            }
            FxOp::MotionResample { levels, samples } => {
                if samples.is_empty() {
                    return;
                }
                let mut cur = img.clone();
                for _ in 0..*levels {
                    if cur.w < 2 || cur.h < 2 {
                        break;
                    }
                    cur = cur.downsample2();
                }
                let (w, h) = (img.w, img.h);
                let (sw, sh) = (cur.w as f64, cur.h as f64);
                let inv_n = 1.0 / samples.len() as f32;
                let mut out = Image::new(w, h);
                out.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    let py = y as f64 + 0.5;
                    let yu = y as u32;
                    for x in 0..w {
                        let px = x as f64 + 0.5;
                        let xu = x as u32;
                        let mut acc = [0.0f32; 4];
                        for s in samples {
                            let Some(inv) = &s.inv else { continue };
                            if xu < s.rect[0] || xu >= s.rect[1] || yu < s.rect[2] || yu >= s.rect[3] {
                                continue;
                            }
                            let u = inv.a * px + inv.c * py + inv.e;
                            let v = inv.b * px + inv.d * py + inv.f;
                            if u < -1.0 || v < -1.0 || u > sw + 1.0 || v > sh + 1.0 {
                                continue;
                            }
                            let q = cur.sample_bilinear(u as f32, v as f32);
                            let op = if (s.opacity - 1.0).abs() < 1e-6 { 1.0 } else { s.opacity };
                            for k in 0..4 {
                                acc[k] += q[k] * op;
                            }
                        }
                        for k in 0..4 {
                            row[x * 4 + k] = acc[k] * inv_n;
                        }
                    }
                });
                *img = out;
            }
            FxOp::HFlip => {
                let w = img.w;
                img.px.par_chunks_mut(w * 4).for_each(|row| {
                    for x in 0..w / 2 {
                        for k in 0..4 {
                            row.swap(x * 4 + k, (w - 1 - x) * 4 + k);
                        }
                    }
                });
            }
            FxOp::VFlip => {
                let (w, h) = (img.w, img.h);
                for y in 0..h / 2 {
                    let (a, bb) = img.px.split_at_mut((h - 1 - y) * w * 4);
                    a[y * w * 4..(y + 1) * w * 4].swap_with_slice(&mut bb[..w * 4]);
                }
            }
            FxOp::Mirror { cx, cy, nx, ny } => {
                let (c, n) = ((*cx as f64, *cy as f64), (*nx as f64, *ny as f64));
                let src = img.clone();
                let w = img.w;
                img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    for x in 0..w {
                        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                        let d = (px - c.0) * n.0 + (py - c.1) * n.1;
                        if d > 0.0 {
                            let (rx, ry) = (px - 2.0 * d * n.0, py - 2.0 * d * n.1);
                            row[x * 4..x * 4 + 4].copy_from_slice(&src.sample_bilinear(rx as f32, ry as f32));
                        }
                    }
                });
            }
            FxOp::Offset { dx, dy, blend } => {
                let (dx, dy, blend) = (*dx as f64, *dy as f64, *blend);
                let src = img.clone();
                let (w, h) = (img.w as f64, img.h as f64);
                let wi = img.w;
                img.px.par_chunks_mut(wi * 4).enumerate().for_each(|(y, row)| {
                    for x in 0..wi {
                        let u = (x as f64 + 0.5 - dx).rem_euclid(w);
                        let v = (y as f64 + 0.5 - dy).rem_euclid(h);
                        let p = src.sample_bilinear_clamped(u as f32, v as f32);
                        let o = src.get(x, y);
                        for k in 0..4 {
                            row[x * 4 + k] = p[k] + (o[k] - p[k]) * blend;
                        }
                    }
                });
            }
            FxOp::AscCdl { slope, offset, power, sat } => {
                let (s, o, pw, sat) = (*slope, *offset, *power, *sat);
                img.map_rgb(|c, _, _| dec(crate::vfx::cdl(enc(c), s, o, pw, sat)));
            }
            FxOp::ChannelMix { m } => {
                let m = *m;
                img.map_rgb(|c, _, _| {
                    let v = enc(c);
                    dec([0, 1, 2].map(|k| (m[k][0] * v[0] + m[k][1] * v[1] + m[k][2] * v[2] + m[k][3]).clamp(0.0, 1.0)))
                });
            }
            FxOp::ColorReplace { sim, solid, target: t, replace: r, replace_hsl: rh } => {
                let (sim, solid) = (*sim, *solid);
                img.map_rgb(|c, _, _| {
                    let v = enc(c);
                    let d = ((v[0] - t[0]).powi(2) + (v[1] - t[1]).powi(2) + (v[2] - t[2]).powi(2)).sqrt();
                    let k = 1.0 - crate::vfx::smoothstep(sim * 0.85, sim.max(1e-4), d);
                    if k <= 0.0 {
                        return c;
                    }
                    let target = if solid {
                        [r[0], r[1], r[2]]
                    } else {
                        let l = rgb_to_hsl(v[0], v[1], v[2])[2];
                        hsl_to_rgb(rh[0], rh[1], l)
                    };
                    dec(crate::vfx::lerp3(v, target, k))
                });
            }
            FxOp::AlphaAdjust { opacity, ignore, invert, mask_only } => {
                let (op, ignore, invert, mask_only) = (*opacity, *ignore, *invert, *mask_only);
                img.px.par_chunks_mut(4).for_each(|p| {
                    let c = Image::unpremul([p[0], p[1], p[2], p[3]]);
                    let mut a = if ignore { 1.0 } else { p[3] };
                    if invert {
                        a = 1.0 - a;
                    }
                    a = (a * op).clamp(0.0, 1.0);
                    if mask_only {
                        let g = filmcraft_color::srgb_to_linear(a);
                        p.copy_from_slice(&[g, g, g, 1.0]);
                    } else {
                        p.copy_from_slice(&[c[0] * a, c[1] * a, c[2] * a, a]);
                    }
                });
            }
            FxOp::Vignette { amount, midpoint, roundness, feather, target } => {
                let (amt, mid, round, feather, target) = (*amount, *midpoint, *roundness, *feather, *target);
                if !amt.is_finite() || !mid.is_finite() || !round.is_finite() || !feather.is_finite() || !target.iter().all(|c| c.is_finite()) {
                    return;
                }
                if amt.abs() < 1e-5 {
                    return;
                }
                let (w, h) = (img.w as f32, img.h as f32);
                let aspect = w / h;
                img.map_rgb(|c, x, y| {
                    let mut nx = (x as f32 + 0.5) / w * 2.0 - 1.0;
                    let ny = (y as f32 + 0.5) / h * 2.0 - 1.0;
                    // roundness 100 = circle; 0 = an ellipse following the frame; −100 = squarer
                    if round > 0.0 {
                        nx *= 1.0 + (aspect - 1.0) * round;
                    }
                    let p = if round < 0.0 { 2.0 + (-round) * 6.0 } else { 2.0 };
                    // 0 at the centre, 1 at the corners
                    let d = (nx.abs().powf(p) + ny.abs().powf(p)).powf(1.0 / p) / 2f32.powf(1.0 / p);
                    let edge = crate::vfx::smoothstep(mid - feather * 0.5, mid + feather * 0.5, d);
                    dec(crate::vfx::lerp3(enc(c), target, edge * amt.abs()))
                });
            }
            FxOp::VideoLimiter { max, comp, axis, warn, warning_color } => {
                let (max, comp, axis, warn, wc) = (*max, *comp, *axis, *warn, *warning_color);
                if !max.is_finite() || !comp.is_finite() || !wc.iter().all(|c| c.is_finite()) {
                    return;
                }
                img.map_rgb(|c, _, _| {
                    let v = [linear_to_enc(c[0]), linear_to_enc(c[1]), linear_to_enc(c[2])];
                    let out = limit(v, max, comp, axis);
                    if warn && v.iter().zip(&out).any(|(a, b)| (a - b).abs() > 1e-4) {
                        return wc;
                    }
                    out.map(enc_to_linear)
                });
            }
            FxOp::Lumetri {
                gains,
                exposure,
                contrast,
                hl,
                sh,
                wh,
                bl,
                sat,
                creative_on,
                faded,
                vib,
                st,
                ht,
                vignette_on,
                va,
                vmid,
                vround,
                vfeather,
                aspect,
                ..
            } => {
                let gains = *gains;
                let (exposure, contrast, hl, sh, wh, bl, sat) = (*exposure, *contrast, *hl, *sh, *wh, *bl, *sat);
                let (creative_on, faded, vib, st, ht) = (*creative_on, *faded, *vib, *st, *ht);
                let (vignette_on, va, vmid, vround, vfeather, aspect) = (*vignette_on, *va, *vmid, *vround, *vfeather, *aspect);
                let (w, h) = (img.w as f32, img.h as f32);
                img.map_rgb(|c, x, y| {
                    // white balance + exposure in linear light
                    let lin = [c[0] * gains[0] * exposure, c[1] * gains[1] * exposure, c[2] * gains[2] * exposure];
                    let mut v = enc(lin);
                    // whites / blacks: endpoints
                    let b0 = -bl * 0.15;
                    let w0 = 1.0 - wh * 0.15;
                    v = v.map(|q| (q - b0) / (w0 - b0).max(1e-3));
                    // highlights / shadows: luma-weighted lift/compress, hue preserving
                    let l = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
                    let ws = (1.0 - l).clamp(0.0, 1.0).powi(3);
                    let whl = l.clamp(0.0, 1.0).powi(3);
                    let nl = (l + sh * 0.35 * ws + hl * 0.35 * whl).max(0.0);
                    // #2094: below LIFT_LUMA_FLOOR the hue-preserving scale is held and the rest is added equally
                    let (k, add) = lift_scale(l, nl);
                    v = v.map(|q| q * k + add);
                    // contrast: smooth S-curve around mid grey
                    if contrast.abs() > 1e-4 {
                        let k = 1.0 + contrast;
                        v = v.map(|q| {
                            let q = q.clamp(0.0, 1.0);
                            let s = q * q * (3.0 - 2.0 * q);
                            if k >= 1.0 { q + (s - q) * (k - 1.0) } else { 0.5 + (q - 0.5) * k }
                        });
                    }
                    // faded film: lift blacks and compress
                    if faded > 0.0 {
                        v = v.map(|q| q * (1.0 - 0.25 * faded) + 0.12 * faded);
                    }
                    // split tone
                    if creative_on {
                        let l2 = (0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]).clamp(0.0, 1.0);
                        for k in 0..3 {
                            v[k] += (st[k] - 0.5) * 0.3 * (1.0 - l2) + (ht[k] - 0.5) * 0.3 * l2;
                        }
                    }
                    // saturation & vibrance
                    let l3 = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
                    let cur_sat = v[0].max(v[1]).max(v[2]) - v[0].min(v[1]).min(v[2]);
                    let s = sat * (1.0 + vib * (1.0 - cur_sat.clamp(0.0, 1.0)));
                    v = v.map(|q| l3 + (q - l3) * s);
                    // vignette
                    if vignette_on && va.abs() > 1e-4 {
                        let nx = (x as f32 / w - 0.5) * 2.0 * lumetri_vignette_aspect(aspect, vround);
                        let ny = (y as f32 / h - 0.5) * 2.0;
                        let d = (nx * nx + ny * ny).sqrt() / std::f32::consts::SQRT_2;
                        let edge = ((d - vmid * 0.9) / (vfeather.max(0.01) * 0.9)).clamp(0.0, 1.0);
                        let e2 = edge * edge * (3.0 - 2.0 * edge);
                        let k = 1.0 + va * 0.2 * e2;
                        v = v.map(|q| if va < 0.0 { q * k.max(0.0) } else { q + (1.0 - q) * (k - 1.0) });
                    }
                    dec(v)
                });
            }
        }
    }
}

/// Horizontal scale of the Color Grading vignette's coordinates for a Roundness of `vround`
/// (−1 … 1) on a frame `aspect` wide. At 0 the vignette is an ellipse that follows the
/// frame; positive values move it towards a circle (1 = a true circle), negative values
/// stretch it into a wider oval. Non-finite or out-of-range input never yields NaN.
pub fn lumetri_vignette_aspect(aspect: f32, vround: f32) -> f32 {
    if !aspect.is_finite() || aspect <= 0.0 || !vround.is_finite() {
        return 1.0;
    }
    aspect.powf(vround.clamp(-1.0, 1.0))
}

/// sRGB encoding that keeps values above 1 (super-whites) instead of clamping them.
#[inline]
fn linear_to_enc(v: f32) -> f32 {
    if v <= 1.0 { filmcraft_color::linear_to_srgb(v.max(0.0)) } else { 1.0 + (v - 1.0) / 2.4 }
}
#[inline]
fn enc_to_linear(v: f32) -> f32 {
    if v <= 1.0 { filmcraft_color::srgb_to_linear(v.max(0.0)) } else { 1.0 + (v - 1.0) * 2.4 }
}

#[inline]
fn knee(v: f32, max: f32, comp: f32) -> f32 {
    let k = max * (1.0 - comp);
    if comp <= 0.0 || v <= k {
        return v.min(max);
    }
    let r = max - k;
    k + r * (1.0 - (-(v - k) / r).exp())
}

pub(crate) fn limit(v: [f32; 3], max: f32, comp: f32, axis: u32) -> [f32; 3] {
    let m = filmcraft_color::Matrix::Bt709;
    let ycc = filmcraft_color::rgb_to_ycbcr(v[0], v[1], v[2], m);
    let (kr, kb) = (0.2126f32, 0.0722f32);
    let to_rgb = |y: f32, cb: f32, cr: f32| {
        let r = y + 2.0 * (1.0 - kr) * cr;
        let b = y + 2.0 * (1.0 - kb) * cb;
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b]
    };
    let (mut y, mut cb, mut cr) = (ycc[0], ycc[1], ycc[2]);
    if axis != 1 {
        y = knee(y.max(0.0), max, comp);
    }
    if axis != 0 {
        // scale chroma so every channel fits 0…max (the gamut of legal R′G′B′)
        let rgb = to_rgb(y, cb, cr);
        let mut s = 1.0f32;
        for &ch in &rgb {
            let d = ch - y;
            if ch > max && d > 1e-6 {
                s = s.min(((max - y) / d).max(0.0));
            }
            if ch < 0.0 && d < -1e-6 {
                s = s.min((y / -d).max(0.0));
            }
        }
        if axis == 3 && s < 1.0 - 1e-4 {
            // smart limit: soft chroma compression rather than a hard cut
            s = knee(s, 1.0, comp.max(0.03)).min(1.0);
        }
        cb *= s;
        cr *= s;
    }
    to_rgb(y, cb, cr).map(|q| q.clamp(0.0, max))
}

/// The body of `Image::transformed` for a precomputed mip halving count, inverse and rectangle.
fn resample_cpu(src: &Image, levels: u32, inv: &Affine, rect: [u32; 4]) -> Image {
    let (w, h) = (src.w, src.h);
    let owned;
    let cur = if levels == 0 {
        src
    } else {
        let mut t = src.clone();
        for _ in 0..levels {
            if t.w < 2 || t.h < 2 {
                break;
            }
            t = t.downsample2();
        }
        owned = t;
        &owned
    };
    let (sw, sh) = (cur.w as f64, cur.h as f64);
    let mut out = Image::new(w, h);
    let [x0, x1, y0, y1] = rect.map(|v| v as usize);
    let (x1, y1) = (x1.min(w), y1.min(h));
    let (x0, y0) = (x0.min(x1), y0.min(y1));
    let axis_aligned = inv.b == 0.0 && inv.c == 0.0;
    out.px.par_chunks_mut(w * 4).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        let py = y as f64 + 0.5;
        for x in x0..x1 {
            let px = x as f64 + 0.5;
            let (u, v) =
                if axis_aligned { (inv.a * px + inv.e, inv.d * py + inv.f) } else { (inv.a * px + inv.c * py + inv.e, inv.b * px + inv.d * py + inv.f) };
            if u < -1.0 || v < -1.0 || u > sw + 1.0 || v > sh + 1.0 {
                continue;
            }
            row[x * 4..x * 4 + 4].copy_from_slice(&cur.sample_bilinear(u as f32, v as f32));
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ParamValue, find_effect};
    use filmcraft_time::Tick;

    #[test]
    fn extract_zero_softness_has_no_fractional_edge() {
        let cx = FxCtx {
            t: Tick::ZERO,
            px_scale: 1.0,
            mask_scale: 1.0,
            seconds: 0.0,
            timecode: "",
            clip_name: "",
            project: None,
            env: None,
            frame_rate: 24.0,
            working: filmcraft_color::WorkingSpace::Rec709,
        };
        // Both sides of each cutoff, including samples inside the former artificial fade.
        let lo = 90.0 / 255.0;
        let hi = 160.0 / 255.0;
        let samples = [lo - 0.00005, lo + 0.00005, hi - 0.00005, hi + 0.00005];
        for softness in [0.0, -1.0] {
            for invert in [false, true] {
                for alpha in [1.0, 0.5] {
                    let mut e = find_effect("extract").unwrap().instance();
                    for (key, value) in [("black", 90.0), ("white", 160.0), ("softness", softness)] {
                        e.params.get_mut(key).unwrap().value = ParamValue::Float(value);
                    }
                    e.params.get_mut("invert").unwrap().value = ParamValue::Bool(invert);
                    let mut img = Image {
                        w: 4,
                        h: 1,
                        px: samples
                            .iter()
                            .flat_map(|v| {
                                let c = filmcraft_color::srgb_to_linear(*v) * alpha;
                                [c, c, c, alpha]
                            })
                            .collect(),
                    };
                    FxOp::eval(&e, &cx, 4, 1).unwrap().apply(&mut img);
                    for (pixel, inside) in img.px.as_chunks::<4>().0.iter().zip([false, true, true, false]) {
                        let value = if inside != invert { alpha } else { 0.0 };
                        assert_eq!(*pixel, [value, value, value, alpha], "softness={softness}, invert={invert}");
                    }
                }
            }
        }
    }

    /// Transform runs on the GPU in every mode: plain, shrinking (mip-halved), static shutter
    /// override (collapsed to a single Resample), and animated shutter override (MotionResample).
    #[test]
    fn transform_runs_on_the_gpu_including_shutter_blur_and_minification() {
        let cx = FxCtx {
            t: Tick::from_seconds_f64(0.5),
            px_scale: 1.0,
            mask_scale: 1.0,
            seconds: 0.5,
            timecode: "",
            clip_name: "",
            project: None,
            env: None,
            frame_rate: 24.0,
            working: filmcraft_color::WorkingSpace::Rec709,
        };
        let on_gpu = |e: &EffectInstance| FxOp::eval(e, &cx, 64, 36).is_some_and(|op| op.gpu_ok());
        let mut e = find_effect("transform").unwrap().instance();
        e.params.get_mut("position").unwrap().value = ParamValue::Vec2(filmcraft_geom::Vec2::new(40.0, 20.0));
        assert!(on_gpu(&e), "a plain transform runs on the GPU");

        // Static shutter override collapses to a single Resample on the GPU (zero motion-blur overhead).
        e.params.get_mut("shutter_override").unwrap().value = ParamValue::Bool(true);
        e.params.get_mut("shutter_angle").unwrap().value = ParamValue::Float(180.0);
        assert!(matches!(FxOp::eval(&e, &cx, 64, 36), Some(FxOp::Resample(_))), "static shutter override collapses to Resample");
        assert!(on_gpu(&e), "static shutter override runs on the GPU");

        // Animated shutter override emits a GPU-capable MotionResample with 7 shutter samples.
        let pos = e.params.get_mut("position").unwrap();
        pos.toggle_animation(Tick::ZERO);
        pos.set_at(Tick::ZERO, ParamValue::Vec2(filmcraft_geom::Vec2::new(10.0, 18.0)));
        pos.set_at(Tick::from_seconds_f64(1.0), ParamValue::Vec2(filmcraft_geom::Vec2::new(54.0, 18.0)));
        match FxOp::eval(&e, &cx, 64, 36) {
            Some(FxOp::MotionResample { samples, .. }) => assert_eq!(samples.len(), 7),
            other => panic!("expected MotionResample, got {other:?}"),
        }
        assert!(on_gpu(&e), "animated shutter override runs on the GPU");

        // Shrinking Transform (< 50% scale) uses mip halving and stays on the GPU.
        e.params.get_mut("shutter_override").unwrap().value = ParamValue::Bool(false);
        e.params.get_mut("scale_height").unwrap().value = ParamValue::Float(40.0);
        match FxOp::eval(&e, &cx, 64, 36) {
            Some(FxOp::Resample(r)) => assert!(r.levels >= 1, "shrinking transform selects mip halving"),
            other => panic!("expected mip-halved Resample, got {other:?}"),
        }
        assert!(on_gpu(&e), "shrinking transform runs on the GPU");
    }
}
