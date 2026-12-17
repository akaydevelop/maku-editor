//! Mod: silky frosted-glass backdrop behind modal popups (Effects Palette, dialogs).
//!
//! Captures the window once on open via `ViewportCommand::Screenshot`, runs an O(1)-per-pixel
//! 3-pass separable Gaussian-approximating blur on a background worker thread (~2 ms at 1/3 res,
//! zero blocky squares, zero UI-thread stall), and smoothly crossfades the blurred glass over a
//! soft dark scrim so opening a modal never flashes or snaps into place.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Color32, ColorImage, Context, Painter, Rect, TextureHandle, TextureOptions, ViewportCommand, pos2};

/// Shrink factor before blurring (`1920x1080` -> `640x360`, fine enough to prevent visible squares).
const SHRINK: usize = 3;
/// Sliding-window box-blur radius in shrunken pixels; 3 passes approximate a smooth ~18px Gaussian on 1080p.
const RADIUS: usize = 6;
const PASSES: usize = 3;
/// Crossfade duration (seconds) when the blurred glass texture arrives, preventing any hard pop.
const BLUR_FADE_SECS: f64 = 0.14;

type Inbox = Arc<Mutex<Option<ColorImage>>>;

#[derive(Clone, Default)]
struct State {
    /// The frame this backdrop was last painted; a gap means the popup closed in between.
    last_frame: u64,
    inbox: Option<Inbox>,
    texture: Option<TextureHandle>,
    /// `ctx.input(|i| i.time)` when `texture` first became ready, for smooth crossfade-in.
    ready_at: Option<f64>,
    /// The viewport size the still was taken at; a resize takes a new one.
    size: [u32; 2],
    /// `ctx.input(|i| i.time)` when the still was asked for.
    asked_at: f64,
}

/// The longest a popup waits for its blurred still before it shows anyway.
const HOLD_SECS: f64 = 0.25;

fn state_id() -> egui::Id {
    egui::Id::unique("modal-backdrop-blur")
}

/// Request a clean screenshot when a modal opens and return `(blurred_tex, blur_fade, asked_now)`.
fn blurred(ctx: &Context) -> (Option<TextureHandle>, f32, bool) {
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|i| i.time);
    let screen = ctx.viewport_rect();
    let size = [screen.width().round() as u32, screen.height().round() as u32];
    let mut st: State = ctx.data(|d| d.get_temp(state_id())).unwrap_or_default();
    let reopened = st.last_frame + 1 < frame || st.size != size;
    st.last_frame = frame;
    let mut asked_now = false;
    if reopened {
        let inbox: Inbox = Arc::default();
        let sink = inbox.clone();
        let waker = ctx.clone();
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image: Arc<ColorImage>| {
            let sink = sink.clone();
            let waker = waker.clone();
            // Blur off the UI thread so the main frame loop never drops a frame.
            let _ = std::thread::Builder::new().name("maku-backdrop-blur".into()).spawn(move || {
                let blurred_img = blur(&image);
                *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(blurred_img);
                waker.request_repaint();
            });
        })));
        st = State { last_frame: frame, inbox: Some(inbox), texture: None, ready_at: None, size, asked_at: now };
        asked_now = true;
    } else if st.texture.is_none() {
        let arrived = st.inbox.as_ref().and_then(|inbox| inbox.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(blurred_img) = arrived {
            st.texture = Some(ctx.load_texture("modal-backdrop-blur", blurred_img, TextureOptions::LINEAR));
            st.ready_at = Some(now);
            st.inbox = None;
        }
    }
    let blur_fade = match st.ready_at {
        Some(t0) => {
            let t = ((now - t0) / BLUR_FADE_SECS).clamp(0.0, 1.0) as f32;
            if t < 1.0 {
                ctx.request_repaint();
            }
            t * t * (3.0 - 2.0 * t)
        }
        None => 0.0,
    };
    let tex = st.texture.clone();
    ctx.data_mut(|d| d.insert_temp(state_id(), st));
    (tex, blur_fade, asked_now)
}

/// Whether a popup that paints this backdrop may show this pass: once its blurred still has arrived, or after
/// [`HOLD_SECS`]. A popup that waits for it keeps itself out of the captured still and starts its fade after the
/// capture's readback hitch, so the fade runs smoothly. Call it every pass the popup is open, before painting it.
pub fn ready(ctx: &Context) -> bool {
    let (tex, _, _) = blurred(ctx);
    if tex.is_some() {
        return true;
    }
    let now = ctx.input(|i| i.time);
    let asked_at = ctx.data(|d| d.get_temp::<State>(state_id())).map_or(now, |st| st.asked_at);
    ctx.request_repaint();
    now - asked_at >= HOLD_SECS
}

