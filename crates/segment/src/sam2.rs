//! SAM 2.1 Hiera-Tiny on ONNX Runtime: the WebGPU execution provider when the machine has a
//! usable GPU, the CPU otherwise.

use std::path::Path;

use ort::ep;
use ort::session::Session;
use ort::value::Tensor;

use crate::{Candidate, INPUT_SIDE, Label, MASK_SIDE, Point, SegmentError, catalog};

/// ImageNet mean and standard deviation, as SAM's preprocessor uses them.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// Where the model runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Gpu,
    Cpu,
}

impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Device::Gpu => "GPU",
            Device::Cpu => "CPU",
        }
    }
}

/// The three feature maps the image encoder makes for one frame.
pub struct Embeddings {
    maps: [(Vec<i64>, Vec<f32>); 3],
}

/// A loaded SAM 2.1 model.
pub struct Sam2 {
    encoder: Session,
    decoder: Session,
    device: Device,
}

fn rt(e: impl std::fmt::Display) -> SegmentError {
    SegmentError::Runtime(e.to_string())
}

fn init_runtime() {
    // A second call is harmless; the first one sets the process-wide environment.
    let _ = ort::init().with_name("maku-editor").with_telemetry(false).commit();
}

fn session(path: &Path, gpu: bool) -> Result<Session, SegmentError> {
    let mut b = Session::builder().map_err(rt)?;
    if gpu {
        b = b.with_execution_providers([ep::WebGPU::default().build().error_on_failure()]).map_err(rt)?;
    }
    b.commit_from_file(path).map_err(rt)
}

impl Sam2 {
    /// Load the model from `models_dir`, on the GPU when WebGPU works here and on the CPU
    /// otherwise. `allow_gpu = false` forces the CPU.
    pub fn load(models_dir: &Path, allow_gpu: bool) -> Result<Self, SegmentError> {
        if !catalog::installed(models_dir) {
            return Err(SegmentError::NotInstalled);
        }
        init_runtime();
        let dir = catalog::package_dir(models_dir);
        let (enc, dec) = (dir.join(catalog::ENCODER), dir.join(catalog::DECODER));
        if allow_gpu
            && let Ok(encoder) = session(&enc, true)
            && let Ok(decoder) = session(&dec, true)
        {
            let mut gpu = Self { encoder, decoder, device: Device::Gpu };
            // A software or faulty adapter can run the graph and still return a wrong mask, with
            // no error. Keep the GPU only when it segments a known picture right, and fast.
            if gpu.self_test() {
                return Ok(gpu);
            }
        }
        Ok(Self { encoder: session(&enc, false)?, decoder: session(&dec, false)?, device: Device::Cpu })
    }

