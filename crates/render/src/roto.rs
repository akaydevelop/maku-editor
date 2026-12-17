//! Mod: Assisted Roto-Matte (`roto_matte`) — pure-Rust interactive foreground segmentation,
//! Guided Filter edge matting, dense optical-flow temporal propagation, out-of-band LRU matte
//! cache, and matte-to-Bézier-mask conversion.
//!
//! Zero external CV/ML dependencies, `unsafe_code = "forbid"`, and `wasm32`-safe.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use filmcraft_geom::Vec2;
use filmcraft_project::{EffectInstance, MaskPath, MaskVertex, ParamValue};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::effects::FxCtx;
use crate::flow::{box_sum, dense_flow_gray};
use crate::image::Image;
use crate::track::Gray;

/// Maximum working width for interactive segmentation and optical-flow propagation.
pub const ROTO_WORK_W: usize = 360;
/// Maximum number of cached propagated/computed mattes kept in RAM (~256 frames).
const ROTO_CACHE_CAP: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RotoBrushKind {
    Fg,
    Bg,
    Refine,
}

/// A single brush stroke in normalized clip coordinates (`[0..1, 0..1]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotoStroke {
    pub kind: RotoBrushKind,
    /// Radius as a fraction of frame width (`radius_px / width`).
    pub radius: f32,
    pub pts: Vec<[f32; 2]>,
}

/// All strokes painted at one clip media tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotoKeyStrokes {
    pub time: i64,
    pub strokes: Vec<RotoStroke>,
}

pub fn parse_strokes(raw: &str) -> Vec<RotoKeyStrokes> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(raw).unwrap_or_default()
}

pub fn encode_strokes(keys: &[RotoKeyStrokes]) -> String {
    serde_json::to_string(keys).unwrap_or_default()
}

pub fn strokes_json(e: &EffectInstance) -> &str {
    match e.param("strokes").map(|p| &p.value) {
        Some(ParamValue::Text(s)) => s.as_str(),
        _ => "",
    }
}

/// Compact working-resolution cached alpha matte (0..=255).
#[derive(Clone, Debug)]
pub struct CachedMatte {
    pub w: usize,
    pub h: usize,
    pub alpha: Vec<u8>,
}

impl CachedMatte {
    pub fn from_f32(w: usize, h: usize, alpha: &[f32]) -> Self {
        let bytes = alpha.iter().map(|&a| (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        Self { w, h, alpha: bytes }
    }
    pub fn to_f32(&self) -> Vec<f32> {
        self.alpha.iter().map(|&b| b as f32 / 255.0).collect()
    }
}

struct MatteCache {
    map: HashMap<(u64, i64), Arc<CachedMatte>>,
    order: VecDeque<(u64, i64)>,
}

impl MatteCache {
    fn new() -> Self {
        Self { map: HashMap::new(), order: VecDeque::new() }
    }
    fn get(&self, key: (u64, i64)) -> Option<Arc<CachedMatte>> {
        self.map.get(&key).cloned()
    }
    fn put(&mut self, key: (u64, i64), val: Arc<CachedMatte>) {
        if !self.map.contains_key(&key) {
            while self.order.len() >= ROTO_CACHE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
            self.order.push_back(key);
        }
        self.map.insert(key, val);
    }
    fn invalidate_stroke_hash(&mut self, stroke_hash: u64) {
        self.map.retain(|k, _| k.0 != stroke_hash);
        self.order.retain(|k| k.0 != stroke_hash);
    }
    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

fn cache() -> &'static Mutex<MatteCache> {
    static CACHE: OnceLock<Mutex<MatteCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(MatteCache::new()))
}

pub fn strokes_hash(raw: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    raw.hash(&mut h);
    h.finish()
}

pub fn get_cached_matte(stroke_hash: u64, tick: i64) -> Option<Arc<CachedMatte>> {
    cache().lock().unwrap_or_else(|e| e.into_inner()).get((stroke_hash, tick))
}

pub fn put_cached_matte(stroke_hash: u64, tick: i64, matte: Arc<CachedMatte>) {
    cache().lock().unwrap_or_else(|e| e.into_inner()).put((stroke_hash, tick), matte);
}

pub fn invalidate_matte_cache(stroke_hash: u64) {
    cache().lock().unwrap_or_else(|e| e.into_inner()).invalidate_stroke_hash(stroke_hash);
}

/// Forget every cached matte, so the next render segments again (after a model arrives).
pub fn clear_matte_cache() {
    cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

// ------------------------------------------------------------------ Segmentation model hook

/// Maximum width of mattes a segmentation model makes (matches EdgeTAM/SAM 2.1's 1024px input 1:1).
pub const ROTO_MODEL_W: usize = 1024;

/// A segmentation model that turns painted strokes into a matte: SAM 2.1 when the engine was
/// built with it and the model is downloaded. The renderer and propagation ask it first and fall
/// back to the classic colour matte when it is not [`ready`](RotoModel::ready) or returns `None`.
pub trait RotoModel: Send + Sync {
    /// Whether [`segment`](RotoModel::segment) can run now (the model is downloaded).
    fn ready(&self) -> bool;
    /// Foreground probability (`0..1`) on a `side`² grid that covers the whole frame, for an
    /// sRGB RGBA8 frame (`w`×`h`), the strokes painted on it, and (when tracking) the previous
    /// frame's matte (`pw`×`ph`). Returns `(side, grid)`, or `None` to use the classic matte.
    fn segment(&self, w: usize, h: usize, rgba8: &[u8], strokes: &[RotoStroke], previous: Option<(usize, usize, &[f32])>) -> Option<(usize, Vec<f32>)>;
}

fn model_slot() -> &'static RwLock<Option<Arc<dyn RotoModel>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn RotoModel>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Install (or remove) the segmentation model. Cached mattes are dropped so they are remade.
pub fn set_model(model: Option<Arc<dyn RotoModel>>) {
    *model_slot().write().unwrap_or_else(|e| e.into_inner()) = model;
    clear_matte_cache();
}

/// The installed segmentation model, when it can run now.
pub fn ready_model() -> Option<Arc<dyn RotoModel>> {
    model_slot().read().unwrap_or_else(|e| e.into_inner()).clone().filter(|m| m.ready())
}

/// Linear-light premultiplied [`Image`] → sRGB straight-alpha RGBA8 at most `max_w` wide.
pub fn image_to_srgb8(img: &Image, max_w: usize) -> (usize, usize, Vec<u8>) {
    let scale = (max_w as f32 / img.w.max(1) as f32).min(1.0);
    let w = ((img.w as f32 * scale).round() as usize).clamp(1, img.w.max(1));
    let h = ((img.h as f32 * scale).round() as usize).clamp(1, img.h.max(1));
    let sx = img.w as f32 / w as f32;
    let sy = img.h as f32 / h as f32;
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let src_y = (((y as f32 + 0.5) * sy) as usize).min(img.h.saturating_sub(1));
        for x in 0..w {
            let src_x = (((x as f32 + 0.5) * sx) as usize).min(img.w.saturating_sub(1));
            let i = (src_y * img.w + src_x) * 4;
            let a = img.px.get(i + 3).copied().unwrap_or(1.0);
            let inv = 1.0 / a.max(1e-4);
            for c in 0..3 {
                let lin = (img.px.get(i + c).copied().unwrap_or(0.0) * inv).clamp(0.0, 1.0);
                let srgb = if lin <= 0.003_130_8 { lin * 12.92 } else { 1.055 * lin.powf(1.0 / 2.4) - 0.055 };
                row[x * 4 + c] = (srgb * 255.0 + 0.5) as u8;
            }
            row[x * 4 + 3] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    (w, h, out)
}

/// Luma (`0..1`) of an sRGB RGBA8 frame, the guide for edge refinement.
pub fn luma_of_srgb8(w: usize, h: usize, rgba8: &[u8]) -> Vec<f32> {
    (0..w * h)
        .map(|i| {
            let p = rgba8.get(i * 4..i * 4 + 3).unwrap_or(&[0, 0, 0]);
            (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0
        })
        .collect()
}

/// Bilinear resample of a single-channel grid.
fn resample(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dw * dh];
    if sw == 0 || sh == 0 || src.len() < sw * sh {
        return out;
    }
    let sx = sw as f32 / dw as f32;
    let sy = sh as f32 / dh as f32;
    out.par_chunks_mut(dw.max(1)).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for (x, o) in row.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let top = src[y0 * sw + x0] * (1.0 - tx) + src[y0 * sw + x1] * tx;
            let bot = src[y1 * sw + x0] * (1.0 - tx) + src[y1 * sw + x1] * tx;
            *o = top * (1.0 - ty) + bot * ty;
        }
    });
    out
}

