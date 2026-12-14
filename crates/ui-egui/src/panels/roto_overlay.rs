//! Mod: Assisted Roto-Matte UI — the tracking transport in Effect Controls, and on the Program monitor the brush
//! overlay with its floating Roto bar (Keep, Remove and Edge brushes, brush size, Clear frame, To mask).

use std::sync::atomic::Ordering;

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_geom::Vec2;
use filmcraft_project::{ClipId, EffectInstance, ParamValue};
use filmcraft_render::roto::{RotoBrushKind, parse_strokes, strokes_json};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::Icon;
use crate::theme::Tokens;

const ROW_H: f32 = 24.0;

/// Keep paints in the accent, Remove in blue, Edge in amber: the bar's brushes and their strokes alike.
fn brush_color(kind: RotoBrushKind) -> Color32 {
    match kind {
        RotoBrushKind::Fg => Color32::from_rgb(0xEC, 0x7F, 0x94),
        RotoBrushKind::Bg => Color32::from_rgb(0x4D, 0xA3, 0xFF),
        RotoBrushKind::Refine => Color32::from_rgb(0xF2, 0xB8, 0x4B),
    }
}

fn draw_pill(ui: &mut egui::Ui, id: egui::Id, rect: Rect, label: &str, tip: &str, active_col: Option<Color32>, t: &Tokens) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click()).on_hover_text(tip);
    let bg = if let Some(c) = active_col {
        if resp.hovered() { c } else { c.gamma_multiply(0.85) }
    } else if resp.hovered() {
        t.hover
    } else {
        t.field_bg
    };
    let border = active_col.unwrap_or(t.field_border);
    let fg = if active_col.is_some() { Color32::WHITE } else { t.text };
    ui.painter().rect_filled(rect, 3.0, bg);
    ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    ui.painter().with_clip_rect(rect.shrink(2.0)).text(rect.center(), Align2::CENTER_CENTER, label, Tokens::ui(11.0), fg);
    resp
}

