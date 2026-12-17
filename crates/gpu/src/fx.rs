//! The GPU effect stage: standard effects of a plan layer ([`LayerFx`]) run in family-specific WGSL shaders.
//!
//! A layer with effects is first drawn from its source (YUV planes or RGBA, through the
//! compositor's own `fs` shader, so decoding is the same as for a plain layer) into a working
//! texture of the size the CPU decodes it at; each [`FxOp`] then runs as compute passes that
//! ping-pong between two working textures (three for Unsharp Mask, which keeps the original);
//! the last one is drawn into the accumulator with the layer's matrix, opacity and blend mode
//! like any RGBA layer. Working textures are `Rgba32Float` (the CPU reference's precision) and
//! pooled per size; layers without effects never touch any of this.
//!
//! Box blurs (Gaussian Blur, Camera Blur, the blur inside Unsharp / Sharpen) run per pixel for
//! radii up to [`BOX_PER_PIXEL_MAX`] and as a running sum per row / column above, so a huge
//! radius costs O(1) per pixel like on the CPU (radii are capped by `gaussian_boxes`).

use std::collections::{HashMap, HashSet};

use filmcraft_render::gpufx::{FxOp, WarpMap};
use filmcraft_render::plan::LayerFx;

/// Working texture format.
pub(crate) const FX_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Box radii up to this many pixels are summed per output pixel; larger ones as a running sum.
pub const BOX_PER_PIXEL_MAX: u32 = 32;

const OP_BRIGHTNESS_CONTRAST: u32 = 1;
const OP_PROC_AMP: u32 = 2;
const OP_TINT: u32 = 3;
const OP_BLACK_WHITE: u32 = 4;
const OP_COLOR_BALANCE: u32 = 5;
const OP_LEAVE_COLOR: u32 = 6;
const OP_CHANGE_TO_COLOR: u32 = 7;
const OP_COLOR_PASS: u32 = 8;
const OP_GAMMA: u32 = 9;
const OP_LEVELS: u32 = 10;
const OP_EXTRACT: u32 = 11;
const OP_INVERT: u32 = 12;
const OP_INVERT_ALPHA: u32 = 13;
const OP_POSTERIZE: u32 = 14;
const OP_ASC_CDL: u32 = 15;
const OP_CHANNEL_MIX: u32 = 16;
const OP_COLOR_REPLACE: u32 = 17;
const OP_ALPHA_ADJUST: u32 = 18;
const OP_VIGNETTE: u32 = 19;
const OP_BOX: u32 = 20;
const OP_DIRECTIONAL: u32 = 22;
const OP_UNSHARP: u32 = 23;
const OP_CROP: u32 = 24;
const OP_RESAMPLE: u32 = 25;
const OP_HFLIP: u32 = 26;
const OP_VFLIP: u32 = 27;
const OP_MIRROR: u32 = 28;
const OP_OFFSET: u32 = 29;
const OP_VIDEO_LIMITER: u32 = 30;
const OP_LUMETRI: u32 = 31;
const OP_BOKEH_DOWN: u32 = 32;
const OP_BOKEH_BOOST: u32 = 33;
const OP_BOKEH: u32 = 34;
const OP_BOKEH_UP: u32 = 35;
const OP_THREE_WAY: u32 = 36;
const OP_MOTION_RESAMPLE: u32 = 37;
// Mod: effects that were CPU-only
const OP_RGB_SPLIT: u32 = 38;
const OP_MOSAIC: u32 = 39;
const OP_NOISE: u32 = 40;
const OP_WARP: u32 = 41;
const OP_ALPHA_PLANE: u32 = 42;
const OP_ALPHA_GLOW: u32 = 43;
const OP_LENS_FLARE: u32 = 44;
const OP_GRADIENT: u32 = 45;
const OP_CHECKERBOARD: u32 = 46;
const OP_ELLIPSE: u32 = 47;
const OP_HIGHLIGHTS: u32 = 48;
const OP_ACC: u32 = 49;
const OP_GLOW_ADD: u32 = 50;
const OP_EDGES: u32 = 51;
const OP_EDGE_FIX: u32 = 52;
const OP_EDGE_LIGHT: u32 = 53;
const OP_STREAK: u32 = 54;
const OP_MAGNIFY: u32 = 55;
const OP_TURBULENT: u32 = 56;
const OP_CELL_PATTERN: u32 = 57;
const OP_LIGHT_LEAKS: u32 = 58;
const OP_RAYS: u32 = 59;
const OP_COLOR_EMBOSS: u32 = 60;
const OP_SHADOW_INIT: u32 = 61;
const OP_SHADOW_PASS: u32 = 62;
const OP_SHADOW_SHADE: u32 = 63;
const OP_SHADOW_COMBINE: u32 = 64;
const OP_BLOCK_DISSOLVE: u32 = 65;
const OP_LINEAR_WIPE: u32 = 66;
const OP_ROUGHEN: u32 = 67;
const OP_BRUSH_STROKES: u32 = 68;
const OP_GRADIENT_WIPE: u32 = 69;
// Mod: Maku flagship VFX, projective homography warp, and GPU opacity masks
const OP_HOMOGRAPHY: u32 = 70;
const OP_SHUTTER_AFFINE: u32 = 71;
const OP_FC_TURBULENCE: u32 = 72;
const OP_FC_DISPLACE: u32 = 73;
const OP_FC_GLOW_SRC: u32 = 74;
const OP_FC_GLOW_FINISH: u32 = 75;
const OP_MASK_ALPHA: u32 = 76;

// Mod: the slots a glow keeps: the picture it started from, its highlights (or edge core), the
// running sum of its blurred parts
const SLOT_ORIG: usize = 0;
const SLOT_HI: usize = 1;
const SLOT_ACC: usize = 2;