/// Turn a model's probability grid into a `w`×`h` matte: upsample it and cut it at 50% (SAM's
/// own threshold; its soft values elsewhere are uncertainty, not transparency), let a guided
/// filter on the frame's luma move that edge onto real image edges (and soften it where Refine
/// was painted), and keep painted Foreground and Background as hard seeds.
pub fn matte_from_grid(side: usize, grid: &[f32], w: usize, h: usize, luma: &[f32], strokes: &[RotoStroke], edge_radius: usize) -> Vec<f32> {
    let hard: Vec<f32> = resample(grid, side, side, w, h).into_iter().map(|p| if p >= 0.5 { 1.0 } else { 0.0 }).collect();
    if luma.len() != w * h {
        return hard;
    }
    let (fg_seed, bg_seed, refine) = rasterize_strokes(w, h, strokes);
    let guided = guided_filter_gray(w, h, luma, &hard, edge_radius.clamp(2, 24), 1e-3);
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            if bg_seed[i] {
                0.0
            } else if fg_seed[i] {
                1.0
            } else if refine[i] {
                guided[i].clamp(0.0, 1.0)
            } else {
                // Only a thin band at the cut edge goes soft; the guided filter's faint tails
                // stay out, so nothing far from the object shows through.
                let g = guided[i].clamp(0.0, 1.0);
                if g < 0.06 {
                    0.0
                } else if g > 0.94 {
                    1.0
                } else {
                    g
                }
            }
        })
        .collect()
}

/// Keep only 4-connected foreground components of `hard` that touch at least one painted
/// Foreground stroke pixel, eliminating disconnected stray background islands (e.g. distant text
/// or LED spots). Returns `hard` unchanged if no FG seed overlaps `hard`.
fn keep_fg_touched_components(w: usize, h: usize, hard: &mut [f32], fg_seed: &[bool]) {
    let n = w * h;
    if n == 0 || hard.len() != n || fg_seed.len() != n {
        return;
    }
    let mut keep = vec![false; n];
    let mut queue = VecDeque::new();
    for i in 0..n {
        if fg_seed[i] && hard[i] >= 0.5 {
            keep[i] = true;
            queue.push_back(i);
        }
    }
    if queue.is_empty() {
        return;
    }
    while let Some(idx) = queue.pop_front() {
        let x = idx % w;
        let y = idx / w;
        if x > 0 {
            let nb = idx - 1;
            if !keep[nb] && hard[nb] >= 0.5 {
                keep[nb] = true;
                queue.push_back(nb);
            }
        }
        if x + 1 < w {
            let nb = idx + 1;
            if !keep[nb] && hard[nb] >= 0.5 {
                keep[nb] = true;
                queue.push_back(nb);
            }
        }
        if y > 0 {
            let nb = idx - w;
            if !keep[nb] && hard[nb] >= 0.5 {
                keep[nb] = true;
                queue.push_back(nb);
            }
        }
        if y + 1 < h {
            let nb = idx + w;
            if !keep[nb] && hard[nb] >= 0.5 {
                keep[nb] = true;
                queue.push_back(nb);
            }
        }
    }
    for (v, &k) in hard.iter_mut().zip(&keep) {
        if !k {
            *v = 0.0;
        }
    }
}

/// Turn a model's probability grid into a `w`×`h` matte using a full 3-channel RGB Guided Filter
/// (He et al.) restricted strictly to a narrow morphological band around the mask boundary so
/// chroma edges snap cleanly while deep interior pixels stay solid `1.0` (never punching dark
/// holes over high-contrast interior linework or skin/clothes transitions) and far exterior stays
/// clean `0.0`. `Refine` strokes widen soft hair/edge matting anywhere painted.
pub fn matte_from_grid_rgb(side: usize, grid: &[f32], w: usize, h: usize, rgba8: &[u8], strokes: &[RotoStroke], edge_radius: usize) -> Vec<f32> {
    let mut hard: Vec<f32> = resample(grid, side, side, w, h).into_iter().map(|p| if p >= 0.5 { 1.0 } else { 0.0 }).collect();
    if rgba8.len() < w * h * 4 {
        return hard;
    }
    let (fg_seed, _, refine) = rasterize_strokes(w, h, strokes);
    if strokes.iter().any(|s| s.kind == RotoBrushKind::Fg) {
        keep_fg_touched_components(w, h, &mut hard, &fg_seed);
    }
    let r = edge_radius.clamp(2, 12);
    let band_r = r.clamp(3, 8);
    let hard_pack: Vec<[f32; 2]> = hard.iter().map(|&v| [1.0, v]).collect();
    let band_sum = box_sum(w, h, &hard_pack, band_r);
    let guided = guided_filter_rgb(w, h, rgba8, &hard, r, 1e-3);
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            if refine[i] {
                return guided[i].clamp(0.0, 1.0);
            }
            let local_mean = band_sum[i][1] / band_sum[i][0].max(1.0);
            if local_mean >= 0.995 {
                1.0
            } else if local_mean <= 0.005 {
                0.0
            } else {
                // Tighten non-refine boundary pixels cleanly so faint halos vanish while keeping smooth AA.
                smoothstep_f32(0.18, 0.82, guided[i].clamp(0.0, 1.0))
            }
        })
        .collect()
}

/// A model matte for one frame of an [`Image`], or `None` when no model is ready.
fn model_matte(img: &Image, strokes: &[RotoStroke], edge_radius_px: f32) -> Option<(usize, usize, Vec<f32>)> {
    let model = ready_model()?;
    let (w, h, rgba8) = image_to_srgb8(img, ROTO_MODEL_W);
    let (side, grid) = model.segment(w, h, &rgba8, strokes, None)?;
    let r = (edge_radius_px * w as f32 / img.w.max(1) as f32).round() as usize;
    Some((w, h, matte_from_grid_rgb(side, &grid, w, h, &rgba8, strokes, r)))
}

/// Matte refinement & display parameters evaluated at a frame.
#[derive(Clone, Copy, Debug)]
pub struct RotoParams {
    pub view_mode: u32,
    pub feather: f32,
    pub shift_edge: f32,
    pub contrast: f32,
    pub edge_radius: f32,
    pub decontaminate: bool,
    pub invert: bool,
}