/// The rows at the top of a `roto_matte` effect in Effect Controls: the tracking transport (the Planar Tracker's), the
/// strokes on this frame, and the model. The brushes are on the Program monitor's Roto bar.
#[allow(clippy::too_many_arguments)]
pub(crate) fn effect_controls_rows(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    body: Rect,
    lane: &crate::panels::effect_controls::Lane,
    clip: ClipId,
    idx: usize,
    e: &EffectInstance,
    actions: &mut Vec<(String, Value)>,
) {
    let t = app.tokens;
    let anim_on = app.session.prefs.appearance.animations;
    let (btn_w, btn_h, btn_gap) = crate::panels::planar_overlay::TRANSPORT_BTN;

    // Row 1: Track | [<<] [<1] [1>] [>>], or the progress and Stop while it tracks.
    let (r1, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r1, &lane.vis, &t);
    let lx = r1.min.x + 40.0;
    let vx = r1.min.x + (r1.width() * 0.5).max(150.0);
    crate::panels::effect_controls::row_label(ui, pos2(lx, r1.center().y), tl!("Track"), vx - 6.0 - lx, Tokens::ui(12.0), t.text);
    let active_job = app.session.roto_jobs.iter().find(|j| j.clip == clip && j.effect == idx).map(|pj| pj.job);
    if let Some(job_id) = active_job {
        let (done, total) = app
            .session
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed)))
            .unwrap_or((0, 0));
        let right = (r1.max.x - 10.0).max(vx + 72.0);
        let stop_r = Rect::from_min_size(pos2(right - 50.0, r1.center().y - btn_h * 0.5), vec2(50.0, btn_h));
        let msg_r = Rect::from_min_max(pos2(vx, r1.min.y), pos2((stop_r.left() - 6.0).max(vx), r1.max.y));
        let msg = tlf!("Tracking {done}/{total}…", done = done, total = total);
        ui.painter().with_clip_rect(msg_r).text(msg_r.left_center(), Align2::LEFT_CENTER, &msg, Tokens::ui(11.0), t.accent);
        let stop = tl!("Stop");
        if draw_pill(ui, egui::Id::unique(("roto-stop", clip.0, idx)), stop_r, stop, stop, Some(t.accent), &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": job_id})));
        }
        ui.ctx().request_repaint();
    } else {
        let sam = model_status(ui.ctx()).get("engine").and_then(Value::as_str) == Some("sam2");
        let (back, fwd) = if sam {
            (tl!("Track the object backward with SAM 2.1"), tl!("Track the object forward with SAM 2.1"))
        } else {
            (tl!("Propagate the matte backward with optical flow"), tl!("Propagate the matte forward with optical flow"))
        };
        let buttons = [
            (Icon::TrackMaskBack, back, "backward", None),
            (Icon::TrackMaskBackFrame, tl!("Track 1 frame backward"), "backward", Some(1u64)),
            (Icon::TrackMaskFwdFrame, tl!("Track 1 frame forward"), "forward", Some(1u64)),
            (Icon::TrackMaskFwd, fwd, "forward", None),
        ];
        let mut bx = vx;
        for (i, (icon, tip, dir, frames)) in buttons.into_iter().enumerate() {
            let br = Rect::from_min_size(pos2(bx, r1.center().y - btn_h * 0.5), vec2(btn_w, btn_h));
            let id = egui::Id::unique(("roto-trk", clip.0, idx, i));
            if crate::panels::planar_overlay::transport_button(ui, id, br, icon, tip, i == 3, anim_on, &t).clicked() {
                let mut payload = json!({"clip": clip.0, "effect": idx, "direction": dir});
                if let Some(n) = frames {
                    payload["frames"] = json!(n);
                }
                actions.push(("roto.propagate".into(), payload));
            }
            bx += btn_w + btn_gap;
        }
    }

    // Row 2: the strokes on this frame, or how to start.
    let (r2, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r2, &lane.vis, &t);
    let total: usize = parse_strokes(strokes_json(e)).iter().map(|k| k.strokes.len()).sum();
    let (text, color) = if total == 0 {
        (tl!("Paint Keep strokes on the Program monitor to start").to_string(), t.text_dim)
    } else {
        (tlf!("{count} strokes", count = total), t.text_dim)
    };
    let text_r = Rect::from_min_max(pos2(lx, r2.min.y), pos2(r2.max.x - 10.0, r2.max.y));
    ui.painter().with_clip_rect(text_r).text(text_r.left_center(), Align2::LEFT_CENTER, &text, Tokens::ui(11.0), color);

    model_row(app, ui, body, lane, actions);
}

/// `roto.modelStatus`, refreshed at most once a second (it checks files on disk).
fn model_status(ctx: &egui::Context) -> Value {
    let id = egui::Id::unique("roto-model-status");
    let now = ctx.input(|i| i.time);
    if let Some((at, v)) = ctx.data(|d| d.get_temp::<(f64, Value)>(id))
        && now - at < 1.0
    {
        return v;
    }
    let v = filmcraft_engine::sam_roto::status_json();
    ctx.data_mut(|d| d.insert_temp(id, (now, v.clone())));
    v
}