/// Paint the frosted-glass backdrop over `screen`, faded smoothly by `alpha_mul` (`0..1`).
/// Returns `false` on the single capture frame so the workspace stays clean in the still.
pub fn paint(painter: &Painter, screen: Rect, alpha_mul: f32) -> bool {
    let k = alpha_mul.clamp(0.0, 1.0);
    let ctx = painter.ctx();
    let (tex, blur_k, asked_now) = blurred(ctx);
    if asked_now {
        ctx.request_repaint();
        return false;
    }
    if k <= 0.001 {
        return true;
    }
    // Base dim fades in immediately; once the background blur arrives, it crossfades smoothly on top
    // so there is zero sudden pop or blink.
    let base_dim = (150.0 * k * (1.0 - 0.85 * blur_k)).round() as u8;
    if base_dim > 0 {
        painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(11, 9, 14, base_dim));
    }
    if let Some(t) = tex {
        let bk = k * blur_k;
        if bk > 0.001 {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(t.id(), ctx.viewport_rect(), uv, Color32::from_white_alpha((255.0 * bk).round() as u8));
            painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(11, 9, 14, (118.0 * bk).round() as u8));
        }
    }
    true
}

/// Shrink `image` by [`SHRINK`] (area-averaged) and run an O(1)-per-pixel 3-pass separable blur.
pub fn blur(image: &ColorImage) -> ColorImage {
    let [w, h] = image.size;
    if w == 0 || h == 0 {
        return ColorImage::new([1, 1], vec![Color32::BLACK]);
    }
    let (sw, sh) = (w.div_ceil(SHRINK).max(1), h.div_ceil(SHRINK).max(1));
    let mut px = vec![[0.0f32; 3]; sw * sh];
    let mut count = vec![0.0f32; sw * sh];
    for y in 0..h {
        let dy = (y / SHRINK) * sw;
        let row = &image.pixels[y * w..(y + 1) * w];
        for (x, c) in row.iter().enumerate() {
            let j = dy + x / SHRINK;
            px[j][0] += c.r() as f32;
            px[j][1] += c.g() as f32;
            px[j][2] += c.b() as f32;
            count[j] += 1.0;
        }
    }
    for (p, &n) in px.iter_mut().zip(&count) {
        let inv = 1.0 / n.max(1.0);
        p[0] *= inv;
        p[1] *= inv;
        p[2] *= inv;
    }
    let mut tmp = vec![[0.0f32; 3]; sw * sh];
    for _ in 0..PASSES {
        box_pass_h(&px, &mut tmp, sw, sh, RADIUS);
        box_pass_v(&tmp, &mut px, sw, sh, RADIUS);
    }
    ColorImage::new(
        [sw, sh],
        px.iter().map(|p| Color32::from_rgb(p[0].clamp(0.0, 255.0) as u8, p[1].clamp(0.0, 255.0) as u8, p[2].clamp(0.0, 255.0) as u8)).collect(),
    )
}

/// O(W*H) horizontal sliding-window box blur with clamped borders.
fn box_pass_h(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let last = w - 1;
    for y in 0..h {
        let row = y * w;
        let first = src[row];
        let mut acc = [first[0] * (r + 1) as f32, first[1] * (r + 1) as f32, first[2] * (r + 1) as f32];
        for k in 1..=r {
            let p = src[row + k.min(last)];
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
        }
        for x in 0..w {
            dst[row + x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
            let sub = src[row + x.saturating_sub(r)];
            let add = src[row + (x + r + 1).min(last)];
            acc[0] += add[0] - sub[0];
            acc[1] += add[1] - sub[1];
            acc[2] += add[2] - sub[2];
        }
    }
}

/// O(W*H) vertical sliding-window box blur with clamped borders.
fn box_pass_v(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let last = h - 1;
    for x in 0..w {
        let first = src[x];
        let mut acc = [first[0] * (r + 1) as f32, first[1] * (r + 1) as f32, first[2] * (r + 1) as f32];
        for k in 1..=r {
            let p = src[k.min(last) * w + x];
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
        }
        for y in 0..h {
            dst[y * w + x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
            let sub = src[y.saturating_sub(r) * w + x];
            let add = src[(y + r + 1).min(last) * w + x];
            acc[0] += add[0] - sub[0];
            acc[1] += add[1] - sub[1];
            acc[2] += add[2] - sub[2];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_shrinks_and_smoothly_softens_hard_edge() {
        let (w, h) = (180usize, 90usize);
        let pixels = (0..w * h).map(|i| if i % w < w / 2 { Color32::BLACK } else { Color32::WHITE }).collect();
        let out = blur(&ColorImage::new([w, h], pixels));
        assert_eq!(out.size, [w.div_ceil(SHRINK), h.div_ceil(SHRINK)]);
        let mid_y = out.size[1] / 2;
        let left = out.pixels[mid_y * out.size[0]].r();
        let mid = out.pixels[mid_y * out.size[0] + out.size[0] / 2].r();
        let right = out.pixels[mid_y * out.size[0] + out.size[0] - 1].r();
        assert!(left < 10 && right > 245, "edges should stay clean: left={left} right={right}");
        assert!((80..=180).contains(&mid), "center transition should be smooth: mid={mid}");
    }
}