impl Default for RotoParams {
    fn default() -> Self {
        Self { view_mode: 0, feather: 1.5, shift_edge: 0.0, contrast: 0.0, edge_radius: 6.0, decontaminate: false, invert: false }
    }
}

impl RotoParams {
    pub fn from_effect(e: &EffectInstance, cx: &FxCtx) -> Self {
        Self {
            view_mode: crate::vfx::chv(e, "view_mode"),
            feather: crate::vfx::fv(e, "feather", cx).clamp(0.0, 100.0),
            shift_edge: crate::vfx::fv(e, "shift_edge", cx).clamp(-50.0, 50.0),
            contrast: crate::vfx::fv(e, "contrast", cx).clamp(0.0, 100.0),
            edge_radius: crate::vfx::fv(e, "edge_radius", cx).clamp(0.0, 40.0),
            decontaminate: crate::vfx::bv(e, "decontaminate"),
            invert: crate::vfx::bv(e, "invert"),
        }
    }
}

/// Downscale an RGBA linear [`Image`] into working resolution (`w <= ROTO_WORK_W`) perceptual
/// YCbCr triples and a luma [`Gray`] image for optical flow / Guided Filter.
pub fn downscale_work(img: &Image) -> (usize, usize, Vec<[f32; 3]>, Gray) {
    let scale = (ROTO_WORK_W as f32 / img.w.max(1) as f32).min(1.0);
    let ww = ((img.w as f32 * scale).round() as usize).clamp(1, img.w.max(1));
    let wh = ((img.h as f32 * scale).round() as usize).clamp(1, img.h.max(1));
    let mut ycc = vec![[0.0f32; 3]; ww * wh];
    let mut luma = vec![0.0f32; ww * wh];
    let sx = img.w as f32 / ww as f32;
    let sy = img.h as f32 / wh as f32;

    ycc.par_chunks_mut(ww).zip(luma.par_chunks_mut(ww)).enumerate().for_each(|(y, (row_c, row_l))| {
        let src_y = (((y as f32 + 0.5) * sy) as usize).min(img.h.saturating_sub(1));
        for x in 0..ww {
            let src_x = (((x as f32 + 0.5) * sx) as usize).min(img.w.saturating_sub(1));
            let i = (src_y * img.w + src_x) * 4;
            let a = img.px.get(i + 3).copied().unwrap_or(1.0).max(1e-4);
            // Unpremultiply + gamma-like sqrt curve for perceptual color clustering
            let r = (img.px.get(i).copied().unwrap_or(0.0) / a).clamp(0.0, 1.0).sqrt();
            let g = (img.px.get(i + 1).copied().unwrap_or(0.0) / a).clamp(0.0, 1.0).sqrt();
            let b = (img.px.get(i + 2).copied().unwrap_or(0.0) / a).clamp(0.0, 1.0).sqrt();
            let yv = 0.299 * r + 0.587 * g + 0.114 * b;
            let cb = (b - yv) * 0.564 + 0.5;
            let cr = (r - yv) * 0.713 + 0.5;
            row_c[x] = [yv, cb, cr];
            row_l[x] = yv;
        }
    });
    (ww, wh, ycc, Gray { w: ww, h: wh, px: luma })
}

/// Convert RGBA8 decoded frame directly to working-res `(ww, wh, ycc, Gray)`.
pub fn work_from_rgba8(w: usize, h: usize, rgba8: &[u8]) -> (usize, usize, Vec<[f32; 3]>, Gray) {
    let scale = (ROTO_WORK_W as f32 / w.max(1) as f32).min(1.0);
    let ww = ((w as f32 * scale).round() as usize).clamp(1, w.max(1));
    let wh = ((h as f32 * scale).round() as usize).clamp(1, h.max(1));
    let mut ycc = vec![[0.0f32; 3]; ww * wh];
    let mut luma = vec![0.0f32; ww * wh];
    let sx = w as f32 / ww as f32;
    let sy = h as f32 / wh as f32;
    ycc.par_chunks_mut(ww).zip(luma.par_chunks_mut(ww)).enumerate().for_each(|(y, (row_c, row_l))| {
        let src_y = (((y as f32 + 0.5) * sy) as usize).min(h.saturating_sub(1));
        for x in 0..ww {
            let src_x = (((x as f32 + 0.5) * sx) as usize).min(w.saturating_sub(1));
            let i = (src_y * w + src_x) * 4;
            let r = rgba8.get(i).copied().unwrap_or(0) as f32 / 255.0;
            let g = rgba8.get(i + 1).copied().unwrap_or(0) as f32 / 255.0;
            let b = rgba8.get(i + 2).copied().unwrap_or(0) as f32 / 255.0;
            let yv = 0.299 * r + 0.587 * g + 0.114 * b;
            let cb = (b - yv) * 0.564 + 0.5;
            let cr = (r - yv) * 0.713 + 0.5;
            row_c[x] = [yv, cb, cr];
            row_l[x] = yv;
        }
    });
    (ww, wh, ycc, Gray { w: ww, h: wh, px: luma })
}

#[inline]
fn dist_sq_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 1e-6 { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let cx = ax + dx * t;
    let cy = ay + dy * t;
    let ex = px - cx;
    let ey = py - cy;
    ex * ex + ey * ey
}