/// Row 3: which model segments (SAM 2.1 or the classic colour matte) and its download.
fn model_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, body: Rect, lane: &crate::panels::effect_controls::Lane, actions: &mut Vec<(String, Value)>) {
    let t = app.tokens;
    let st = model_status(ui.ctx());
    let (r3, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r3, &lane.vis, &t);
    let left = pos2(r3.min.x + 40.0, r3.center().y);
    let right = (r3.max.x - 26.0).max(r3.min.x + 80.0);
    // text up to `until` (the left of any button on the row), cut off there
    let text_until = |ui: &mut egui::Ui, s: &str, col: Color32, until: f32| {
        let clip = Rect::from_min_max(pos2(left.x, r3.min.y), pos2(until.max(left.x), r3.max.y));
        ui.painter().with_clip_rect(clip).text(left, Align2::LEFT_CENTER, s, Tokens::ui(11.0), col);
    };
    let text = |ui: &mut egui::Ui, s: &str, col: Color32| text_until(ui, s, col, right);
    let downloading = app.session.jobs.iter().find(|j| j.label.starts_with("Downloading SAM") && !j.progress.finished.load(Ordering::Relaxed));
    if let Some(j) = downloading {
        let (done, total) = (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed).max(1));
        let pct = (done as f64 / total as f64 * 100.0).round() as u32;
        text_until(ui, &tlf!("Downloading SAM 2.1… {pct}%", pct = pct), t.accent, right - 64.0);
        let stop = tl!("Stop");
        let br = Rect::from_min_size(pos2(right - 58.0, r3.min.y + 3.0), vec2(58.0, ROW_H - 6.0));
        if draw_pill(ui, egui::Id::unique("roto-model-stop"), br, stop, stop, None, &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": j.id})));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        return;
    }
    let available = st.get("available").and_then(Value::as_bool).unwrap_or(false);
    let installed = st.get("installed").and_then(Value::as_bool).unwrap_or(false);
    let error = st.get("error").and_then(Value::as_str);
    if !available {
        text(ui, tl!("Model: classic colour matte (this build has no SAM 2.1)"), t.text_dim);
        return;
    }
    if let Some(e) = error {
        ui.interact(r3, egui::Id::unique("roto-model-error"), Sense::hover()).on_hover_text(e);
        text(ui, tl!("Model: classic colour matte (SAM 2.1 failed to start; hover for why)"), t.text_dim);
        return;
    }
    if installed {
        let label = match st.get("device").and_then(Value::as_str) {
            Some("GPU") => tl!("Model: SAM 2.1 on the GPU"),
            Some(_) => tl!("Model: SAM 2.1 on the CPU"),
            None => tl!("Model: SAM 2.1 (starts on first use)"),
        };
        text(ui, label, t.text);
        return;
    }
    let mb = st.get("missingBytes").and_then(Value::as_u64).unwrap_or(0).div_ceil(1_000_000);
    let confirm_id = egui::Id::unique("roto-model-confirm");
    let confirming = ui.ctx().data(|d| d.get_temp::<bool>(confirm_id)).unwrap_or(false);
    let pill_w = |s: &str| (Tokens::ui(11.0).size * 0.6 * s.chars().count() as f32 + 18.0).max(58.0);
    if confirming {
        // The download needs a yes that names its size, source and licence.
        let (yes, no) = (tl!("Download"), tl!("Cancel"));
        let no_r = Rect::from_min_size(pos2(right - pill_w(no), r3.min.y + 3.0), vec2(pill_w(no), ROW_H - 6.0));
        let yes_r = Rect::from_min_size(pos2(no_r.min.x - pill_w(yes) - 4.0, r3.min.y + 3.0), vec2(pill_w(yes), ROW_H - 6.0));
        let ask = tlf!("Download {mb} MB from huggingface.co (Apache-2.0)?", mb = mb);
        text_until(ui, &ask, t.text, yes_r.min.x - 6.0);
        ui.interact(Rect::from_min_max(pos2(left.x, r3.min.y), pos2(yes_r.min.x - 6.0, r3.max.y)), egui::Id::unique("roto-model-ask"), Sense::hover())
            .on_hover_text(&ask);
        let src = st.get("source").and_then(Value::as_str).unwrap_or_default();
        if draw_pill(ui, egui::Id::unique("roto-model-yes"), yes_r, yes, src, Some(t.accent), &t).clicked() {
            actions.push(("roto.downloadModel".into(), json!({})));
            ui.ctx().data_mut(|d| d.insert_temp(confirm_id, false));
        }
        if draw_pill(ui, egui::Id::unique("roto-model-no"), no_r, no, no, None, &t).clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(confirm_id, false));
        }
        return;
    }
    let lbl = tlf!("Get SAM 2.1 ({mb} MB)", mb = mb);
    let w = pill_w(&lbl).max(96.0);
    let br = Rect::from_min_size(pos2(right - w, r3.min.y + 3.0), vec2(w, ROW_H - 6.0));
    text_until(ui, tl!("Model: classic colour matte"), t.text_dim, br.min.x - 6.0);
    let tip = tl!("Download Meta's SAM 2.1 segmentation model (Apache-2.0) once; Roto Matte then finds objects from a few strokes");
    if draw_pill(ui, egui::Id::unique("roto-model-get"), br, &lbl, tip, Some(t.accent), &t).clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(confirm_id, true));
    }
}

