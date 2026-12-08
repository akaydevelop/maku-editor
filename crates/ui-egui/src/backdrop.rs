//! Mod: the frosted backdrop behind modal popups (Effects Palette, dialogs): a blurred still of
//! the window as it was when the popup opened, dimmed so the popup stands out.
//!
//! egui cannot blur what is already drawn, so the first frame a popup is open asks the viewport
//! for a screenshot; the still is shrunk and box-blurred on the CPU (a few milliseconds) and drawn
//! as one texture behind the popup until it closes. Until the still arrives, and where
//! screenshots are unavailable, a plain dim stands in.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Color32, ColorImage, Context, Painter, Rect, TextureHandle, TextureOptions, ViewportCommand, pos2};

/// The still is shrunk by this factor before blurring.
const SHRINK: usize = 6;
/// Box-blur radius, in shrunken pixels, and passes (three passes approximate a Gaussian).
const RADIUS: usize = 3;
const PASSES: usize = 3;

type Inbox = Arc<Mutex<Option<Arc<ColorImage>>>>;

#[derive(Clone, Default)]
struct State {
    /// The frame this backdrop was last painted; a gap means the popup closed in between.
    last_frame: u64,
    inbox: Option<Inbox>,
    texture: Option<TextureHandle>,
    /// The viewport size the still was taken at; a resize takes a new one.
    size: [u32; 2],
}

fn state_id() -> egui::Id {
    egui::Id::unique("modal-backdrop-blur")
}

/// The blurred still for this frame, asking for one when the popup has just opened. `None`
/// while it is on its way, and on the frame it is asked for (so the plain dim does not end up
/// in the still).
fn blurred(ctx: &Context) -> (Option<TextureHandle>, bool) {
    let frame = ctx.cumulative_frame_nr();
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
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(image);
            waker.request_repaint();
        })));
        st = State { last_frame: frame, inbox: Some(inbox), texture: None, size };
        asked_now = true;
    } else if st.texture.is_none() {
        let arrived = st.inbox.as_ref().and_then(|inbox| inbox.lock().unwrap_or_else(PoisonError::into_inner).take());
        if let Some(image) = arrived {
            st.texture = Some(ctx.load_texture("modal-backdrop-blur", blur(&image), TextureOptions::LINEAR));
            st.inbox = None;
        }
    }
    let tex = st.texture.clone();
    ctx.data_mut(|d| d.insert_temp(state_id(), st));
    (tex, asked_now)
}

/// Paint the backdrop over `screen`, faded by `alpha_mul` (`0..1`). False on the one frame
/// that is being captured, when nothing should be drawn over it.
pub fn paint(painter: &Painter, screen: Rect, alpha_mul: f32) -> bool {
    let k = alpha_mul.clamp(0.0, 1.0);
    let ctx = painter.ctx();
    let (tex, asked_now) = blurred(ctx);
    if asked_now {
        // This frame becomes the still: keep it clean of the dim.
        ctx.request_repaint();
        return false;
    }
    match tex {
        Some(t) => {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let tint = Color32::from_white_alpha((255.0 * k) as u8);
            painter.image(t.id(), ctx.viewport_rect(), uv, tint);
            painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(10, 11, 16, (110.0 * k) as u8));
        }
        None => {
            painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(10, 11, 16, (158.0 * k) as u8));
        }
    }
    true
}

/// Shrink `image` by [`SHRINK`] (averaging) and box-blur it.
pub fn blur(image: &ColorImage) -> ColorImage {
    let [w, h] = image.size;
    let (sw, sh) = (w.div_ceil(SHRINK).max(1), h.div_ceil(SHRINK).max(1));
    let mut px = vec![[0.0f32; 3]; sw * sh];
    let mut count = vec![0.0f32; sw * sh];
    for (i, c) in image.pixels.iter().enumerate().take(w * h) {
        let j = (i / w / SHRINK) * sw + (i % w) / SHRINK;
        if let (Some(p), Some(n)) = (px.get_mut(j), count.get_mut(j)) {
            p[0] += c.r() as f32;
            p[1] += c.g() as f32;
            p[2] += c.b() as f32;
            *n += 1.0;
        }
    }
    for (p, n) in px.iter_mut().zip(&count) {
        let n = n.max(1.0);
        p.iter_mut().for_each(|v| *v /= n);
    }
    for _ in 0..PASSES {
        px = box_pass(&px, sw, sh, true);
        px = box_pass(&px, sw, sh, false);
    }
    ColorImage::new([sw, sh], px.iter().map(|p| Color32::from_rgb(p[0] as u8, p[1] as u8, p[2] as u8)).collect())
}

/// One horizontal or vertical box-blur pass, clamping at the edges.
fn box_pass(src: &[[f32; 3]], w: usize, h: usize, horizontal: bool) -> Vec<[f32; 3]> {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let mut out = vec![[0.0f32; 3]; w * h];
    let span = (2 * RADIUS + 1) as f32;
    for line in 0..lines {
        for i in 0..len {
            let mut s = [0.0f32; 3];
            for k in 0..=2 * RADIUS {
                let j = (i + k).saturating_sub(RADIUS).min(len - 1);
                let p = src[at(line, j)];
                s[0] += p[0];
                s[1] += p[1];
                s[2] += p[2];
            }
            out[at(line, i)] = [s[0] / span, s[1] / span, s[2] / span];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_shrinks_and_softens_a_hard_edge() {
        let (w, h) = (120usize, 60usize);
        let pixels = (0..w * h).map(|i| if i % w < w / 2 { Color32::BLACK } else { Color32::WHITE }).collect();
        let out = blur(&ColorImage::new([w, h], pixels));
        assert!(out.size[0] < w && out.size[1] < h);
        let row: Vec<u8> = (0..out.size[0]).map(|x| out.pixels[out.size[0] + x].r()).collect();
        let mid = row.len() / 2;
        assert!(row[mid] > 20 && row[mid] < 235, "the edge is soft, not a step: {row:?}");
        assert!(row[0] < row[mid] && row[mid] < row[row.len() - 1]);
    }
}