/// Rasterize strokes into boolean masks `(fg, bg, refine)` at working resolution `(w, h)`.
fn rasterize_strokes(w: usize, h: usize, strokes: &[RotoStroke]) -> (Vec<bool>, Vec<bool>, Vec<bool>) {
    let n = w * h;
    let mut fg = vec![false; n];
    let mut bg = vec![false; n];
    let mut refine = vec![false; n];
    let wf = w as f32;
    let hf = h as f32;

    for st in strokes {
        if st.pts.is_empty() {
            continue;
        }
        let r = (st.radius * wf).max(1.5);
        let r2 = r * r;
        let segs: Vec<([f32; 2], [f32; 2])> = if st.pts.len() == 1 {
            let p = [st.pts[0][0] * wf, st.pts[0][1] * hf];
            vec![(p, p)]
        } else {
            st.pts.windows(2).map(|pair| ([pair[0][0] * wf, pair[0][1] * hf], [pair[1][0] * wf, pair[1][1] * hf])).collect()
        };
        for (a, b) in segs {
            let min_x = ((a[0].min(b[0]) - r).floor() as i32).clamp(0, w as i32 - 1) as usize;
            let max_x = ((a[0].max(b[0]) + r).ceil() as i32).clamp(0, w as i32 - 1) as usize;
            let min_y = ((a[1].min(b[1]) - r).floor() as i32).clamp(0, h as i32 - 1) as usize;
            let max_y = ((a[1].max(b[1]) + r).ceil() as i32).clamp(0, h as i32 - 1) as usize;
            for y in min_y..=max_y {
                let py = y as f32 + 0.5;
                for x in min_x..=max_x {
                    let px = x as f32 + 0.5;
                    if dist_sq_segment(px, py, a[0], a[1], b[0], b[1]) <= r2 {
                        let idx = y * w + x;
                        // Later FG/BG strokes override the opposite seed so user corrections win
                        match st.kind {
                            RotoBrushKind::Fg => {
                                fg[idx] = true;
                                bg[idx] = false;
                            }
                            RotoBrushKind::Bg => {
                                bg[idx] = true;
                                fg[idx] = false;
                            }
                            RotoBrushKind::Refine => {
                                refine[idx] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    (fg, bg, refine)
}

#[inline]
fn color_dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dy = a[0] - b[0];
    let dcb = a[1] - b[1];
    let dcr = a[2] - b[2];
    0.55 * dy * dy + 1.5 * dcb * dcb + 1.5 * dcr * dcr
}

/// Deterministic K=5 color prototype clustering (farthest-point init + 6 Lloyd iterations).
fn fit_color_clusters(samples: &[[f32; 3]]) -> Vec<[f32; 3]> {
    if samples.is_empty() {
        return Vec::new();
    }
    let k = 5usize.min(samples.len());
    let mut centers = Vec::with_capacity(k);
    centers.push(samples[0]);
    while centers.len() < k {
        let mut best_i = 0;
        let mut best_d = -1.0f32;
        for (i, &s) in samples.iter().enumerate() {
            let d = centers.iter().map(|&c| color_dist2(s, c)).fold(f32::INFINITY, f32::min);
            if d > best_d {
                best_d = d;
                best_i = i;
            }
        }
        centers.push(samples[best_i]);
    }
    for _ in 0..6 {
        let mut sums = vec![[0.0f32; 3]; k];
        let mut counts = vec![0u32; k];
        for &s in samples {
            let mut bi = 0;
            let mut bd = f32::INFINITY;
            for (ci, &c) in centers.iter().enumerate() {
                let d = color_dist2(s, c);
                if d < bd {
                    bd = d;
                    bi = ci;
                }
            }
            sums[bi][0] += s[0];
            sums[bi][1] += s[1];
            sums[bi][2] += s[2];
            counts[bi] += 1;
        }
        for ci in 0..k {
            if counts[ci] > 0 {
                let inv = 1.0 / counts[ci] as f32;
                centers[ci] = [sums[ci][0] * inv, sums[ci][1] * inv, sums[ci][2] * inv];
            }
        }
    }
    centers
}

fn collect_strided_samples(ycc: &[[f32; 3]], mask: &[bool], cap: usize) -> Vec<[f32; 3]> {
    let total = mask.iter().filter(|&&b| b).count();
    if total == 0 {
        return Vec::new();
    }
    let step = (total / cap.max(1)).max(1);
    let mut out = Vec::with_capacity(total.min(cap));
    let mut seen = 0usize;
    for (i, &m) in mask.iter().enumerate() {
        if m {
            if seen.is_multiple_of(step) {
                out.push(ycc[i]);
            }
            seen += 1;
        }
    }
    out
}

/// Edge-aware bilateral diffusion of a foreground probability map with hard seed clamping.
// Mod: seeds bundled into one tuple to stay under clippy's argument limit
fn diffuse_probabilities(w: usize, h: usize, ycc: &[[f32; 3]], p0: &[f32], seeds: (&[bool], &[bool], &[bool]), iters: usize) -> Vec<f32> {
    let (fg_seed, bg_seed, refine_mask) = seeds;
    let n = w * h;
    if n == 0 {
        return Vec::new();
    }
    // Estimate GrabCut contrast constant beta = 1 / (2 * mean_edge_dist2)
    let mut sum_d = 0.0f64;
    let mut cnt = 0usize;
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x + 1 < w {
                sum_d += color_dist2(ycc[i], ycc[i + 1]) as f64;
                cnt += 1;
            }
            if y + 1 < h {
                sum_d += color_dist2(ycc[i], ycc[i + w]) as f64;
                cnt += 1;
            }
        }
    }
    let mean_d = (sum_d / cnt.max(1) as f64).max(1e-4) as f32;
    let beta = (0.5 / mean_d).clamp(2.0, 200.0);

    // Precompute right and down edge affinities
    let mut w_right = vec![0.0f32; n];
    let mut w_down = vec![0.0f32; n];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x + 1 < w {
                w_right[i] = (-beta * color_dist2(ycc[i], ycc[i + 1])).exp();
            }
            if y + 1 < h {
                w_down[i] = (-beta * color_dist2(ycc[i], ycc[i + w])).exp();
            }
        }
    }

    let mut cur = p0.to_vec();
    for i in 0..n {
        if fg_seed[i] {
            cur[i] = 1.0;
        } else if bg_seed[i] {
            cur[i] = 0.0;
        }
    }
    let mut next = cur.clone();

    for _ in 0..iters {
        next.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for x in 0..w {
                let i = y * w + x;
                if fg_seed[i] {
                    row[x] = 1.0;
                    continue;
                }
                if bg_seed[i] {
                    row[x] = 0.0;
                    continue;
                }
                let mut acc = 0.0f32;
                let mut wsum = 0.0f32;
                if x > 0 {
                    let wt = w_right[i - 1];
                    acc += wt * cur[i - 1];
                    wsum += wt;
                }
                if x + 1 < w {
                    let wt = w_right[i];
                    acc += wt * cur[i + 1];
                    wsum += wt;
                }
                if y > 0 {
                    let wt = w_down[i - w];
                    acc += wt * cur[i - w];
                    wsum += wt;
                }
                if y + 1 < h {
                    let wt = w_down[i];
                    acc += wt * cur[i + w];
                    wsum += wt;
                }
                let data_w = if refine_mask[i] { 0.12 } else { 0.30 };
                let smooth = if wsum > 1e-6 { acc / wsum } else { cur[i] };
                row[x] = (data_w * p0[i] + (1.0 - data_w) * smooth).clamp(0.0, 1.0);
            }
        });
        std::mem::swap(&mut cur, &mut next);
    }
    cur
}

/// He et al. (2013) O(1)-per-pixel Guided Filter using `crate::flow::box_sum`.
fn guided_filter_gray(w: usize, h: usize, guide: &[f32], p: &[f32], radius: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    if n == 0 || radius == 0 || guide.len() != n || p.len() != n {
        return p.to_vec();
    }
    // Pack [1, I, p, I*I, I*p] into a single 5-channel box_sum pass!
    let pack: Vec<[f32; 5]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let g = guide[i];
            let pv = p[i];
            [1.0, g, pv, g * g, g * pv]
        })
        .collect();
    let sums = box_sum(w, h, &pack, radius);
    let ab: Vec<[f32; 2]> = sums
        .par_iter()
        .map(|s| {
            let inv = 1.0 / s[0].max(1.0);
            let mean_i = s[1] * inv;
            let mean_p = s[2] * inv;
            let var_i = (s[3] * inv - mean_i * mean_i).max(0.0);
            let cov_ip = s[4] * inv - mean_i * mean_p;
            let a = cov_ip / (var_i + eps);
            let b = mean_p - a * mean_i;
            [a, b]
        })
        .collect();
    let ab_sum = box_sum(w, h, &ab, radius);
    (0..n)
        .into_par_iter()
        .map(|i| {
            let inv = 1.0 / sums[i][0].max(1.0);
            let ma = ab_sum[i][0] * inv;
            let mb = ab_sum[i][1] * inv;
            (ma * guide[i] + mb).clamp(0.0, 1.0)
        })
        .collect()
}