#[derive(Clone, Default)]
struct RotoBrushDraft {
    kind: Option<RotoBrushKind>,
    pts: Vec<[f32; 2]>,
}

/// Interactive brush overlay on the Program Monitor when `roto_matte` is selected.
pub fn monitor_overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, pic: Rect, frame: (u32, u32)) {
    if app.ui.tool == crate::state::Tool::Hand {
        return;
    }
    let Some(sel) = app.session.state.selected_effect.as_ref().filter(|e| e.effect == "roto_matte") else {
        return;
    };
    let clip = sel.clip;
    if !app.session.state.selection.contains(&clip) {
        return;
    }
    let Some(seq) = app.session.active_sequence() else { return };
    let ph = app.session.playhead();
    let Some((_, it)) = seq.find_item(clip) else { return };
    if ph < it.start || ph >= it.end() {
        return;
    }
    let it = it.clone();
    let Some(ei) = sel.index(&it.effects) else { return };
    let Some(eff) = it.effects.get(ei) else { return };

    let mt = it.effect_time_at(ph);
    let size = filmcraft_render::source_size(&app.session.project, it.item).unwrap_or(frame);
    let Some(to_screen) = crate::panels::masks::clip_to_screen(app, &it, mt, pic, frame) else { return };
    let Some(to_clip) = to_screen.inverse() else { return };

    let base_mode = match eff.param("brush_mode").map(|p| &p.value) {
        Some(ParamValue::Choice(c)) => *c,
        _ => 0,
    };
    let alt_held = ui.input(|i| i.modifiers.alt);
    let active_kind = match base_mode {
        0 => {
            if alt_held {
                RotoBrushKind::Bg
            } else {
                RotoBrushKind::Fg
            }
        }
        1 => {
            if alt_held {
                RotoBrushKind::Fg
            } else {
                RotoBrushKind::Bg
            }
        }
        _ => RotoBrushKind::Refine,
    };
    let radius_px = eff.param("brush_radius").and_then(|p| p.value.as_f64()).unwrap_or(18.0).clamp(2.0, 200.0);
    let screen_scale = (to_screen.a.hypot(to_screen.b) as f32).max(0.05);
    let screen_radius = (radius_px as f32 * screen_scale).clamp(3.0, 200.0);

    let (cw, ch) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let norm_to_screen = |pt: [f32; 2]| -> Pos2 {
        let q = to_screen.apply(Vec2::new(pt[0] as f64 * cw, pt[1] as f64 * ch));
        pos2(q.x as f32, q.y as f32)
    };
    let screen_to_norm = |p: Pos2| -> [f32; 2] {
        let c = to_clip.apply(Vec2::new(p.x as f64, p.y as f64));
        [(c.x / cw).clamp(0.0, 1.0) as f32, (c.y / ch).clamp(0.0, 1.0) as f32]
    };

    // Draw clean, sleek guide strokes with smooth round caps (no mitered bowties or heavy
    // overlapping blobs hiding the cutout edge underneath).
    let paint_round_stroke = |painter: &egui::Painter, pts: &[Pos2], width: f32, col: Color32| {
        if pts.is_empty() {
            return;
        }
        let stroke_w = width.clamp(2.5, 5.0);
        let rad = stroke_w * 0.5;
        if pts.len() == 1 {
            painter.circle_filled(pts[0], rad.max(2.5), col);
            return;
        }
        for seg in pts.windows(2) {
            painter.line_segment([seg[0], seg[1]], Stroke::new(stroke_w, col));
            painter.circle_filled(seg[0], rad, col);
        }
        if let Some(&last) = pts.last() {
            painter.circle_filled(last, rad, col);
        }
    };
    let painter = ui.painter().with_clip_rect(pic);
    let keys = parse_strokes(strokes_json(eff));
    let rate = app.session.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let half_frame = (rate.frame_duration().0 / 2).max(1);
    if let Some(bucket) = keys.iter().find(|k| (k.time - mt.0).abs() <= half_frame) {
        for st in &bucket.strokes {
            let col = brush_color(st.kind).gamma_multiply(0.82);
            let sw = (st.radius * size.0 as f32 * screen_scale * 2.0).clamp(2.5, 48.0);
            let pts: Vec<Pos2> = st.pts.iter().map(|&p| norm_to_screen(p)).collect();
            paint_round_stroke(&painter, &pts, sw, col);
        }
    }

    // Interact over the picture area to capture brush drags; the Roto bar, added after it, sits on top.
    let resp = ui.interact(pic, egui::Id::unique(("roto-brush-pad", clip.0, ei)), Sense::drag());
    let bar = roto_bar(app, ui, pic, clip, ei, base_mode, radius_px);
    let over_bar = ui.ctx().pointer_hover_pos().is_some_and(|p| bar.contains(p));

    // [ / ] bracket keys adjust brush radius while hovering the Program Monitor
    if resp.hovered() {
        let (dec, inc) = ui.input(|i| (i.key_pressed(egui::Key::OpenBracket), i.key_pressed(egui::Key::CloseBracket)));
        if dec || inc {
            let next_r = if inc { (radius_px * 1.2).min(200.0) } else { (radius_px / 1.2).max(2.0) }.round();
            let _ = app.session.execute("effects.setParam", json!({"clip": clip.0, "effect": ei, "param": "brush_radius", "value": next_r}));
        }
    }

    let draft_id = egui::Id::unique(("roto-brush-draft", clip.0, ei));
    let mut draft: RotoBrushDraft = ui.ctx().data_mut(|d| d.get_temp(draft_id).unwrap_or_default());

    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(pos) = resp.interact_pointer_pos()
    {
        draft.kind = Some(active_kind);
        draft.pts.clear();
        draft.pts.push(screen_to_norm(pos));
    } else if resp.dragged_by(egui::PointerButton::Primary)
        && draft.kind.is_some()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let np = screen_to_norm(pos);
        let add = draft.pts.last().is_none_or(|&last| {
            let dx = (last[0] - np[0]) * size.0 as f32;
            let dy = (last[1] - np[1]) * size.1 as f32;
            dx * dx + dy * dy >= 9.0
        });
        if add {
            draft.pts.push(np);
        }
    }

    // Draw live stroke while dragging (smooth round caps)
    if let Some(kind) = draft.kind
        && !draft.pts.is_empty()
    {
        let col = brush_color(kind).gamma_multiply(0.45);
        let pts: Vec<Pos2> = draft.pts.iter().map(|&p| norm_to_screen(p)).collect();
        paint_round_stroke(&painter, &pts, screen_radius * 2.0, col);
    }

    // Commit stroke on drag release (1 undo step)
    if resp.drag_stopped_by(egui::PointerButton::Primary)
        && let Some(kind) = draft.kind.take()
    {
        if !draft.pts.is_empty() {
            let kind_str = match kind {
                RotoBrushKind::Fg => "fg",
                RotoBrushKind::Bg => "bg",
                RotoBrushKind::Refine => "refine",
            };
            let radius_norm = (radius_px / cw).clamp(0.002, 0.25);
            let pts_json: Vec<[f32; 2]> = std::mem::take(&mut draft.pts);
            let _ = app.session.execute("roto.addStroke", json!({"clip": clip.0, "effect": ei, "kind": kind_str, "radius": radius_norm, "points": pts_json}));
        }
    }

    ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft));

    // Live brush cursor ring
    if let Some(pos) = resp.hover_pos().filter(|_| !over_bar).or_else(|| if resp.dragged() { resp.interact_pointer_pos() } else { None }) {
        let col = brush_color(active_kind);
        painter.circle_stroke(pos, screen_radius, Stroke::new(1.5, col));
        painter.circle_stroke(pos, (screen_radius - 1.5).max(1.0), Stroke::new(1.0, Color32::BLACK));
        let glyph = match active_kind {
            RotoBrushKind::Fg => "+",
            RotoBrushKind::Bg => "−",
            RotoBrushKind::Refine => "◈",
        };
        painter.text(pos, Align2::CENTER_CENTER, glyph, Tokens::ui(11.0), col);
    }
}