    /// Segment a drawn disc from one click; true when the mask matches it and the run was fast
    /// enough to be a real GPU (the first run includes shader compilation).
    fn self_test(&mut self) -> bool {
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(8);
        let (w, h, cx, cy, r) = (320usize, 180usize, 200.0f32, 85.0f32, 40.0f32);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let inside = (x as f32 - cx).hypot(y as f32 - cy) < r;
                let stripe = ((x / 16) % 2) as u8 * 60;
                let px = if inside { [230, 60, 90, 255] } else { [30 + stripe, 70, 160 - stripe, 255] };
                rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&px);
            }
        }
        let t = std::time::Instant::now();
        let click = [Point { x: cx / w as f32, y: cy / h as f32, label: Label::Foreground }];
        let Ok(cands) = self.encode(w, h, &rgba).and_then(|emb| self.decode(&emb, &click)) else { return false };
        if t.elapsed() > LIMIT {
            return false;
        }
        let Some(best) = crate::prompts::pick(&cands, None, &click) else { return false };
        let (mut both, mut either) = (0u32, 0u32);
        for (i, &l) in cands[best].logits.iter().enumerate() {
            let gx = (i % MASK_SIDE) as f32 + 0.5;
            let gy = (i / MASK_SIDE) as f32 + 0.5;
            let truth = (gx * w as f32 / MASK_SIDE as f32 - cx).hypot(gy * h as f32 / MASK_SIDE as f32 - cy) < r;
            both += u32::from(l > 0.0 && truth);
            either += u32::from(l > 0.0 || truth);
        }
        either > 0 && both as f32 / either as f32 > 0.85
    }

    /// The mask for `points` (painted samples, carried box and points) on an encoded frame: SAM
    /// sees a few spread prompts, the candidate that obeys all the points best is kept, and one
    /// more pass adds the points it still gets wrong as correction clicks. `None` when SAM says the
    /// object is not in the frame.
    pub fn segment(&mut self, emb: &Embeddings, points: &[Point], previous: Option<&[f32]>) -> Result<Option<Candidate>, SegmentError> {
        let mut prompts = crate::prompts::prompt_subset(points);
        let cands = self.decode(emb, &prompts)?;
        let Some(k) = crate::prompts::pick(&cands, previous, points) else { return Ok(None) };
        let mut best = cands.into_iter().nth(k);
        let fix = best.as_ref().map(|c| crate::prompts::corrections(&c.logits, points, 4)).unwrap_or_default();
        if !fix.is_empty() {
            prompts.extend(fix);
            let again = self.decode(emb, &prompts)?;
            if let (Some(k2), Some(cur)) = (crate::prompts::pick(&again, previous, points), &best)
                && let Some(c2) = again.get(k2)
                && crate::prompts::agreement(&c2.logits, points) > crate::prompts::agreement(&cur.logits, points)
            {
                best = Some(c2.clone());
            }
        }
        Ok(best)
    }

    pub fn device(&self) -> Device {
        self.device
    }

    /// Encode one RGBA8 frame (`w`×`h`, straight alpha ignored). SAM sees the frame squeezed to a
    /// square, so prompts and masks use coordinates normalised to the frame.
    pub fn encode(&mut self, w: usize, h: usize, rgba8: &[u8]) -> Result<Embeddings, SegmentError> {
        if w == 0 || h == 0 || rgba8.len() < w * h * 4 {
            return Err(SegmentError::Runtime("empty frame".into()));
        }
        let pixels = preprocess(w, h, rgba8);
        let input = Tensor::from_array(([1usize, 3, INPUT_SIDE, INPUT_SIDE], pixels)).map_err(rt)?;
        let out = self.encoder.run(ort::inputs! { "pixel_values" => input }).map_err(rt)?;
        let grab = |name: &str| -> Result<(Vec<i64>, Vec<f32>), SegmentError> {
            let v = out.get(name).ok_or_else(|| SegmentError::Output(format!("no `{name}`")))?;
            let (shape, data) = v.try_extract_tensor::<f32>().map_err(rt)?;
            Ok((shape.iter().copied().collect(), data.to_vec()))
        };
        Ok(Embeddings { maps: [grab("image_embeddings.0")?, grab("image_embeddings.1")?, grab("image_embeddings.2")?] })
    }

    /// Decode masks for `points` on an encoded frame. Box corners ([`Label::BoxTopLeft`] and
    /// [`Label::BoxBottomRight`]) become SAM's box prompt. Returns SAM's three candidates, or none
    /// when SAM says the object is not in the frame.
    pub fn decode(&mut self, emb: &Embeddings, points: &[Point]) -> Result<Vec<Candidate>, SegmentError> {
        let side = INPUT_SIDE as f32;
        let mut coords = Vec::new();
        let mut labels = Vec::new();
        let (mut tl, mut br) = (None, None);
        for p in points {
            match p.label {
                Label::BoxTopLeft => tl = Some(*p),
                Label::BoxBottomRight => br = Some(*p),
                l => {
                    coords.extend([p.x.clamp(0.0, 1.0) * side, p.y.clamp(0.0, 1.0) * side]);
                    labels.push(l.code());
                }
            }
        }
        let boxes: Vec<f32> = match (tl, br) {
            (Some(a), Some(b)) => vec![a.x * side, a.y * side, b.x * side, b.y * side],
            _ => Vec::new(),
        };
        if labels.is_empty() && boxes.is_empty() {
            return Ok(Vec::new());
        }
        if labels.is_empty() {
            // The graph wants at least one point; a padding point (label -1) carries nothing.
            coords.extend([0.0, 0.0]);
            labels.push(-1);
        }
        let n = labels.len();
        let nb = boxes.len() / 4;
        let pts = Tensor::from_array(([1usize, 1, n, 2], coords)).map_err(rt)?;
        let lbl = Tensor::from_array(([1usize, 1, n], labels)).map_err(rt)?;
        let bx = Tensor::from_array(([1usize, nb, 4], boxes)).map_err(rt)?;
        let map = |i: usize| -> Result<Tensor<f32>, SegmentError> {
            let (shape, data) = &emb.maps[i];
            let dims: Vec<usize> = shape.iter().map(|&d| d.max(0) as usize).collect();
            Tensor::from_array((dims, data.clone())).map_err(rt)
        };
        let out = self
            .decoder
            .run(ort::inputs! {
                "input_points" => pts,
                "input_labels" => lbl,
                "input_boxes" => bx,
                "image_embeddings.0" => map(0)?,
                "image_embeddings.1" => map(1)?,
                "image_embeddings.2" => map(2)?,
            })
            .map_err(rt)?;
        let present = match out.get("object_score_logits") {
            Some(v) => v.try_extract_tensor::<f32>().map_err(rt)?.1.first().copied().unwrap_or(1.0) > 0.0,
            None => true,
        };
        if !present {
            return Ok(Vec::new());
        }
        let (mshape, masks) = out.get("pred_masks").ok_or_else(|| SegmentError::Output("no `pred_masks`".into()))?.try_extract_tensor::<f32>().map_err(rt)?;
        let (_, scores) = out.get("iou_scores").ok_or_else(|| SegmentError::Output("no `iou_scores`".into()))?.try_extract_tensor::<f32>().map_err(rt)?;
        let dims: Vec<i64> = mshape.iter().copied().collect();
        let (mh, mw) = match dims.as_slice() {
            [.., h, w] => (*h as usize, *w as usize),
            _ => return Err(SegmentError::Output(format!("pred_masks shape {dims:?}"))),
        };
        let per = mh * mw;
        if per == 0 {
            return Err(SegmentError::Output(format!("pred_masks shape {dims:?}")));
        }
        let count = (masks.len() / per).min(scores.len());
        let mut cands = Vec::with_capacity(count);
        for k in 0..count {
            let m = &masks[k * per..(k + 1) * per];
            let logits = if (mw, mh) == (MASK_SIDE, MASK_SIDE) { m.to_vec() } else { resample(m, mw, mh, MASK_SIDE, MASK_SIDE) };
            cands.push(Candidate { logits, score: scores[k] });
        }
        Ok(cands)
    }
}