/// Full 3-channel RGB Guided Filter (He, Sun, Tang 2013): snaps soft/coarse segmentation mattes
/// onto true colour edges using the local 3×3 RGB covariance matrix per pixel.
fn guided_filter_rgb(w: usize, h: usize, rgba8: &[u8], p: &[f32], radius: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    if n == 0 || radius == 0 || rgba8.len() < n * 4 || p.len() != n {
        return p.to_vec();
    }
    let inv255 = 1.0 / 255.0;
    // Pass 1a: [1, r, g, b, p]
    let pack1: Vec<[f32; 5]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let r = rgba8[i * 4] as f32 * inv255;
            let g = rgba8[i * 4 + 1] as f32 * inv255;
            let b = rgba8[i * 4 + 2] as f32 * inv255;
            [1.0, r, g, b, p[i]]
        })
        .collect();
    // Pass 1b: [rr, rg, rb, gg, gb, bb, rp, gp, bp]
    let pack2: Vec<[f32; 9]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let r = rgba8[i * 4] as f32 * inv255;
            let g = rgba8[i * 4 + 1] as f32 * inv255;
            let b = rgba8[i * 4 + 2] as f32 * inv255;
            let pv = p[i];
            [r * r, r * g, r * b, g * g, g * b, b * b, r * pv, g * pv, b * pv]
        })
        .collect();
    let s1 = box_sum(w, h, &pack1, radius);
    let s2 = box_sum(w, h, &pack2, radius);

    // Solve (Sigma_i + eps*I) * a = cov_ip analytically via symmetric 3×3 cofactors.
    let ab: Vec<[f32; 4]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let inv = 1.0 / s1[i][0].max(1.0);
            let mr = s1[i][1] * inv;
            let mg = s1[i][2] * inv;
            let mb = s1[i][3] * inv;
            let mp = s1[i][4] * inv;

            let vrr = s2[i][0] * inv - mr * mr + eps;
            let vrg = s2[i][1] * inv - mr * mg;
            let vrb = s2[i][2] * inv - mr * mb;
            let vgg = s2[i][3] * inv - mg * mg + eps;
            let vgb = s2[i][4] * inv - mg * mb;
            let vbb = s2[i][5] * inv - mb * mb + eps;

            let crp = s2[i][6] * inv - mr * mp;
            let cgp = s2[i][7] * inv - mg * mp;
            let cbp = s2[i][8] * inv - mb * mp;

            let c00 = vgg * vbb - vgb * vgb;
            let c01 = vrb * vgb - vrg * vbb;
            let c02 = vrg * vgb - vrb * vgg;
            let c11 = vrr * vbb - vrb * vrb;
            let c12 = vrg * vrb - vrr * vgb;
            let c22 = vrr * vgg - vrg * vrg;

            let det = vrr * c00 + vrg * c01 + vrb * c02;
            let inv_det = if det.abs() > 1e-12 { 1.0 / det } else { 0.0 };
            let ar = (c00 * crp + c01 * cgp + c02 * cbp) * inv_det;
            let ag = (c01 * crp + c11 * cgp + c12 * cbp) * inv_det;
            let ab_c = (c02 * crp + c12 * cgp + c22 * cbp) * inv_det;
            let b = mp - ar * mr - ag * mg - ab_c * mb;
            [ar, ag, ab_c, b]
        })
        .collect();

    let ab_sum = box_sum(w, h, &ab, radius);
    (0..n)
        .into_par_iter()
        .map(|i| {
            let inv = 1.0 / s1[i][0].max(1.0);
            let r = rgba8[i * 4] as f32 * inv255;
            let g = rgba8[i * 4 + 1] as f32 * inv255;
            let b = rgba8[i * 4 + 2] as f32 * inv255;
            let ma_r = ab_sum[i][0] * inv;
            let ma_g = ab_sum[i][1] * inv;
            let ma_b = ab_sum[i][2] * inv;
            let mb = ab_sum[i][3] * inv;
            (ma_r * r + ma_g * g + ma_b * b + mb).clamp(0.0, 1.0)
        })
        .collect()
}

/// Segment foreground matte in `[0..1]` at working resolution from user strokes.
pub fn segment_from_strokes(w: usize, h: usize, ycc: &[[f32; 3]], guide_luma: &[f32], strokes: &[RotoStroke], edge_radius_work: usize) -> Option<Vec<f32>> {
    let (fg_seed, mut bg_seed, refine_mask) = rasterize_strokes(w, h, strokes);
    let fg_samples = collect_strided_samples(ycc, &fg_seed, 2048);
    if fg_samples.is_empty() {
        return None;
    }
    let mut bg_samples = collect_strided_samples(ycc, &bg_seed, 2048);
    // If user painted only FG (+) strokes, sample frame border outside FG as soft BG priors
    let has_explicit_bg = !bg_samples.is_empty();
    if !has_explicit_bg {
        let mut border = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                if (x < 3 || x + 3 >= w || y < 3 || y + 3 >= h) && !fg_seed[y * w + x] {
                    border[y * w + x] = true;
                }
            }
        }
        bg_samples = collect_strided_samples(ycc, &border, 1024);
        if bg_samples.is_empty() {
            return Some(vec![1.0; w * h]);
        }
        // Keep border as weak seeds (only corners hard-clamped so subjects touching edges survive)
        for y in 0..h {
            for x in 0..w {
                // Mod: collapsed nested ifs (clippy::collapsible_if)
                if ((x < 2 && y < 2) || (x + 2 >= w && y < 2) || (x < 2 && y + 2 >= h) || (x + 2 >= w && y + 2 >= h)) && !fg_seed[y * w + x] {
                    bg_seed[y * w + x] = true;
                }
            }
        }
    }

    let fg_centers = fit_color_clusters(&fg_samples);
    let bg_centers = fit_color_clusters(&bg_samples);

    let p0: Vec<f32> = ycc
        .par_iter()
        .map(|&c| {
            let df = fg_centers.iter().map(|&k| color_dist2(c, k)).fold(f32::INFINITY, f32::min);
            let db = bg_centers.iter().map(|&k| color_dist2(c, k)).fold(f32::INFINITY, f32::min);
            (db / (df + db + 1e-6)).clamp(0.0, 1.0)
        })
        .collect();

    let mut prob = diffuse_probabilities(w, h, ycc, &p0, (&fg_seed, &bg_seed, &refine_mask), 18);
    // Sharpen interior before guided filter so soft matte only occurs along real image edges
    for (i, a) in prob.iter_mut().enumerate() {
        if !refine_mask[i] {
            *a = smoothstep_f32(0.35, 0.65, *a);
        }
    }
    let r = edge_radius_work.clamp(2, 16);
    let guided = guided_filter_gray(w, h, guide_luma, &prob, r, 1.5e-3);
    // Blend guided edge alpha along boundary & refine strokes, preserving hard seeds
    let out: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            if fg_seed[i] {
                1.0
            } else if bg_seed[i] {
                0.0
            } else if refine_mask[i] || (prob[i] > 0.02 && prob[i] < 0.98) {
                guided[i]
            } else {
                prob[i]
            }
        })
        .collect();
    Some(out)
}