/// The Roto bar's brushes: the `brush_mode` choice, its colour, the tip and the glyph.
const BRUSHES: [(u32, RotoBrushKind, &str, Glyph); 3] = [
    (0, RotoBrushKind::Fg, "Keep: paint what stays (Alt paints Remove)", Glyph::Keep),
    (1, RotoBrushKind::Bg, "Remove: paint what goes (Alt paints Keep)", Glyph::Remove),
    (2, RotoBrushKind::Refine, "Edge: paint over hair and soft edges", Glyph::Edge),
];

/// Filled glyphs drawn after Google Material Symbols' shapes (`add_circle`, `do_not_disturb_on`, `blur_on`,
/// `delete`, `pentagon`).
#[derive(Clone, Copy)]
enum Glyph {
    Keep,
    Remove,
    Edge,
    Clear,
    Mask,
}

fn paint_glyph(painter: &egui::Painter, rect: Rect, glyph: Glyph, color: Color32, cut: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    match glyph {
        Glyph::Keep | Glyph::Remove => {
            painter.circle_filled(c, r, color);
            let bar = Stroke::new(r * 0.26, cut);
            painter.line_segment([pos2(c.x - r * 0.5, c.y), pos2(c.x + r * 0.5, c.y)], bar);
            if matches!(glyph, Glyph::Keep) {
                painter.line_segment([pos2(c.x, c.y - r * 0.5), pos2(c.x, c.y + r * 0.5)], bar);
            }
        }
        Glyph::Edge => {
            painter.circle_filled(c, r * 0.42, color);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                painter.circle_filled(pos2(c.x + a.cos() * r * 0.86, c.y + a.sin() * r * 0.86), r * 0.13, color);
            }
        }
        Glyph::Clear => {
            let body = Rect::from_min_max(pos2(c.x - r * 0.58, c.y - r * 0.42), pos2(c.x + r * 0.58, c.y + r * 0.95));
            painter.rect_filled(body, egui::CornerRadius { nw: 0, ne: 0, sw: 2, se: 2 }, color);
            painter.rect_filled(Rect::from_min_max(pos2(c.x - r * 0.85, c.y - r * 0.72), pos2(c.x + r * 0.85, c.y - r * 0.54)), 1.0, color);
            painter.rect_filled(Rect::from_min_max(pos2(c.x - r * 0.3, c.y - r * 0.95), pos2(c.x + r * 0.3, c.y - r * 0.72)), 1.0, color);
        }
        Glyph::Mask => {
            let pts: Vec<Pos2> = (0..5)
                .map(|k| {
                    let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::TAU / 5.0;
                    pos2(c.x + a.cos() * r * 0.92, c.y + a.sin() * r * 0.92 + r * 0.06)
                })
                .collect();
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
    }
}