fn glow_steps(g: &filmcraft_render::vfx::Glow, boxes: &[(Vec<u32>, Vec<u32>)], out: &mut Vec<Step>) {
    // `vfx::Glow::apply`: highlights kept, each part blurred from them and summed, the
    // sum added onto the original
    let mut hi = step(OP_HIGHLIGHTS, [0; 4], &[g.threshold, g.soft, g.sat, g.tint_k, g.tint[0], g.tint[1], g.tint[2]]);
    hi.slots = SlotUse { pin_input: Some(SLOT_ORIG), save: Some(SLOT_HI), ..Default::default() };
    out.push(hi);
    for (j, (part, b)) in g.parts.iter().zip(boxes).enumerate() {
        let blurred = blur_slot(b, SLOT_HI, 0, out);
        let mut acc = step(OP_ACC, [(j > 0) as u32, 0, 0, 0], &[part.1]);
        acc.slots = SlotUse { src: (!blurred).then_some(SLOT_HI), aux: (j > 0).then_some(SLOT_ACC), save: Some(SLOT_ACC), ..Default::default() };
        out.push(acc);
    }
    let rt = g.retint.unwrap_or_default();
    let mut add = step(OP_GLOW_ADD, [g.screen as u32, 0, 0, 0], &[g.gain, g.gain, g.gain, g.retint.is_some() as u32 as f32, rt[0], rt[1], rt[2]]);
    add.slots = SlotUse { src: Some(SLOT_ACC), aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(add);
}

fn glint_steps(g: &filmcraft_render::vfx::Glint, out: &mut Vec<Step>) {
    // `vfx::Glint::apply`: per ray, the doubling streak passes from the highlights, its
    // normalisation as the running sum's weight
    let mut hi = step(OP_HIGHLIGHTS, [0; 4], &[g.threshold, 0.08, 1.0, 0.0]);
    hi.slots = SlotUse { pin_input: Some(SLOT_ORIG), save: Some(SLOT_HI), ..Default::default() };
    out.push(hi);
    for (j, &d) in g.dirs.iter().enumerate() {
        let (passes, norm) = filmcraft_render::vfx::streak_passes(d, g.len * 0.35, g.reach * 0.35);
        for (i, &(dx, dy, k)) in passes.iter().enumerate() {
            let mut st = step(OP_STREAK, [0; 4], &[dx, dy, k]);
            st.slots.src = (i == 0).then_some(SLOT_HI);
            out.push(st);
        }
        let mut acc = step(OP_ACC, [(j > 0) as u32, 0, 0, 0], &[norm]);
        acc.slots = SlotUse { src: passes.is_empty().then_some(SLOT_HI), aux: (j > 0).then_some(SLOT_ACC), save: Some(SLOT_ACC), ..Default::default() };
        out.push(acc);
    }
    let gain = g.gain();
    let mut add = step(OP_GLOW_ADD, [0; 4], &[gain[0], gain[1], gain[2], g.colorize, g.color[0], g.color[1], g.color[2]]);
    add.slots = SlotUse { src: Some(SLOT_ACC), aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(add);
}

/// Mod: `vfx::VolumetricRays::apply`: the highlights halved while wider than 960 (Bokeh's
/// passes, on the top-left part of the textures), the rays gathered there, scaled back up and
/// added onto the original.
fn rays_steps(v: &filmcraft_render::vfx::VolumetricRays, w: u32, h: u32, out: &mut Vec<Step>) {
    let mut hi = step(OP_HIGHLIGHTS, [0; 4], &[v.threshold, 0.1, 1.0, 0.0]);
    hi.slots = SlotUse { pin_input: Some(SLOT_ORIG), ..Default::default() };
    out.push(hi);
    let (mut ww, mut wh, mut down) = (w, h, 1.0f64);
    while ww > 960 {
        out.push(step(OP_BOKEH_DOWN, [ww, wh, 0, 0], &[]));
        (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
        down *= 2.0;
    }
    let (ccx, ccy) = ((v.c[0] / down) as f32, (v.c[1] / down) as f32);
    out.push(step(OP_RAYS, [ww, wh, filmcraft_render::vfx::RAY_SAMPLES as u32, 0], &[ccx, ccy, v.len]));
    if down > 1.0 {
        let m = filmcraft_geom::Affine::scale(w as f64 / ww as f64, h as f64 / wh as f64);
        if let Some(inv) = m.inverse() {
            out.push(step(OP_BOKEH_UP, [ww, wh, 0, 0], &[inv.a as f32, inv.d as f32, inv.e as f32, inv.f as f32]));
        }
    }
    let g = v.gain();
    let mut add = step(OP_GLOW_ADD, [0, v.only as u32, 0, 0], &[g[0], g[1], g[2], 0.0]);
    add.slots = SlotUse { aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(add);
}

/// Mod: `vfx::LongShadow::apply`: the distance along the shadow from the opaque parts (red) by
/// doubling passes, shaded, softened, and drawn under (or instead of) the original.
fn long_shadow_steps(l: &filmcraft_render::vfx::LongShadow, soften: &(Vec<u32>, Vec<u32>), out: &mut Vec<Step>) {
    let mut init = step(OP_SHADOW_INIT, [0; 4], &[]);
    init.slots = SlotUse { pin_input: Some(SLOT_ORIG), ..Default::default() };
    out.push(init);
    for s in l.steps() {
        out.push(step(OP_SHADOW_PASS, [0; 4], &[l.d[0], l.d[1], s]));
    }
    out.push(step(OP_SHADOW_SHADE, [l.fade as u32, 0, 0, 0], &[l.reach, l.len, l.opacity]));
    boxes_masked(&soften.0, false, false, 1, out);
    boxes_masked(&soften.1, true, false, 1, out);
    let mut comb = step(OP_SHADOW_COMBINE, [l.only as u32, 0, 0, 0], &[l.color[0], l.color[1], l.color[2]]);
    comb.slots = SlotUse { aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(comb);
}

/// Mod: `vfx::RoughenEdges::apply`: the alpha (red) blurred into the border depth, then the
/// roughened edge cut from the original.
fn roughen_steps(r: &filmcraft_render::vfx::RoughenEdges, boxes: &(Vec<u32>, Vec<u32>), out: &mut Vec<Step>) {
    let mut plane = step(OP_ALPHA_PLANE, [0; 4], &[]);
    plane.slots = SlotUse { pin_input: Some(SLOT_ORIG), ..Default::default() };
    out.push(plane);
    boxes_masked(&boxes.0, false, false, 1, out);
    boxes_masked(&boxes.1, true, false, 1, out);
    let mut cut = step(
        OP_ROUGHEN,
        [r.kind, 0, r.seed as u32, (r.seed >> 32) as u32],
        &[r.sharp, r.infl, r.scale, r.stretch, r.off[0], r.off[1], r.cplx, r.evo, r.edge_color[0], r.edge_color[1], r.edge_color[2]],
    );
    cut.slots = SlotUse { aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(cut);
}

fn edge_glow_steps(g: &filmcraft_render::vfx::EdgeGlow, width_boxes: &(Vec<u32>, Vec<u32>), halo_boxes: &(Vec<u32>, Vec<u32>), out: &mut Vec<Step>) {
    // `vfx::EdgeGlow::apply`: the edge mask (red) widened into the core, blurred into the
    // halo, both lit and added onto the original
    let mut edges = step(OP_EDGES, [0; 4], &[g.threshold]);
    edges.slots = SlotUse { pin_input: Some(SLOT_ORIG), ..Default::default() };
    out.push(edges);
    if g.width > 1.0 {
        boxes_masked(&width_boxes.0, false, false, 1, out);
        boxes_masked(&width_boxes.1, true, false, 1, out);
        out.push(step(OP_EDGE_FIX, [0; 4], &[]));
    }
    if let Some(last) = out.last_mut() {
        last.slots.save = Some(SLOT_HI);
    }
    let blurred = blur_slot(halo_boxes, SLOT_HI, 1, out);
    let mut light = step(OP_EDGE_LIGHT, [0; 4], &[g.intensity, g.color[0], g.color[1], g.color[2]]);
    light.slots = SlotUse { src: (!blurred).then_some(SLOT_HI), aux: Some(SLOT_HI), ..Default::default() };
    out.push(light);
    let mut add = step(OP_GLOW_ADD, [0, g.only as u32, 0, 0], &[1.0, 1.0, 1.0, 0.0]);
    add.slots = SlotUse { aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(add);
}

/// Mod: Gaussian box passes (x, then y) blurring slot `from` (only `mask`'s channels; 0: all).
/// False when there are none (the image to use is still in `from`).
fn blur_slot(boxes: &(Vec<u32>, Vec<u32>), from: usize, mask: u32, out: &mut Vec<Step>) -> bool {
    let at = out.len();
    boxes_masked(&boxes.0, false, false, mask, out);
    boxes_masked(&boxes.1, true, false, mask, out);
    match out.get_mut(at) {
        Some(first) => {
            first.slots.src = Some(from);
            true
        }
        None => false,
    }
}

type Target = (wgpu::Texture, wgpu::TextureView);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Family {
    Color,
    Blur,
    Geometry,
    Stylize,
    Mask,
    Run,
}

impl Family {
    // Mod: an opcode no family knows is no family (`None`: the GPU path declines the chain) rather than a panic
    fn for_step(step: &Step) -> Option<Self> {
        if step.run {
            return Some(Self::Run);
        }
        Some(match step.code {
            OP_INVERT_ALPHA
            | OP_ALPHA_ADJUST
            | OP_VIGNETTE
            | OP_VIDEO_LIMITER
            | OP_LUMETRI
            | OP_ASC_CDL
            | OP_BLACK_WHITE
            | OP_BRIGHTNESS_CONTRAST
            | OP_CHANGE_TO_COLOR
            | OP_CHANNEL_MIX
            | OP_COLOR_BALANCE
            | OP_COLOR_PASS
            | OP_COLOR_REPLACE
            | OP_EXTRACT
            | OP_GAMMA
            | OP_INVERT
            | OP_LEAVE_COLOR
            | OP_LEVELS
            | OP_POSTERIZE
            | OP_PROC_AMP
            | OP_THREE_WAY
            | OP_TINT => Self::Color,
            OP_BOX | OP_DIRECTIONAL | OP_UNSHARP | OP_HIGHLIGHTS | OP_ACC | OP_GLOW_ADD | OP_STREAK | OP_SHADOW_INIT | OP_SHADOW_PASS | OP_SHADOW_SHADE
            | OP_SHADOW_COMBINE | OP_FC_GLOW_SRC | OP_FC_GLOW_FINISH | OP_BOKEH_DOWN | OP_BOKEH_BOOST | OP_BOKEH | OP_BOKEH_UP => Self::Blur,
            OP_CROP | OP_RESAMPLE | OP_MOTION_RESAMPLE | OP_HFLIP | OP_WARP | OP_TURBULENT | OP_MAGNIFY | OP_VFLIP | OP_MIRROR | OP_OFFSET | OP_HOMOGRAPHY
            | OP_SHUTTER_AFFINE | OP_FC_TURBULENCE | OP_FC_DISPLACE => Self::Geometry,
            OP_RGB_SPLIT | OP_MOSAIC | OP_ALPHA_PLANE | OP_ALPHA_GLOW | OP_LENS_FLARE | OP_GRADIENT | OP_CHECKERBOARD | OP_ELLIPSE | OP_CELL_PATTERN
            | OP_LIGHT_LEAKS | OP_RAYS | OP_COLOR_EMBOSS | OP_BRUSH_STROKES | OP_ROUGHEN | OP_EDGES | OP_EDGE_FIX | OP_EDGE_LIGHT | OP_NOISE => Self::Stylize,
            OP_GRADIENT_WIPE | OP_BLOCK_DISSOLVE | OP_LINEAR_WIPE | OP_MASK_ALPHA => Self::Mask,
            _ => return None,
        })
    }

    fn shader(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Color => ("fx-color", include_str!("fx_color.wgsl"), "fx_px"),
            Self::Blur => ("fx-blur", include_str!("fx_blur.wgsl"), "fx_px"),
            Self::Geometry => ("fx-geometry", include_str!("fx_geometry.wgsl"), "fx_px"),
            Self::Stylize => ("fx-stylize", include_str!("fx_stylize.wgsl"), "fx_px"),
            Self::Mask => ("fx-mask", include_str!("fx_mask.wgsl"), "fx_px"),
            Self::Run => ("fx-run", include_str!("fx_run.wgsl"), "fx_run"),
        }
    }
}

pub(crate) struct PreparedFx {
    size: (u32, u32),
    steps: Vec<Step>,
    routing: Routing,
}

pub(crate) struct FxStage {
    pipelines: HashMap<Family, Option<wgpu::ComputePipeline>>,
    layout: wgpu::PipelineLayout,
    shader_override: Option<&'static str>,
    bgl: wgpu::BindGroupLayout,
    /// Draws a layer's source into a working texture (`composite.wgsl` `fs`, no blending).
    source: Option<Option<wgpu::RenderPipeline>>,
    composite: wgpu::ShaderModule,
    layer_bgl: wgpu::BindGroupLayout,
    pool: HashMap<(u32, u32), Vec<Target>>,
    used: HashSet<(u32, u32)>,
    /// Open [`begin_frame`](Self::begin_frame)s.
    frames: u32,
    /// Working textures created so far (a steady stream of frames creates none).
    created: u64,
    uniforms: crate::UniformPool,
}

/// One compute pass of a job.
struct Dispatch {
    pipeline: wgpu::ComputePipeline,
    bg: wgpu::BindGroup,
    groups: (u32, u32),
}

/// The recorded work of one layer's effects (bind groups made; recorded into the frame's encoder
/// right before the layer is drawn, so layers can share pooled textures).
pub(crate) struct FxJob {
    source_bg: wgpu::BindGroup,
    source_target: wgpu::TextureView,
    dispatches: Vec<Dispatch>,
    /// The texture holding the result.
    pub(crate) result: wgpu::TextureView,
    pub(crate) result_texture: wgpu::Texture,
}

/// One pass before texture routing: entry point, op code, integer and float parameters.
struct Step {
    run: bool,
    code: u32,
    i1: [u32; 4],
    p: [f32; 24],
    /// Unsharp combine: reads the blurred image and the original.
    combine: bool,
    /// A blur pass of Unsharp Mask (the original stays untouched until the combine).
    unsharp_blur: bool,
    /// Bokeh Blur's gather: its kernel (`filmcraft_render::vfx::bokeh_kernel`), read as the aux
    /// texture.
    kernel: Vec<(i32, i32, f32)>,
    /// Extra float4 texels for `OP_MOTION_RESAMPLE` (3 texels per sample), read as the aux texture.
    aux_texels: Vec<[f32; 4]>,
    /// Mod: named images an effect keeps across its passes (`SLOTS` of them), e.g. a glow's
    /// original, highlights and running sum.
    slots: SlotUse,
}

/// Mod: how a step uses the slots: pin its input as slot `pin_input` first, read slot `src`
/// instead of the previous result, bind slot `aux` as the aux texture, pin its output as slot
/// `save`, and with `release` free every slot afterwards (the effect's last pass).
#[derive(Clone, Copy, Default)]
struct SlotUse {
    pin_input: Option<usize>,
    src: Option<usize>,
    aux: Option<usize>,
    save: Option<usize>,
    release: bool,
}

const SLOTS: usize = 4;

/// Mod: the texture each step reads (`src`), writes (`dst`) and binds as aux (a slot's, or
/// Unsharp's original), and the texture count, worked out before any texture is made.
struct Routing {
    passes: Vec<(usize, usize, Option<usize>)>,
    count: usize,
    result: usize,
}

fn route(all: &[Step]) -> Option<Routing> {
    let mut passes = Vec::with_capacity(all.len());
    let mut cur = 0usize;
    let mut count = 1usize;
    // Unsharp: the image its blur started from (kept while its blur passes run)
    let mut orig: Option<usize> = None;
    let mut slots: [Option<usize>; SLOTS] = [None; SLOTS];
    for s in all {
        let u = s.slots;
        if let Some(k) = u.pin_input {
            *slots.get_mut(k)? = Some(cur);
        }
        // (an Unsharp without blur passes, radius 0, combines the original with itself)
        if (s.unsharp_blur || s.combine) && orig.is_none() {
            orig = Some(cur);
        }
        let keep = if s.unsharp_blur || s.combine { orig } else { None };
        let src = match u.src {
            Some(k) => (*slots.get(k)?)?,
            None => cur,
        };
        let aux = match u.aux {
            Some(k) => Some((*slots.get(k)?)?),
            None if s.combine => orig,
            None => None,
        };
        let dst = (0..).find(|k| *k != src && *k != cur && Some(*k) != keep && Some(*k) != aux && !slots.contains(&Some(*k)))?;
        count = count.max(dst + 1);
        passes.push((src, dst, aux));
        cur = dst;
        if let Some(k) = u.save {
            *slots.get_mut(k)? = Some(dst);
        }
        if u.release {
            slots = [None; SLOTS];
        }
        if s.combine {
            orig = None;
        }
    }
    Some(Routing { passes, count, result: cur })
}

fn step(code: u32, i1: [u32; 4], p: &[f32]) -> Step {
    let mut q = [0.0; 24];
    for (d, s) in q.iter_mut().zip(p) {
        *d = *s;
    }
    Step { run: false, code, i1, p: q, combine: false, unsharp_blur: false, kernel: Vec::new(), aux_texels: Vec::new(), slots: SlotUse::default() }
}

/// Texels a row of a kernel texture holds.
const KERNEL_ROW: usize = 64;

/// Pack `texels` (at most `KERNEL_ROW` per row) into an `Rgba32Float` aux texture.
fn aux_table_texture(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, data: &[[f32; 4]]) -> wgpu::TextureView {
    let rows = data.len().div_ceil(KERNEL_ROW).max(1);
    let mut texels = vec![0f32; rows * KERNEL_ROW * 4];
    for (t, v) in texels.as_chunks_mut::<4>().0.iter_mut().zip(data) {
        *t = *v;
    }
    let size = wgpu::Extent3d { width: KERNEL_ROW as u32, height: rows as u32, depth_or_array_layers: 1 };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = texels.iter().flat_map(|v| v.to_le_bytes()).collect();
    queue.write_texture(
        t.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((KERNEL_ROW * 16) as u32), rows_per_image: Some(rows as u32) },
        size,
    );
    t.create_view(&Default::default())
}

/// Bokeh Blur's kernel as a texture: entry `k` at (`k` % [`KERNEL_ROW`], `k` / [`KERNEL_ROW`]),
/// (dx, dy, weight, 0). At most 2500 entries: 40 rows.
fn kernel_texture(device: &wgpu::Device, queue: &wgpu::Queue, kernel: &[(i32, i32, f32)]) -> wgpu::TextureView {
    let data: Vec<[f32; 4]> = kernel.iter().map(|&(dx, dy, wt)| [dx as f32, dy as f32, wt, 0.0]).collect();
    aux_table_texture(device, queue, "filmcraft-fx-kernel", &data)
}

/// Box passes along x (vertical = false) or y for the radii (radius 0 is a no-op on the CPU).
/// `mask`: the channels blurred (bit 0 = R … bit 3 = A); 0 = all, the others pass through.
fn boxes(radii: &[u32], vertical: bool, repeat: bool, out: &mut Vec<Step>) {
    boxes_masked(radii, vertical, repeat, 0, out);
}

fn boxes_masked(radii: &[u32], vertical: bool, repeat: bool, mask: u32, out: &mut Vec<Step>) {
    for &r in radii.iter().filter(|r| **r > 0) {
        let mut s = step(OP_BOX, [r, repeat as u32, vertical as u32, mask], &[]);
        s.run = r > BOX_PER_PIXEL_MAX;
        out.push(s);
    }
}

/// Whether `ops` compiles to zero GPU passes on a `w`×`h` working image (e.g. empty or
/// identity-only adjustment layers).
pub(crate) fn is_noop(ops: &[FxOp], w: u32, h: u32) -> bool {
    let (w, h) = (w.max(1), h.max(1));
    ops.iter().all(|op| steps(op, w, h).is_empty())
}

// Mod: these arms of `steps` live in their own functions to keep its cognitive complexity within the clippy limit
fn warp_step(m: WarpMap) -> Step {
    match m {
        // the CPU maps in f64; the GPU gets f32 parameters, the wave's phase as a fraction of
        // a cycle so a long timeline does not cost the sine its precision
        WarpMap::Twirl { c, ang, rad } => step(OP_WARP, [0, 0, 0, 0], &[c[0] as f32, c[1] as f32, ang as f32, rad as f32]),
        WarpMap::Wave { hgt, wid, phase, u } => {
            let cycles = (phase / std::f64::consts::TAU).rem_euclid(1.0);
            step(OP_WARP, [1, 0, 0, 0], &[hgt as f32, wid as f32, cycles as f32, u[0] as f32, u[1] as f32])
        }
        WarpMap::Lens { k, c, norm } => step(OP_WARP, [2, 0, 0, 0], &[k as f32, c[0] as f32, c[1] as f32, norm as f32]),
        WarpMap::Spherize { c, r } => step(OP_WARP, [3, 0, 0, 0], &[c[0] as f32, c[1] as f32, r as f32]),
    }
}

fn alpha_glow_steps(g: &filmcraft_render::vfx::AlphaGlow, boxes: &[u32], out: &mut Vec<Step>) {
    // as Unsharp Mask: the original is kept while its alpha, alone in red, is blurred,
    // then the combine reads both (`vfx::AlphaGlow::apply`)
    let mut pre = vec![step(OP_ALPHA_PLANE, [0; 4], &[])];
    boxes_masked(boxes, false, false, 1, &mut pre);
    boxes_masked(boxes, true, false, 1, &mut pre);
    for s in &mut pre {
        s.unsharp_blur = true;
    }
    out.extend(pre);
    let mut s = step(OP_ALPHA_GLOW, [g.use_end as u32, g.fade as u32, 0, 0], &[g.bright, g.start[0], g.start[1], g.start[2], g.end[0], g.end[1], g.end[2]]);
    s.combine = true;
    out.push(s);
}

fn lens_flare_steps(l: &filmcraft_render::vfx::LensFlare, out: &mut Vec<Step>) {
    // ghosts in a table: (centre, radius), (colour)
    let mut s = step(
        OP_LENS_FLARE,
        [l.lens, l.ghosts.len() as u32, 0, 0],
        &[l.c[0] as f32, l.c[1] as f32, l.scale as f32, l.core_k as f32, l.k, l.tint[0], l.tint[1], l.tint[2]],
    );
    s.aux_texels = l.ghosts.iter().flat_map(|(c, r, hue)| [[c[0] as f32, c[1] as f32, *r as f32, 0.0], [hue[0], hue[1], hue[2], 0.0]]).collect();
    if s.aux_texels.is_empty() {
        s.aux_texels.push([0.0; 4]);
    }
    out.push(s);
}

fn craft_glow_steps(g: &filmcraft_render::vfx::CraftGlow, boxes: &[(Vec<u32>, Vec<u32>); 3], out: &mut Vec<Step>) {
    let mut hi = step(
        OP_FC_GLOW_SRC,
        [g.source, g.invert as u32, g.color_source, 0],
        &[g.lo, g.hi, g.tol, 0.0, g.key[0], g.key[1], g.key[2], 0.0, g.custom[0], g.custom[1], g.custom[2]],
    );
    hi.slots = SlotUse { pin_input: Some(SLOT_ORIG), save: Some(SLOT_HI), ..Default::default() };
    out.push(hi);
    const WEIGHTS: [f32; 3] = [0.45, 0.35, 0.3];
    for (j, (b, &weight)) in boxes.iter().zip(&WEIGHTS).enumerate() {
        let blurred = blur_slot(b, SLOT_HI, 0, out);
        let mut acc = step(OP_ACC, [(j > 0) as u32, 0, 0, 0], &[weight]);
        acc.slots = SlotUse { src: (!blurred).then_some(SLOT_HI), aux: (j > 0).then_some(SLOT_ACC), save: Some(SLOT_ACC), ..Default::default() };
        out.push(acc);
    }
    let mut fin = step(
        OP_FC_GLOW_FINISH,
        [g.color_source, g.behind as u32, g.blend, g.protect as u32],
        &[g.sat, g.hot, g.gain, g.chroma, g.grad_inner[0], g.grad_inner[1], g.grad_inner[2], 0.0, g.grad_outer[0], g.grad_outer[1], g.grad_outer[2]],
    );
    fin.slots = SlotUse { src: Some(SLOT_ACC), aux: Some(SLOT_ORIG), release: true, ..Default::default() };
    out.push(fin);
}

fn opacity_mask_steps(masks: &[filmcraft_render::mask::FlatMask], out: &mut Vec<Step>) {
    let active: Vec<&filmcraft_render::mask::FlatMask> = masks.iter().filter(|m| m.mode.index() != 0).collect();
    if !active.is_empty() {
        // Pack masks into aux_texels:
        // Header: 2 texels per mask (start_pt, len_pt, mode, inverted) + (feather, expansion, opacity, 0)
        // Followed by points: 2 points (x0, y0, x1, y1) per texel starting at `pt_base = active.len() * 2`.
        let count = active.len();
        let mut texels = Vec::with_capacity(count * 2 + 64);
        let mut pt_cursor: u32 = 0;
        for m in &active {
            let len = m.pts.len() as u32;
            texels.push([f32::from_bits(pt_cursor), f32::from_bits(len), f32::from_bits(m.mode.index()), f32::from_bits(u32::from(m.inverted))]);
            texels.push([m.feather, m.expansion, m.opacity, 0.0]);
            pt_cursor += len;
        }
        let mut all_pts: Vec<[f32; 2]> = Vec::with_capacity(pt_cursor as usize);
        for m in &active {
            all_pts.extend_from_slice(&m.pts);
        }
        for pair in all_pts.chunks(2) {
            let p0 = pair[0];
            let p1 = pair.get(1).copied().unwrap_or([0.0, 0.0]);
            texels.push([p0[0], p0[1], p1[0], p1[1]]);
        }
        let mut s = step(OP_MASK_ALPHA, [count as u32, (count * 2) as u32, 0, 0], &[]);
        s.aux_texels = texels;
        out.push(s);
    }
}

/// The passes of an op on a `w`×`h` working image (empty: no-op). Unsharp's blur passes come
/// first, then the combine.
fn steps(op: &FxOp, w: u32, h: u32) -> Vec<Step> {
    let mut out = Vec::new();
    match op {
        FxOp::BrightnessContrast { br, co } => out.push(step(OP_BRIGHTNESS_CONTRAST, [0; 4], &[*br, *co])),
        FxOp::ProcAmp { br, co, hue, sat } => out.push(step(OP_PROC_AMP, [0; 4], &[*br, *co, *hue, *sat])),
        FxOp::Tint { black, white, amount } => {
            out.push(step(OP_TINT, [0; 4], &[black[0], black[1], black[2], *amount, white[0], white[1], white[2]]));
        }
        FxOp::BlackWhite => out.push(step(OP_BLACK_WHITE, [0; 4], &[])),
        FxOp::ColorBalance { sh, md, hi, preserve } => {
            out.push(step(OP_COLOR_BALANCE, [*preserve as u32, 0, 0, 0], &[sh[0], sh[1], sh[2], 0.0, md[0], md[1], md[2], 0.0, hi[0], hi[1], hi[2]]))
        }
        FxOp::ThreeWay { sh, md, hi, range, sat } => out.push(step(
            OP_THREE_WAY,
            [op.is_identity_three_way() as u32, 0, 0, 0],
            &[sh[0], sh[1], sh[2], sh[3], md[0], md[1], md[2], md[3], hi[0], hi[1], hi[2], hi[3], range[0], range[1], range[2], range[3], *sat],
        )),
        FxOp::LeaveColor { amount, key_hue, tol, soft } => out.push(step(OP_LEAVE_COLOR, [0; 4], &[*amount, *key_hue, *tol, *soft])),
        FxOp::ChangeToColor { from_hue, to_hue, tol, soft } => out.push(step(OP_CHANGE_TO_COLOR, [0; 4], &[*from_hue, *to_hue, *tol, *soft])),
        FxOp::ColorPass { key, sim, reverse } => out.push(step(OP_COLOR_PASS, [*reverse as u32, 0, 0, 0], &[key[0], key[1], key[2], *sim])),
        FxOp::Gamma { g } => out.push(step(OP_GAMMA, [0; 4], &[*g])),
        FxOp::Levels { ib, iw, ob, ow, g } => out.push(step(OP_LEVELS, [0; 4], &[*ib, *iw, *ob, *ow, *g])),
        FxOp::Extract { lo, hi, soft, invert } => out.push(step(OP_EXTRACT, [*invert as u32, 0, 0, 0], &[*lo, *hi, *soft])),
        FxOp::Invert { channel: 4, blend } => out.push(step(OP_INVERT_ALPHA, [0; 4], &[*blend])),
        FxOp::Invert { channel, blend } => out.push(step(OP_INVERT, [*channel, 0, 0, 0], &[*blend])),
        FxOp::Posterize { n } => out.push(step(OP_POSTERIZE, [0; 4], &[*n])),
        FxOp::RgbSplit { amt, radial, ang, center, blend } => {
            if amt.abs() >= 1e-3 {
                // the CPU's trigonometry and half diagonal, so only the sampling runs on the GPU
                let maxd = ((w as f64).hypot(h as f64) / 2.0) as f32;
                out.push(step(OP_RGB_SPLIT, [*radial as u32, 0, 0, 0], &[*amt, ang.cos() * amt, ang.sin() * amt, *blend, center[0], center[1], maxd]));
            }
        }
        FxOp::Mosaic { bx, by, soft } => {
            let bw = (w as f32 / *bx as f32).max(1.0);
            let bh = (h as f32 / *by as f32).max(1.0);
            let (nx, ny) = (((w as f32 / bw).ceil() as u32).max(1), ((h as f32 / bh).ceil() as u32).max(1));
            out.push(step(OP_MOSAIC, [nx, ny, 0, 0], &[bw, bh, *soft]));
        }
        FxOp::Noise { amt, colored, clip, grain, frame } => {
            if *amt > 0.0 {
                out.push(step(OP_NOISE, [*colored as u32, *clip as u32, *frame as u32, (*frame >> 32) as u32], &[*amt, *grain]));
            }
        }
        FxOp::Warp(m) => out.push(warp_step(*m)),
        FxOp::AlphaGlow { glow: Some(g), boxes } => alpha_glow_steps(g, boxes, &mut out),
        FxOp::AlphaGlow { glow: None, .. } => {}
        FxOp::LensFlare(l) => lens_flare_steps(l, &mut out),
        FxOp::Gradient(g) => {
            let (sc, ec) = (g.start_color, g.end_color);
            out.push(step(
                OP_GRADIENT,
                [g.shape, 0, 0, 0],
                &[g.start[0], g.start[1], g.v[0], g.v[1], g.gamma, g.blend, g.scatter, 0.0, sc[0], sc[1], sc[2], sc[3], ec[0], ec[1], ec[2], ec[3]],
            ))
        }
        FxOp::Checkerboard(c) => out.push(step(
            OP_CHECKERBOARD,
            [c.mode, 0, 0, 0],
            &[c.anchor[0], c.anchor[1], c.cell[0], c.cell[1], c.color[0], c.color[1], c.color[2], c.feather, c.opacity],
        )),
        FxOp::Ellipse(el) => out.push(step(
            OP_ELLIPSE,
            [el.composite as u32, 0, 0, 0],
            &[
                el.center[0],
                el.center[1],
                el.radii[0],
                el.radii[1],
                el.inside[0],
                el.inside[1],
                el.inside[2],
                el.thickness,
                el.outside[0],
                el.outside[1],
                el.outside[2],
                el.soft,
            ],
        )),
        FxOp::Glow { glow, boxes } => glow_steps(glow, boxes, &mut out),
        FxOp::Glint(g) => glint_steps(g, &mut out),
        FxOp::VolumetricRays(v) => rays_steps(v, w, h, &mut out),
        FxOp::BrushStrokes(Some(b)) => out.push(step(OP_BRUSH_STROKES, [b.steps as u32, b.surface, 0, 0], &[b.angle, b.size, b.len, b.rnd, b.cell, b.blend])),
        FxOp::BrushStrokes(None) => {}
        FxOp::GradientWipe { completion, soft, invert } => {
            if *completion > 0.0 {
                out.push(step(OP_GRADIENT_WIPE, [*invert as u32, 0, 0, 0], &[*completion, *soft]));
            }
        }
        FxOp::HomographyWarp { inv_h, src_size, clip_unit, edges } => {
            out.push(step(
                OP_HOMOGRAPHY,
                [*clip_unit as u32, *edges, 0, 0],
                &[inv_h[0], inv_h[1], inv_h[2], inv_h[3], inv_h[4], inv_h[5], inv_h[6], inv_h[7], inv_h[8], src_size[0], src_size[1]],
            ));
        }
        FxOp::ShutterAffine(sa) => {
            if !sa.samples.is_empty() {
                let mut texels = Vec::with_capacity(sa.samples.len() * 2);
                for &(m, op) in &sa.samples {
                    texels.push([m[0], m[1], m[2], op]);
                    texels.push([m[3], m[4], m[5], 0.0]);
                }
                let mut s = step(OP_SHUTTER_AFFINE, [sa.samples.len() as u32, sa.glitch_rgb as u32, sa.edges, 0], &[]);
                s.aux_texels = texels;
                out.push(s);
            }
        }
        FxOp::CraftTurbulence(ct) => {
            if ct.amount.abs() >= 1e-4 {
                let s_lo = (ct.seed & 0xffff_ffff) as u32;
                let s_hi = (ct.seed >> 32) as u32;
                out.push(step(OP_FC_TURBULENCE, [ct.dir, ct.pin, ct.edges, s_lo], &[ct.amount, ct.size, ct.cplx, ct.tau, ct.ox, ct.oy, f32::from_bits(s_hi)]));
            }
        }
        FxOp::CraftDisplace(cd) => {
            if cd.mh.abs() >= 1e-4 || cd.mv.abs() >= 1e-4 {
                let s_lo = (cd.seed & 0xffff_ffff) as u32;
                let s_hi = (cd.seed >> 32) as u32;
                out.push(step(OP_FC_DISPLACE, [cd.mode, cd.edges, s_lo, s_hi], &[cd.mh, cd.mv, cd.size, cd.speed, cd.t]));
            }
        }
        FxOp::CraftGlow { glow: g, boxes } => craft_glow_steps(g, boxes, &mut out),
        FxOp::OpacityMasks { masks } => opacity_mask_steps(masks, &mut out),
        FxOp::BlockDissolve(b) => {
            if b.completion > 0.0 {
                out.push(step(OP_BLOCK_DISSOLVE, [b.soft as u32, 0, 0, 0], &[b.completion, b.block[0], b.block[1], b.feather]));
            }
        }
        FxOp::LinearWipe(l) => {
            if l.completion > 0.0 {
                out.push(step(OP_LINEAR_WIPE, [0; 4], &[l.completion, l.d[0], l.d[1], l.lo, l.ext, l.soft]));
            }
        }
        FxOp::RoughenEdges { edges: Some(r), boxes } => roughen_steps(r, boxes, &mut out),
        FxOp::RoughenEdges { edges: None, .. } => {}
        FxOp::ColorEmboss(c) => out.push(step(OP_COLOR_EMBOSS, [0; 4], &[c.d[0], c.d[1], c.contrast, c.blend])),
        FxOp::LongShadow { shadow: Some(l), soften } => long_shadow_steps(l, soften, &mut out),
        FxOp::LongShadow { shadow: None, .. } => {}
        FxOp::Turbulent(Some(t)) => out.push(step(
            OP_TURBULENT,
            [t.kind, t.pin, t.seed as u32, (t.seed >> 32) as u32],
            &[t.amount, t.size, t.o[0], t.o[1], t.cplx, t.ev[0], t.ev[1], t.ev[2], t.wh[0], t.wh[1]],
        )),
        FxOp::Turbulent(None) => {}
        FxOp::CellPattern(c) => out.push(step(
            OP_CELL_PATTERN,
            [c.pat, c.overflow | (c.invert as u32) << 8, c.seed as u32, (c.seed >> 32) as u32],
            &[c.contrast, c.disperse, c.size, c.evo, c.off[0], c.off[1]],
        )),
        FxOp::LightLeaks(l) => out.push(step(
            OP_LIGHT_LEAKS,
            [l.mode, 0, l.seed as u32, (l.seed >> 32) as u32],
            &[l.c1[0], l.c1[1], l.c1[2], l.intensity, l.c2[0], l.c2[1], l.c2[2], l.scale, l.dir[0], l.dir[1], l.t],
        )),
        FxOp::Magnify(m) => out.push(step(OP_MAGNIFY, [m.square as u32, m.mode, 0, 0], &[m.c[0] as f32, m.c[1] as f32, m.m as f32, m.r, m.feather, m.opacity])),
        FxOp::EdgeGlow { glow, width_boxes, halo_boxes } => edge_glow_steps(glow, width_boxes, halo_boxes, &mut out),
        FxOp::ChannelBlur { radii, repeat } => {
            for (ch, (rx, ry)) in radii.iter().enumerate() {
                boxes_masked(rx, false, *repeat, 1 << ch, &mut out);
                boxes_masked(ry, true, *repeat, 1 << ch, &mut out);
            }
        }
        FxOp::Gaussian { rx, ry, repeat } => {
            boxes(rx, false, *repeat, &mut out);
            boxes(ry, true, *repeat, &mut out);
        }
        FxOp::DirectionalBlur { dx, dy, steps } => {
            if *steps >= 2 {
                out.push(step(OP_DIRECTIONAL, [*steps, 0, 0, 0], &[*dx, *dy]));
            }
        }
        FxOp::Bokeh { levels, boost, threshold, sides, rot, rr, rings } => {
            if *rings > 0 {
                // `vfx::bokeh` on the top-left part of the working textures: each halving writes
                // the half-size image there, the boost and the gather work in place, and the
                // last pass scales it back up to the whole image.
                let (mut ww, mut wh) = (w, h);
                for _ in 0..*levels {
                    out.push(step(OP_BOKEH_DOWN, [ww, wh, 0, 0], &[]));
                    (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
                }
                if *boost > 0.0 {
                    out.push(step(OP_BOKEH_BOOST, [ww, wh, 0, 0], &[*boost, *threshold]));
                }
                let kernel = filmcraft_render::vfx::bokeh_kernel(*sides, *rot, *rr, *rings);
                let mut gather = step(OP_BOKEH, [ww, wh, kernel.len() as u32, 0], &[]);
                gather.kernel = kernel;
                out.push(gather);
                if *levels > 0 {
                    // `Image::transformed` by scale(w / ww, h / wh): its inverse, in f64 as there
                    let m = filmcraft_geom::Affine::scale(w as f64 / ww as f64, h as f64 / wh as f64);
                    if let Some(inv) = m.inverse() {
                        out.push(step(OP_BOKEH_UP, [ww, wh, 0, 0], &[inv.a as f32, inv.d as f32, inv.e as f32, inv.f as f32]));
                    }
                }
            }
        }
        FxOp::Unsharp { rx, ry, amount, threshold } => {
            boxes(rx, false, true, &mut out);
            boxes(ry, true, true, &mut out);
            for s in &mut out {
                s.unsharp_blur = true;
            }
            let mut s = step(OP_UNSHARP, [0; 4], &[*amount, *threshold]);
            s.combine = true;
            out.push(s);
        }
        FxOp::Crop { x0, x1, y0, y1, feather } => out.push(step(OP_CROP, [0; 4], &[*x0, *x1, *y0, *y1, *feather])),
        FxOp::Resample(r) => {
            if r.is_identity(w, h) {
                return out;
            }
            let op = if (r.opacity - 1.0).abs() < 1e-6 { 1.0 } else { r.opacity };
            match &r.inv {
                Some(m) => {
                    let (mut ww, mut wh) = (w, h);
                    for _ in 0..r.levels {
                        if ww < 2 || wh < 2 {
                            break;
                        }
                        out.push(step(OP_BOKEH_DOWN, [ww, wh, 0, 0], &[]));
                        (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
                    }
                    out.push(step(
                        OP_RESAMPLE,
                        r.rect,
                        &[m.a as f32, m.b as f32, m.c as f32, m.d as f32, m.e as f32, m.f as f32, op, 1.0, ww as f32, wh as f32],
                    ));
                }
                None => out.push(step(OP_RESAMPLE, [0; 4], &[0.0; 10])),
            }
        }
        FxOp::MotionResample { levels, samples } => {
            if samples.is_empty() {
                return out;
            }
            let (mut ww, mut wh) = (w, h);
            for _ in 0..*levels {
                if ww < 2 || wh < 2 {
                    break;
                }
                out.push(step(OP_BOKEH_DOWN, [ww, wh, 0, 0], &[]));
                (ww, wh) = ((ww / 2).max(1), (wh / 2).max(1));
            }
            let mut table = Vec::with_capacity(samples.len() * 3);
            for r in samples {
                let op = if (r.opacity - 1.0).abs() < 1e-6 { 1.0 } else { r.opacity };
                match &r.inv {
                    Some(m) => {
                        table.push([m.a as f32, m.b as f32, m.c as f32, m.d as f32]);
                        table.push([m.e as f32, m.f as f32, op, 1.0]);
                        table.push([r.rect[0] as f32, r.rect[1] as f32, r.rect[2] as f32, r.rect[3] as f32]);
                    }
                    None => {
                        table.push([0.0; 4]);
                        table.push([0.0; 4]);
                        table.push([0.0; 4]);
                    }
                }
            }
            let mut s = step(OP_MOTION_RESAMPLE, [samples.len() as u32, ww, wh, 0], &[]);
            s.aux_texels = table;
            out.push(s);
        }
        FxOp::HFlip => out.push(step(OP_HFLIP, [0; 4], &[])),
        FxOp::VFlip => out.push(step(OP_VFLIP, [0; 4], &[])),
        FxOp::Mirror { cx, cy, nx, ny } => out.push(step(OP_MIRROR, [0; 4], &[*cx, *cy, *nx, *ny])),
        FxOp::Offset { dx, dy, blend } => out.push(step(OP_OFFSET, [0; 4], &[*dx, *dy, *blend])),
        FxOp::AscCdl { slope: s, offset: o, power: p, sat } => {
            out.push(step(OP_ASC_CDL, [0; 4], &[s[0], s[1], s[2], *sat, o[0], o[1], o[2], 0.0, p[0], p[1], p[2]]));
        }
        FxOp::ChannelMix { m } => {
            let p: Vec<f32> = m.iter().flatten().copied().collect();
            out.push(step(OP_CHANNEL_MIX, [0; 4], &p));
        }
        FxOp::ColorReplace { sim, solid, target: t, replace: r, replace_hsl: h } => {
            out.push(step(OP_COLOR_REPLACE, [*solid as u32, 0, 0, 0], &[t[0], t[1], t[2], *sim, r[0], r[1], r[2], 0.0, h[0], h[1], h[2]]))
        }
        FxOp::AlphaAdjust { opacity, ignore, invert, mask_only } => {
            out.push(step(OP_ALPHA_ADJUST, [*ignore as u32, *invert as u32, *mask_only as u32, 0], &[*opacity]));
        }
        FxOp::Vignette { amount, midpoint, roundness, feather, target } => {
            if amount.abs() >= 1e-5 {
                out.push(step(OP_VIGNETTE, [0; 4], &[*amount, *midpoint, *roundness, *feather, target[0], target[1], target[2]]));
            }
        }
        FxOp::VideoLimiter { max, comp, axis, warn, warning_color } => {
            out.push(step(OP_VIDEO_LIMITER, [*axis, *warn as u32, 0, 0], &[*max, *comp, warning_color[0], warning_color[1], warning_color[2]]));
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
            let ge = [gains[0] * exposure, gains[1] * exposure, gains[2] * exposure];
            let b0 = -bl * 0.15;
            let w0 = 1.0 - wh * 0.15;
            let sh_k = sh * 0.35;
            let hl_k = hl * 0.35;
            let vround_aspect = filmcraft_render::gpufx::lumetri_vignette_aspect(*aspect, *vround);
            let st_k = [(st[0] - 0.5) * 0.3, (st[1] - 0.5) * 0.3, (st[2] - 0.5) * 0.3];
            let ht_k = [(ht[0] - 0.5) * 0.3, (ht[1] - 0.5) * 0.3, (ht[2] - 0.5) * 0.3];

            let p = [
                ge[0],
                ge[1],
                ge[2],
                b0,
                w0,
                sh_k,
                hl_k,
                *contrast,
                *faded,
                *sat,
                *vib,
                *va,
                *vmid,
                *vfeather,
                vround_aspect,
                0.0,
                st_k[0],
                st_k[1],
                st_k[2],
                0.0,
                ht_k[0],
                ht_k[1],
                ht_k[2],
                0.0,
            ];
            out.push(step(OP_LUMETRI, [*creative_on as u32, *vignette_on as u32, 0, 0], &p));
        }
    }
    out
}

impl FxStage {
    /// Whether `device` can run the stage: compute shaders with 16×16 workgroups and a storage
    /// texture (WebGL2-class devices can't; they render effects on the CPU).
    pub(crate) fn supported(device: &wgpu::Device) -> bool {
        let l = device.limits();
        l.max_storage_textures_per_shader_stage >= 1
            && l.max_compute_invocations_per_workgroup >= 256
            && l.max_compute_workgroup_size_x >= 64
            && l.max_compute_workgroup_size_y >= 16
            && l.max_compute_workgroups_per_dimension >= 1
    }

    pub(crate) fn new(device: &wgpu::Device, shader_override: Option<&'static str>, composite: &wgpu::ShaderModule, layer_bgl: &wgpu::BindGroupLayout) -> Self {
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fx"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                tex(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: FX_FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                tex(3),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("fx"), bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        Self {
            pipelines: HashMap::new(),
            layout: pl,
            shader_override,
            bgl,
            source: None,
            composite: composite.clone(),
            layer_bgl: layer_bgl.clone(),
            pool: HashMap::new(),
            used: HashSet::new(),
            frames: 0,
            created: 0,
            uniforms: crate::UniformPool::new("fx-u", 128),
        }
    }

    fn source_pipeline(&self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        let spl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fx-source"),
            bind_group_layouts: &[Some(&self.layer_bgl)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fx-source"),
            layout: Some(&spl),
            vertex: wgpu::VertexState { module: &self.composite, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.composite,
                entry_point: Some("fs_fx_source"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FX_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Resolve and compile all the pipelines before the caller chooses whether to run on the CPU.
    /// Cache failures as well as successes so a rejected family only compiles once.
    pub(crate) fn prepare(&mut self, device: &wgpu::Device, fx: &LayerFx) -> Option<PreparedFx> {
        let size = (fx.size.0.max(1), fx.size.1.max(1));
        if size.0.max(size.1) > device.limits().max_texture_dimension_2d {
            return None;
        }
        let steps: Vec<Step> = fx.ops.iter().flat_map(|op| steps(op, size.0, size.1)).collect();
        let routing = route(&steps)?;
        for step in &steps {
            let family = Family::for_step(step)?;
            self.pipelines
                .entry(family)
                .or_insert_with(|| {
                    let (label, body, entry) = family.shader();
                    crate::capture_fx_errors(device, || {
                        let wgsl = match self.shader_override {
                            Some(shader) => std::borrow::Cow::Borrowed(shader),
                            None => {
                                let pixel = if family == Family::Run { "" } else { include_str!("fx_pixel.wgsl") };
                                std::borrow::Cow::Owned([include_str!("fx_common.wgsl"), body, pixel].concat())
                            }
                        };
                        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(wgsl) });
                        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                            label: Some(label),
                            layout: Some(&self.layout),
                            module: &module,
                            entry_point: Some(entry),
                            compilation_options: Default::default(),
                            cache: None,
                        })
                    })
                })
                .as_ref()?;
        }
        if self.source.is_none() {
            self.source = Some(crate::capture_fx_errors(device, || self.source_pipeline(device)));
        }
        self.source.as_ref()?.as_ref()?;
        Some(PreparedFx { size, steps, routing })
    }

    #[cfg(test)]
    pub(crate) fn pipeline_count(&self) -> usize {
        self.pipelines.len()
    }

    #[cfg(test)]
    pub(crate) fn has_source_pipeline(&self) -> bool {
        self.source.is_some()
    }

    pub(crate) fn reset_uniforms(&mut self) {
        self.uniforms.reset();
    }

    /// Start a frame: pooled textures of sizes no layer uses by [`end_frame`](Self::end_frame)
    /// are released then. Frames nest (a composite of several steps is one frame around the
    /// layers of each step): the pool is trimmed when the outermost one ends.
    pub(crate) fn begin_frame(&mut self) {
        if self.frames == 0 {
            self.used.clear();
        }
        self.frames = self.frames.saturating_add(1);
    }

    pub(crate) fn end_frame(&mut self) {
        self.frames = self.frames.saturating_sub(1);
        if self.frames == 0 {
            let used = &self.used;
            self.pool.retain(|k, _| used.contains(k));
        }
    }

    #[cfg(test)]
    pub(crate) fn created(&self) -> u64 {
        self.created
    }

    /// No working textures held.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        self.pool.is_empty()
    }

    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32), n: usize) -> Vec<Target> {
        self.used.insert(size);
        let v = self.pool.entry(size).or_default();
        while v.len() < n {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("filmcraft-fx"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FX_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = t.create_view(&Default::default());
            v.push((t, view));
            self.created = self.created.saturating_add(1);
        }
        v.iter().take(n).cloned().collect()
    }

    /// Prepare the bind groups and dispatches, whose source draw uses `source_bg` (a layer bind group whose
    /// uniforms map the frame onto the working image).
    pub(crate) fn job(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        prepared: PreparedFx,
        source_bg: wgpu::BindGroup,
        dummy: &wgpu::TextureView,
    ) -> Option<FxJob> {
        let PreparedFx { size: (w, h), steps: all, routing } = prepared;
        let targets = self.targets(device, (w, h), routing.count.max(2));
        let views: Vec<wgpu::TextureView> = targets.iter().map(|t| t.1.clone()).collect();
        let mut dispatches = Vec::with_capacity(all.len());
        for (s, &(src, dst, aux_tex)) in all.iter().zip(&routing.passes) {
            let kernel = if !s.kernel.is_empty() {
                Some(kernel_texture(device, queue, &s.kernel))
            } else if !s.aux_texels.is_empty() {
                Some(aux_table_texture(device, queue, "filmcraft-fx-motion", &s.aux_texels))
            } else {
                None
            };
            let aux = match (aux_tex, &kernel) {
                (Some(o), _) => views.get(o)?,
                (_, Some(k)) => k,
                _ => dummy,
            };
            let mut bytes = [0u8; 128];
            let mut off = 0usize;
            for v in [s.code, w, h, 0].iter().chain(&s.i1) {
                bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
            for v in &s.p {
                bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
            let buf = self.uniforms.next(device, queue, &bytes);
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("fx"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(views.get(src)?) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(views.get(dst)?) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(aux) },
                ],
            });
            let groups = if s.run {
                let lines = if s.i1[2] != 0 { w } else { h };
                (lines.div_ceil(64), 1)
            } else {
                (w.div_ceil(16), h.div_ceil(16))
            };
            let pipeline = self.pipelines.get(&Family::for_step(s)?)?.as_ref()?.clone();
            dispatches.push(Dispatch { pipeline, bg, groups });
        }
        let cur = routing.result;
        Some(FxJob {
            source_bg,
            source_target: views.first()?.clone(),
            dispatches,
            result: views.get(cur)?.clone(),
            result_texture: targets.get(cur)?.0.clone(),
        })
    }

    /// Record a job (source draw, then its compute passes) into `enc`.
    pub(crate) fn record(&self, enc: &mut wgpu::CommandEncoder, job: &FxJob) {
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fx-source"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &job.source_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Mod: `prepare` built the source pipeline before any job could exist; without it the job draws nothing
            let Some(source) = self.source.as_ref().and_then(Option::as_ref) else { return };
            pass.set_pipeline(source);
            pass.set_bind_group(0, &job.source_bg, &[]);
            pass.draw(0..6, 0..1);
        }
        if job.dispatches.is_empty() {
            return;
        }
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("fx"), timestamp_writes: None });
        for d in &job.dispatches {
            pass.set_pipeline(&d.pipeline);
            pass.set_bind_group(0, &d.bg, &[]);
            pass.dispatch_workgroups(d.groups.0, d.groups.1, 1);
        }
    }
}