#[inline]
fn smoothstep_f32(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sample_alpha(w: usize, h: usize, buf: &[f32], x: f32, y: f32) -> f32 {
    if w == 0 || h == 0 || buf.len() != w * h {
        return 0.0;
    }
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let a = buf[y0 * w + x0];
    let b = buf[y0 * w + x1];
    let c = buf[y1 * w + x0];
    let d = buf[y1 * w + x1];
    let top = a + (b - a) * fx;
    let bot = c + (d - c) * fx;
    top + (bot - top) * fy
}

/// Propagate `prev_alpha` from frame `prev` onto `next` using dense optical flow + local color
/// re-estimation + optional corrective strokes at `next` + Guided Filter edge snap.
// Mod: the working size is one (w, h) tuple to stay under clippy's argument limit
pub fn propagate_step(
    (w, h): (usize, usize),
    prev_gray: &Gray,
    next_gray: &Gray,
    next_ycc: &[[f32; 3]],
    prev_alpha: &[f32],
    next_strokes: &[RotoStroke],
    edge_radius_work: usize,
) -> Vec<f32> {
    let n = w * h;
    if n == 0 || prev_alpha.len() != n {
        return vec![0.0; n];
    }
    // Backward flow from next -> prev tells us where each pixel in `next` came from in `prev`.
    let warped: Vec<f32> = if let Some(flow_ba) = dense_flow_gray(next_gray, prev_gray) {
        (0..n)
            .into_par_iter()
            .map(|i| {
                let x = (i % w) as f32;
                let y = (i / w) as f32;
                let u = flow_ba[i];
                sample_alpha(w, h, prev_alpha, x + u[0], y + u[1])
            })
            .collect()
    } else {
        prev_alpha.to_vec()
    };

    let (fg_seed, bg_seed, refine_mask) = rasterize_strokes(w, h, next_strokes);

    // Build FG/BG color models from confident warped interior + any user corrective strokes
    let fg_prior: Vec<bool> = (0..n).map(|i| fg_seed[i] || (!bg_seed[i] && warped[i] > 0.85)).collect();
    let bg_prior: Vec<bool> = (0..n).map(|i| bg_seed[i] || (!fg_seed[i] && warped[i] < 0.15)).collect();
    let fg_samples = collect_strided_samples(next_ycc, &fg_prior, 2048);
    let bg_samples = collect_strided_samples(next_ycc, &bg_prior, 2048);

    let p0: Vec<f32> = if !fg_samples.is_empty() && !bg_samples.is_empty() {
        let fg_c = fit_color_clusters(&fg_samples);
        let bg_c = fit_color_clusters(&bg_samples);
        (0..n)
            .into_par_iter()
            .map(|i| {
                let df = fg_c.iter().map(|&k| color_dist2(next_ycc[i], k)).fold(f32::INFINITY, f32::min);
                let db = bg_c.iter().map(|&k| color_dist2(next_ycc[i], k)).fold(f32::INFINITY, f32::min);
                let cp = (db / (df + db + 1e-6)).clamp(0.0, 1.0);
                // Trust optical flow strongly in solid interior, let color + edges adapt near boundaries
                let conf = ((warped[i] - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                let w_flow = 0.45 + 0.35 * conf;
                (w_flow * warped[i] + (1.0 - w_flow) * cp).clamp(0.0, 1.0)
            })
            .collect()
    } else {
        warped
    };

    let mut prob = diffuse_probabilities(w, h, next_ycc, &p0, (&fg_seed, &bg_seed, &refine_mask), 8);
    for (i, a) in prob.iter_mut().enumerate() {
        if !refine_mask[i] {
            *a = smoothstep_f32(0.35, 0.65, *a);
        }
    }
    let r = edge_radius_work.clamp(2, 16);
    let guided = guided_filter_gray(w, h, &next_gray.px, &prob, r, 1.5e-3);
    (0..n)
        .into_par_iter()
        .map(|i| {
            if fg_seed[i] {
                1.0
            } else if bg_seed[i] {
                0.0
            } else if refine_mask[i] || (prob[i] > 0.02 && prob[i] < 0.98) {
                guided[i]
            } else {
                prob[i]
            }
        })
        .collect()
}

/// Apply post-refinement (`shift_edge`, `feather`, `contrast`, `invert`) on a working-res matte.
fn postprocess_matte(w: usize, h: usize, alpha: &[f32], params: RotoParams, work_scale: f32) -> Vec<f32> {
    let mut cur = alpha.to_vec();
    let n = w * h;
    if n == 0 {
        return cur;
    }

    // Shift edge via box average + threshold offset (fast continuous dilate/erode)
    if params.shift_edge.abs() > 0.1 {
        let r = ((params.shift_edge.abs() * work_scale).ceil() as usize).clamp(1, 24);
        let packed: Vec<[f32; 2]> = cur.iter().map(|&a| [1.0, a]).collect();
        let sums = box_sum(w, h, &packed, r);
        let bias = (params.shift_edge / (params.shift_edge.abs() + 4.0)) * 0.45;
        for i in 0..n {
            let avg = sums[i][1] / sums[i][0].max(1.0);
            cur[i] = smoothstep_f32(0.5 - bias - 0.15, 0.5 - bias + 0.15, avg);
        }
    }

    // Feather via 2-pass box blur (approximates Gaussian)
    let feather_r = (params.feather * work_scale * 0.6).round() as usize;
    if feather_r >= 1 {
        let r = feather_r.min(32);
        for _ in 0..2 {
            let packed: Vec<[f32; 2]> = cur.iter().map(|&a| [1.0, a]).collect();
            let sums = box_sum(w, h, &packed, r);
            for i in 0..n {
                cur[i] = (sums[i][1] / sums[i][0].max(1.0)).clamp(0.0, 1.0);
            }
        }
    }

    // Contrast boost around 0.5
    if params.contrast > 0.1 {
        let k = 1.0 + (params.contrast / 100.0) * 6.0;
        for a in &mut cur {
            *a = ((*a - 0.5) * k + 0.5).clamp(0.0, 1.0);
        }
    }

    if params.invert {
        for a in &mut cur {
            *a = 1.0 - *a;
        }
    }
    cur
}

/// Find the closest keyframed stroke list at or near `t` (exact match preferred, else nearest).
pub fn strokes_for_time(keys: &[RotoKeyStrokes], t: i64, frame_tol: i64) -> Option<&[RotoStroke]> {
    if keys.is_empty() {
        return None;
    }
    if let Some(exact) = keys.iter().find(|k| (k.time - t).abs() <= frame_tol) {
        return Some(&exact.strokes);
    }
    keys.iter().min_by_key(|k| (k.time - t).abs()).map(|k| k.strokes.as_slice())
}

/// CPU renderer for `roto_matte` effect.
pub fn render_effect(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let raw = strokes_json(e);
    let keys = parse_strokes(raw);
    if keys.is_empty() {
        return;
    }
    let params = RotoParams::from_effect(e, cx);
    let s_hash = strokes_hash(raw);
    let t_tick = cx.t.0;
    let work_scale = (ROTO_WORK_W as f32 / img.w.max(1) as f32).min(1.0);
    let edge_r_work = (params.edge_radius * work_scale).round() as usize;

    // 1. Check out-of-band matte cache (populated by roto.propagate or prior renders)
    let matte = if let Some(cached) = get_cached_matte(s_hash, t_tick) {
        (cached.w, cached.h, cached.to_f32())
    } else {
        // Compute interactive base-frame matte from nearest stroke keyframe & cache it: the
        // segmentation model when one is ready, else the classic colour matte.
        let Some(strokes) = strokes_for_time(&keys, t_tick, 2000) else { return };
        if let Some((mw, mh, alpha)) = model_matte(img, strokes, params.edge_radius) {
            put_cached_matte(s_hash, t_tick, Arc::new(CachedMatte::from_f32(mw, mh, &alpha)));
            (mw, mh, alpha)
        } else {
            let (ww, wh, ycc, gray) = downscale_work(img);
            let Some(raw_alpha) = segment_from_strokes(ww, wh, &ycc, &gray.px, strokes, edge_r_work) else { return };
            put_cached_matte(s_hash, t_tick, Arc::new(CachedMatte::from_f32(ww, wh, &raw_alpha)));
            (ww, wh, raw_alpha)
        }
    };

    let (mw, mh, raw_alpha) = matte;
    // Mattes come at the classic work width or the model width; scale radii to the one we have.
    let matte_scale = mw as f32 / img.w.max(1) as f32;
    let final_alpha = postprocess_matte(mw, mh, &raw_alpha, params, matte_scale);

    let (w, h) = (img.w, img.h);
    let sx = mw.saturating_sub(1) as f32 / w.saturating_sub(1).max(1) as f32;
    let sy = mh.saturating_sub(1) as f32 / h.saturating_sub(1).max(1) as f32;

    // Optional edge color decontamination: compute interior FG color average at working res
    let fg_avg: Option<[f32; 3]> = if params.decontaminate && params.view_mode == 0 {
        let mut sum = [0.0f64; 3];
        let mut cnt = 0usize;
        let step_y = (h / mh.max(1)).max(1);
        let step_x = (w / mw.max(1)).max(1);
        for y in (0..h).step_by(step_y) {
            let my = ((y as f32 * sy).round() as usize).min(mh.saturating_sub(1));
            for x in (0..w).step_by(step_x) {
                let mx = ((x as f32 * sx).round() as usize).min(mw.saturating_sub(1));
                if final_alpha[my * mw + mx] > 0.9 {
                    let i = (y * w + x) * 4;
                    let a = img.px[i + 3].max(1e-4);
                    sum[0] += (img.px[i] / a) as f64;
                    sum[1] += (img.px[i + 1] / a) as f64;
                    sum[2] += (img.px[i + 2] / a) as f64;
                    cnt += 1;
                }
            }
        }
        if cnt > 0 {
            let inv = 1.0 / cnt as f64;
            Some([(sum[0] * inv) as f32, (sum[1] * inv) as f32, (sum[2] * inv) as f32])
        } else {
            None
        }
    } else {
        None
    };

    img.px.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let fy = y as f32 * sy;
        for x in 0..w {
            let fx = x as f32 * sx;
            let a = sample_alpha(mw, mh, &final_alpha, fx, fy).clamp(0.0, 1.0);
            let px = &mut row[x * 4..x * 4 + 4];
            match params.view_mode {
                // 0: Composite (cutout)
                0 => {
                    if let Some(fgc) = fg_avg
                        && a > 0.02
                        && a < 0.85
                    {
                        let src_a = px[3].max(1e-4);
                        let mix = (1.0 - a) * 0.55;
                        for c in 0..3 {
                            let straight = px[c] / src_a;
                            px[c] = (straight * (1.0 - mix) + fgc[c] * mix) * src_a;
                        }
                    }
                    for c in 0..4 {
                        px[c] *= a;
                    }
                }
                // 1: Alpha Matte
                1 => {
                    px[0] = a;
                    px[1] = a;
                    px[2] = a;
                    px[3] = 1.0;
                }
                // 2: Ruby Overlay over background
                2 => {
                    let bg_amt = (1.0 - a) * 0.55;
                    px[0] = px[0] * (1.0 - bg_amt) + 0.72 * bg_amt;
                    px[1] = px[1] * (1.0 - bg_amt) + 0.04 * bg_amt;
                    px[2] = px[2] * (1.0 - bg_amt) + 0.08 * bg_amt;
                }
                // 3: Boundary contour over original footage
                _ => {
                    let ax = sample_alpha(mw, mh, &final_alpha, fx + 1.0, fy);
                    let ay = sample_alpha(mw, mh, &final_alpha, fx, fy + 1.0);
                    let edge = (a >= 0.5) != (ax >= 0.5) || (a >= 0.5) != (ay >= 0.5);
                    if edge {
                        px[0] = 0.95;
                        px[1] = 0.25;
                        px[2] = 0.85;
                        px[3] = 1.0;
                    }
                }
            }
        }
    });
}

// ------------------------------------------------------------------ Matte -> Bézier Mask conversion

fn rdp_simplify(pts: &[Vec2], eps: f64) -> Vec<Vec2> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let a = pts[0];
    let b = pts[pts.len() - 1];
    let ab = b - a;
    let len = ab.length();
    let mut best_i = 0;
    let mut best_d = -1.0f64;
    for (i, &p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let d = if len > 1e-9 { ((p.x - a.x) * ab.y - (p.y - a.y) * ab.x).abs() / len } else { (p - a).length() };
        if d > best_d {
            best_d = d;
            best_i = i;
        }
    }
    if best_d > eps {
        let mut left = rdp_simplify(&pts[..=best_i], eps);
        let right = rdp_simplify(&pts[best_i..], eps);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![a, b]
    }
}