/// RGBA8 → normalised CHW planes at [`INPUT_SIDE`]², bilinear.
fn preprocess(w: usize, h: usize, rgba8: &[u8]) -> Vec<f32> {
    let n = INPUT_SIDE;
    let mut out = vec![0.0f32; 3 * n * n];
    let sx = w as f32 / n as f32;
    let sy = h as f32 / n as f32;
    let px = |x: usize, y: usize, c: usize| rgba8[(y * w + x) * 4 + c] as f32;
    for y in 0..n {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (h - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(h - 1);
        for x in 0..n {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (w - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(w - 1);
            for c in 0..3 {
                let top = px(x0, y0, c) * (1.0 - tx) + px(x1, y0, c) * tx;
                let bot = px(x0, y1, c) * (1.0 - tx) + px(x1, y1, c) * tx;
                let v = (top * (1.0 - ty) + bot * ty) / 255.0;
                out[c * n * n + y * n + x] = (v - MEAN[c]) / STD[c];
            }
        }
    }
    out
}

/// Bilinear resample of a single-channel grid.
pub fn resample(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dw * dh];
    if sw == 0 || sh == 0 || src.len() < sw * sh {
        return out;
    }
    let sx = sw as f32 / dw as f32;
    let sy = sh as f32 / dh as f32;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let top = src[y0 * sw + x0] * (1.0 - tx) + src[y0 * sw + x1] * tx;
            let bot = src[y1 * sw + x0] * (1.0 - tx) + src[y1 * sw + x1] * tx;
            out[y * dw + x] = top * (1.0 - ty) + bot * ty;
        }
    }
    out
}
