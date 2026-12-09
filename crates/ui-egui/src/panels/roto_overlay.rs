//! Mod: Assisted Roto-Matte UI — Effect Controls brush/propagation toolbar and Program Monitor
//! interactive FG (+), BG (−), and Refine Edge brush overlay.

use std::sync::atomic::Ordering;

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_geom::Vec2;
use filmcraft_project::{ClipId, EffectInstance, ParamValue};
use filmcraft_render::roto::{RotoBrushKind, parse_strokes, strokes_json};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::theme::Tokens;

const ROW_H: f32 = 24.0;

fn brush_color(kind: RotoBrushKind) -> Color32 {
    match kind {
        RotoBrushKind::Fg => Color32::from_rgb(0x22, 0xC5, 0x5E),
        RotoBrushKind::Bg => Color32::from_rgb(0xEF, 0x44, 0x44),
        RotoBrushKind::Refine => Color32::from_rgb(0x38, 0xBD, 0xF8),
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

/// Action rows shown at the top of a `roto_matte` effect in Effect Controls.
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

    // Row 1: Brush tool toggles (+ FG / - BG / Refine) + stroke count badge
    let (r1, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r1, &lane.vis, &t);
    let cur_mode = match e.param("brush_mode").map(|p| &p.value) {
        Some(ParamValue::Choice(c)) => *c,
        _ => 0,
    };
    let cells = |r: Rect, w: &[f32]| crate::panels::effect_controls::action_cells(r, w);
    let tools = [
        (0u32, tl!("+ FG"), tl!("Paint Foreground (+) on Program Monitor (Alt flips to BG)"), RotoBrushKind::Fg),
        (1u32, tl!("− BG"), tl!("Paint Background (−) on Program Monitor"), RotoBrushKind::Bg),
        (2u32, tl!("Refine"), tl!("Paint Refine Edge brush for hair / soft edges"), RotoBrushKind::Refine),
    ];
    let c1 = cells(r1, &[1.0; 4]);
    for ((mode, lbl, tip, kind), br) in tools.into_iter().zip(c1.iter().copied()) {
        let col = if cur_mode == mode { Some(brush_color(kind)) } else { None };
        if draw_pill(ui, egui::Id::unique(("roto-tool", clip.0, idx, mode)), br, lbl, tip, col, &t).clicked() {
            actions.push(("effects.setParam".into(), json!({"clip": clip.0, "effect": idx, "param": "brush_mode", "value": mode})));
        }
    }
    let total_strokes: usize = parse_strokes(strokes_json(e)).iter().map(|k| k.strokes.len()).sum();
    let badge = tlf!("{count} strokes", count = total_strokes);
    if let Some(&bc) = c1.get(3) {
        ui.painter().with_clip_rect(bc).text(bc.center(), Align2::CENTER_CENTER, &badge, Tokens::ui(11.0), t.text_dim);
    }

    // Row 2: tracking (or its progress and Stop); row 3: Clear and To Mask.
    let (r2, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r2, &lane.vis, &t);
    let active_job = app.session.roto_jobs.iter().find(|j| j.clip == clip && j.effect == idx).map(|pj| pj.job);
    if let Some(job_id) = active_job {
        let (done, total) = app
            .session
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed)))
            .unwrap_or((0, 0));
        let c = cells(r2, &[3.0, 1.0]);
        let msg = tlf!("Propagating {done}/{total}…", done = done, total = total);
        ui.painter().with_clip_rect(c[0]).text(c[0].left_center(), Align2::LEFT_CENTER, &msg, Tokens::ui(11.5), t.accent);
        let stop_lbl = tl!("Stop");
        if draw_pill(ui, egui::Id::unique(("roto-stop", clip.0, idx)), c[1], stop_lbl, stop_lbl, Some(t.accent), &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": job_id})));
        }
        ui.ctx().request_repaint();
    } else {
        let sam = model_status(ui.ctx()).get("engine").and_then(Value::as_str) == Some("sam2");
        let (back_tip, fwd_tip) = if sam {
            (tl!("Track the object backward with SAM 2.1"), tl!("Track the object forward with SAM 2.1"))
        } else {
            (tl!("Propagate matte backward using optical flow"), tl!("Propagate matte forward using optical flow"))
        };
        let acts = [("backward", tl!("<< Back"), back_tip, false), ("forward", tl!("Fwd >>"), fwd_tip, true)];
        for ((dir, lbl, tip, primary), br) in acts.into_iter().zip(cells(r2, &[1.0, 1.0])) {
            let col = if primary { Some(t.accent) } else { None };
            if draw_pill(ui, egui::Id::unique(("roto-act", clip.0, idx, dir)), br, lbl, tip, col, &t).clicked() {
                actions.push(("roto.propagate".into(), json!({"clip": clip.0, "effect": idx, "direction": dir})));
            }
        }
    }
    let (r3, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r3, &lane.vis, &t);
    let acts = [("clear", tl!("Clear"), tl!("Clear strokes on current frame")), ("mask", tl!("To Mask"), tl!("Convert matte to editable Bézier Opacity mask"))];
    for ((tag, lbl, tip), br) in acts.into_iter().zip(cells(r3, &[1.0, 1.0])) {
        if draw_pill(ui, egui::Id::unique(("roto-act", clip.0, idx, tag)), br, lbl, tip, None, &t).clicked() {
            match tag {
                "clear" => actions.push(("roto.clearStrokes".into(), json!({"clip": clip.0, "effect": idx, "all": false}))),
                _ => actions.push(("roto.toMask".into(), json!({"clip": clip.0, "effect": idx}))),
            }
        }
    }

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

    // Interact over the picture area to capture brush drags
    let resp = ui.interact(pic, egui::Id::unique(("roto-brush-pad", clip.0, ei)), Sense::drag());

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
    if let Some(pos) = resp.hover_pos().or_else(|| if resp.dragged() { resp.interact_pointer_pos() } else { None }) {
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