/// Convert a binary/soft matte (`alpha` in `[0..1]`, dimensions `mw × mh`) into a closed editable
/// cubic Bézier [`MaskPath`] in full clip pixel coordinates (`clip_w × clip_h`).
pub fn matte_to_mask_path(mw: usize, mh: usize, alpha: &[f32], clip_w: f64, clip_h: f64) -> Option<MaskPath> {
    if mw < 3 || mh < 3 || alpha.len() != mw * mh {
        return None;
    }
    let inside = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || x >= mw as i32 || y >= mh as i32 {
            return false;
        }
        alpha[y as usize * mw + x as usize] >= 0.5
    };

    // Find topmost-leftmost foreground pixel on the boundary of the largest contour
    let mut start: Option<(i32, i32)> = None;
    'outer: for y in 0..mh as i32 {
        for x in 0..mw as i32 {
            if inside(x, y) && !inside(x - 1, y) {
                start = Some((x, y));
                break 'outer;
            }
        }
    }
    let (sx0, sy0) = start?;

    // Moore-neighbor clockwise contour tracing (8-connected)
    const DIRS: [(i32, i32); 8] = [(-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1)];
    let mut cx = sx0;
    let mut cy = sy0;
    let mut back_dir = 0usize; // came from left (-1, 0)
    let mut contour: Vec<Vec2> = Vec::with_capacity(256);
    let max_steps = mw * mh * 2;
    let sx = clip_w / mw.max(1) as f64;
    let sy = clip_h / mh.max(1) as f64;

    for _ in 0..max_steps {
        contour.push(Vec2::new((cx as f64 + 0.5) * sx, (cy as f64 + 0.5) * sy));
        let mut found = false;
        for step in 1..=8 {
            let d = (back_dir + step) % 8;
            let nx = cx + DIRS[d].0;
            let ny = cy + DIRS[d].1;
            if inside(nx, ny) {
                back_dir = (d + 4) % 8;
                cx = nx;
                cy = ny;
                found = true;
                break;
            }
        }
        if !found || (cx == sx0 && cy == sy0 && contour.len() > 2) {
            break;
        }
    }
    if contour.len() < 4 {
        return None;
    }

    // Closed-loop Douglas-Peucker: split at farthest point from start, simplify both halves
    let mut far_i = contour.len() / 2;
    let mut far_d = -1.0f64;
    for (i, &p) in contour.iter().enumerate().skip(1) {
        let d = (p - contour[0]).length();
        if d > far_d {
            far_d = d;
            far_i = i;
        }
    }
    let eps = (clip_w.max(clip_h) * 0.006).max(2.0);
    let mut a = rdp_simplify(&contour[..=far_i], eps);
    let mut second = contour[far_i..].to_vec();
    second.push(contour[0]);
    let mut b = rdp_simplify(&second, eps);
    a.pop();
    b.pop();
    a.extend(b);
    if a.len() < 3 {
        return None;
    }

    // Fit smooth Catmull-Rom-style cubic Bézier tangents
    let n = a.len();
    let vertices: Vec<MaskVertex> = (0..n)
        .map(|i| {
            let prev = a[(i + n - 1) % n];
            let curr = a[i];
            let next = a[(i + 1) % n];
            let tangent = (next - prev) * (1.0 / 6.0);
            MaskVertex::smooth(curr, tangent)
        })
        .collect();
    Some(MaskPath { vertices, closed: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsure_model_background_does_not_show_through() {
        // SAM often scores the whole background 20-40% sure; that must not become a ghost.
        let (side, w, h) = (64usize, 128usize, 96usize);
        let grid: Vec<f32> = (0..side * side).map(|i| if (20..44).contains(&(i % side)) && (16..48).contains(&(i / side)) { 0.9 } else { 0.35 }).collect();
        let luma: Vec<f32> = (0..w * h).map(|i| ((i * 7919) % 97) as f32 / 97.0).collect();
        let a = matte_from_grid(side, &grid, w, h, &luma, &[], 4);
        let at = |x: usize, y: usize| a[y * w + x];
        assert_eq!(at(4, 4), 0.0);
        assert_eq!(at(w - 4, h - 4), 0.0);
        assert!(at(w / 2, h / 2) > 0.9);
    }

    #[test]
    fn matte_from_grid_rgb_keeps_deep_interior_solid_without_holes() {
        // High-contrast dark interior stripes/dots inside a bright foreground must stay solid 1.0.
        let (side, w, h) = (64usize, 128usize, 96usize);
        let grid: Vec<f32> = (0..side * side).map(|i| if (12..52).contains(&(i % side)) && (10..54).contains(&(i / side)) { 0.95 } else { 0.05 }).collect();
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let dark_line = (x == w / 2 || y == h / 2) || ((x + y) % 11 == 0);
                let px = if dark_line { [15, 10, 12, 255] } else { [248, 236, 232, 255] };
                rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&px);
            }
        }
        let a = matte_from_grid_rgb(side, &grid, w, h, &rgba, &[], 6);
        for y in (h / 3)..(2 * h / 3) {
            for x in (w / 3)..(2 * w / 3) {
                assert_eq!(a[y * w + x], 1.0, "hole at ({x},{y}): {}", a[y * w + x]);
            }
        }
        assert_eq!(a[2 * w + 2], 0.0);
    }

    #[test]
    fn matte_from_grid_rgb_drops_untouched_disconnected_islands() {
        let (side, w, h) = (64usize, 128usize, 96usize);
        // Main subject on the left (x 8..28) + stray disconnected island on the right (x 44..56).
        let grid: Vec<f32> = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                if (8..28).contains(&x) && (12..52).contains(&y) {
                    0.95
                } else if (44..56).contains(&x) && (20..40).contains(&y) {
                    0.90
                } else {
                    0.05
                }
            })
            .collect();
        let rgba = vec![180u8; w * h * 4];
        let strokes = vec![RotoStroke { kind: RotoBrushKind::Fg, radius: 0.03, pts: vec![[0.25, 0.5]] }];
        let a = matte_from_grid_rgb(side, &grid, w, h, &rgba, &strokes, 4);
        assert_eq!(a[(h / 2) * w + (w / 4)], 1.0, "painted subject must stay opaque");
        assert_eq!(a[(h / 2) * w + (w * 50 / 64)], 0.0, "untouched disconnected island must be dropped");
    }

    fn synthetic_circle(w: usize, h: usize, cx: f32, cy: f32, r: f32) -> (Vec<[f32; 3]>, Gray) {
        let mut ycc = vec![[0.0f32; 3]; w * h];
        let mut px = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let inside = dx * dx + dy * dy <= r * r;
                // Distinct bright warm foreground vs dark cool background
                let (rv, gv, bv) = if inside { (0.9, 0.25, 0.15) } else { (0.1, 0.2, 0.75) };
                let yv = 0.299 * rv + 0.587 * gv + 0.114 * bv;
                let cb = (bv - yv) * 0.564 + 0.5;
                let cr = (rv - yv) * 0.713 + 0.5;
                ycc[y * w + x] = [yv, cb, cr];
                px[y * w + x] = yv;
            }
        }
        (ycc, Gray::new(w, h, px))
    }

    #[test]
    fn roto_segments_circle_from_fg_bg_strokes() {
        let (w, h) = (160, 120);
        let (ycc, gray) = synthetic_circle(w, h, 80.0, 60.0, 30.0);
        let strokes = vec![
            RotoStroke { kind: RotoBrushKind::Fg, radius: 0.04, pts: vec![[0.45, 0.5], [0.55, 0.5]] },
            RotoStroke { kind: RotoBrushKind::Bg, radius: 0.04, pts: vec![[0.1, 0.1], [0.9, 0.1]] },
        ];
        let alpha = segment_from_strokes(w, h, &ycc, &gray.px, &strokes, 4).unwrap();
        let mut inter = 0usize;
        let mut union = 0usize;
        for y in 0..h {
            for x in 0..w {
                let gt = ((x as f32 - 80.0).powi(2) + (y as f32 - 60.0).powi(2)) <= 30.0 * 30.0;
                let pred = alpha[y * w + x] >= 0.5;
                if gt && pred {
                    inter += 1;
                }
                if gt || pred {
                    union += 1;
                }
            }
        }
        let iou = inter as f32 / union.max(1) as f32;
        assert!(iou > 0.90, "expected IoU > 0.90, got {iou:.3}");
    }

    #[test]
    fn roto_propagates_moving_subject_via_optical_flow() {
        let (w, h) = (160, 120);
        let (ycc0, g0) = synthetic_circle(w, h, 70.0, 60.0, 26.0);
        let (ycc1, g1) = synthetic_circle(w, h, 78.0, 60.0, 26.0);
        let strokes = vec![
            RotoStroke { kind: RotoBrushKind::Fg, radius: 0.04, pts: vec![[70.0 / 160.0, 0.5]] },
            RotoStroke { kind: RotoBrushKind::Bg, radius: 0.04, pts: vec![[0.1, 0.1], [0.9, 0.1]] },
        ];
        let a0 = segment_from_strokes(w, h, &ycc0, &g0.px, &strokes, 4).unwrap();
        let a1 = propagate_step((w, h), &g0, &g1, &ycc1, &a0, &[], 4);
        assert!(a1[60 * w + 78] > 0.8, "new center should be foreground, got {}", a1[60 * w + 78]);
        assert!(a1[60 * w + 99] > 0.7, "leading edge of moved circle should be foreground, got {}", a1[60 * w + 99]);
        assert!(a1[60 * w + 46] < 0.3, "trailing vacated edge should become background, got {}", a1[60 * w + 46]);
        assert!(a1[10 * w + 10] < 0.2, "background corner should stay background, got {}", a1[10 * w + 10]);
    }

    #[test]
    fn roto_matte_converts_to_closed_bezier_mask() {
        let (w, h) = (160, 120);
        let (ycc, gray) = synthetic_circle(w, h, 80.0, 60.0, 30.0);
        let strokes = vec![RotoStroke { kind: RotoBrushKind::Fg, radius: 0.04, pts: vec![[0.5, 0.5]] }];
        let alpha = segment_from_strokes(w, h, &ycc, &gray.px, &strokes, 3).unwrap();
        let path = matte_to_mask_path(w, h, &alpha, 1920.0, 1080.0).unwrap();
        assert!(path.closed);
        assert!(path.vertices.len() >= 6 && path.vertices.len() <= 80, "vertex count {}", path.vertices.len());
    }
}