/// The floating Roto bar at the foot of the picture: the brushes (a sliding pick), the brush size (drag or scroll it,
/// or press [ and ]), Clear frame and To mask. Fades in when Roto Matte is picked. Returns its rect.
fn roto_bar(app: &mut FilmcraftApp, ui: &mut egui::Ui, pic: Rect, clip: ClipId, ei: usize, mode: u32, radius: f64) -> Rect {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let anim_on = app.session.prefs.appearance.animations;
    let id = egui::Id::unique(("roto-bar", clip.0, ei));
    // Fade in when the bar appears: a gap in the passes it was drawn in means it was away.
    let (now, frame) = (ctx.input(|i| i.time), ctx.cumulative_frame_nr());
    let (shown_at, last) = ctx.data(|d| d.get_temp::<(f64, u64)>(id)).unwrap_or((now, 0));
    let shown_at = if last + 1 < frame { now } else { shown_at };
    ctx.data_mut(|d| d.insert_temp(id, (shown_at, frame)));
    let fade = if anim_on { ((now - shown_at) / 0.16).clamp(0.0, 1.0) as f32 } else { 1.0 };
    if fade < 1.0 {
        ctx.request_repaint();
    }

    let (btn, gap, pad) = (28.0, 4.0, 4.0);
    let size_w = 58.0;
    let width = pad * 2.0 + btn * 3.0 + gap * 2.0 + 9.0 + size_w + gap + btn * 2.0 + gap;
    let height = btn + pad * 2.0;
    let center_x = pic.center().x;
    let bottom = (pic.bottom() - 12.0).min(ui.clip_rect().bottom() - 8.0);
    let rise = (1.0 - fade) * 6.0;
    let bar = Rect::from_center_size(pos2(center_x, bottom - height * 0.5 + rise), vec2(width, height));
    let painter = ui.painter().clone().with_clip_rect(ui.clip_rect());
    let alpha = |c: Color32| c.gamma_multiply(fade);

    // The bar takes the presses on its own face, so a stroke never starts under it.
    ui.interact(bar, id.with("face"), Sense::click_and_drag());
    painter.add(egui::epaint::RectShape::filled(bar, 8.0, alpha(t.control_surface.gamma_multiply(0.96))).with_blur_width(0.0));
    painter.add(egui::Shape::Rect(egui::epaint::RectShape::stroke(bar, 8.0, Stroke::new(1.0, alpha(t.field_border)), egui::StrokeKind::Inside)));

    // ---- brushes: a pick that slides to the one in use
    let first = pos2(bar.left() + pad, bar.top() + pad);
    let cell = |k: usize| Rect::from_min_size(pos2(first.x + k as f32 * (btn + gap), first.y), vec2(btn, btn));
    let picked = BRUSHES.iter().position(|b| b.0 == mode).unwrap_or(0);
    let slide = if anim_on { ctx.animate_value_with_time(id.with("slide"), picked as f32, 0.14) } else { picked as f32 };
    let pick_rect = Rect::from_min_size(pos2(first.x + slide * (btn + gap), first.y), vec2(btn, btn));
    let pick_color = brush_color(BRUSHES[picked].1);
    painter.rect_filled(pick_rect, 6.0, alpha(pick_color.gamma_multiply(0.22)));
    for (k, (value, kind, tip, glyph)) in BRUSHES.into_iter().enumerate() {
        let r = cell(k);
        let resp = ui.interact(r, id.with(("brush", k)), Sense::click()).on_hover_text(crate::i18n::t(tip));
        let on = k == picked;
        if resp.hovered() && !on {
            painter.rect_filled(r, 6.0, alpha(t.hover));
        }
        let ink = if on {
            brush_color(kind)
        } else if resp.hovered() {
            t.text
        } else {
            t.icon
        };
        paint_glyph(&painter, r.shrink(7.0), glyph, alpha(ink), alpha(t.control_surface));
        if resp.clicked() && !on {
            let _ = app.session.execute("effects.setParam", json!({"clip": clip.0, "effect": ei, "param": "brush_mode", "value": value}));
        }
        app.auto.add(&format!("monitor.roto.brush.{k}"), r, crate::i18n::t(tip));
    }
    let sep_x = cell(2).right() + gap + 0.5;
    painter.line_segment([pos2(sep_x, bar.top() + 8.0), pos2(sep_x, bar.bottom() - 8.0)], Stroke::new(1.0, alpha(t.separator)));

    // ---- brush size: drag sideways or scroll; the param changes once, on release
    let size_r = Rect::from_min_size(pos2(sep_x + 4.5, first.y), vec2(size_w, btn));
    let tip = tl!("Brush size: drag sideways or scroll ([ and ] also work)");
    let resp = ui.interact(size_r, id.with("size"), Sense::click_and_drag()).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    let live_id = id.with("size-live");
    let mut live: Option<f64> = ctx.data(|d| d.get_temp(live_id));
    if resp.dragged() {
        let dx = f64::from(resp.drag_delta().x);
        live = Some((live.unwrap_or(radius) + dx * 0.5).clamp(2.0, 200.0));
    }
    let scroll = if resp.hovered() { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
    let mut commit = None;
    if scroll != 0.0 {
        commit = Some((radius * if scroll > 0.0 { 1.1 } else { 1.0 / 1.1 }).clamp(2.0, 200.0).round());
    }
    if resp.drag_stopped() {
        commit = live.take().map(f64::round);
    }
    ctx.data_mut(|d| {
        if let Some(v) = live {
            d.insert_temp(live_id, v);
        } else {
            d.remove::<f64>(live_id);
        }
    });
    if resp.hovered() || resp.dragged() {
        painter.rect_filled(size_r, 6.0, alpha(t.hover));
    }
    let shown = live.unwrap_or(radius).round();
    let dot_r = (shown as f32 / 200.0 * 7.0 + 2.5).min(8.0);
    painter.circle_filled(pos2(size_r.left() + 11.0, size_r.center().y), dot_r, alpha(t.icon));
    painter.text(pos2(size_r.left() + 22.0, size_r.center().y), Align2::LEFT_CENTER, format!("{shown:.0} px"), Tokens::ui(11.5), alpha(t.text));
    app.auto.add("monitor.roto.size", size_r, tip);
    if let Some(v) = commit.filter(|v| (*v - radius).abs() >= 0.5) {
        let _ = app.session.execute("effects.setParam", json!({"clip": clip.0, "effect": ei, "param": "brush_radius", "value": v}));
    }

    // ---- Clear frame and To mask
    let acts = [(Glyph::Clear, tl!("Clear the strokes on this frame"), "clear"), (Glyph::Mask, tl!("Turn the matte into an editable mask"), "mask")];
    for (k, (glyph, tip, tag)) in acts.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(size_r.right() + gap + k as f32 * (btn + gap), first.y), vec2(btn, btn));
        let resp = ui.interact(r, id.with(("act", k)), Sense::click()).on_hover_text(tip);
        if resp.hovered() {
            painter.rect_filled(r, 6.0, alpha(t.hover));
        }
        let ink = if resp.hovered() { t.text } else { t.icon };
        paint_glyph(&painter, r.shrink(7.5), glyph, alpha(ink), alpha(t.control_surface));
        if resp.clicked() {
            let (cmd, args) = match tag {
                "clear" => ("roto.clearStrokes", json!({"clip": clip.0, "effect": ei, "all": false})),
                _ => ("roto.toMask", json!({"clip": clip.0, "effect": ei})),
            };
            if let Err(e) = app.session.execute(cmd, args) {
                app.ui.status = e.to_string();
            }
        }
        app.auto.add(&format!("monitor.roto.{tag}"), r, tip);
    }
    bar
}
