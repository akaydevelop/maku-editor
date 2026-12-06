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
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, Tokens::ui(11.0), fg);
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
    let mut x = r1.min.x + 26.0;
    let y = r1.min.y + 3.0;
    let h = ROW_H - 6.0;
    let tools = [
        (0u32, tl!("+ FG"), tl!("Paint Foreground (+) on Program Monitor (Alt flips to BG)"), RotoBrushKind::Fg, 52.0),
        (1u32, tl!("− BG"), tl!("Paint Background (−) on Program Monitor"), RotoBrushKind::Bg, 52.0),
        (2u32, tl!("Refine"), tl!("Paint Refine Edge brush for hair / soft edges"), RotoBrushKind::Refine, 58.0),
    ];
    for (mode, lbl, tip, kind, w) in tools {
        let br = Rect::from_min_size(pos2(x, y), vec2(w, h));
        let col = if cur_mode == mode { Some(brush_color(kind)) } else { None };
        if draw_pill(ui, egui::Id::unique(("roto-tool", clip.0, idx, mode)), br, lbl, tip, col, &t).clicked() {
            actions.push(("effects.setParam".into(), json!({"clip": clip.0, "effect": idx, "param": "brush_mode", "value": mode})));
        }
        x += w + 4.0;
    }
    let total_strokes: usize = parse_strokes(strokes_json(e)).iter().map(|k| k.strokes.len()).sum();
    let badge = tlf!("{count} strokes", count = total_strokes);
    ui.painter().text(pos2(x + 6.0, r1.center().y), Align2::LEFT_CENTER, &badge, Tokens::ui(11.0), t.text_dim);

    // Row 2: Propagation controls + Clear + Convert to Bézier Mask
    let (r2, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r2, &lane.vis, &t);
    let y2 = r2.min.y + 3.0;
    let h2 = ROW_H - 6.0;

    let active_job = app.session.roto_jobs.iter().find(|j| j.clip == clip && j.effect == idx).map(|pj| pj.job);
    if let Some(job_id) = active_job {
        let (done, total) = app
            .session
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed)))
            .unwrap_or((0, 0));
        let msg = tlf!("Propagating {done}/{total}…", done = done, total = total);
        ui.painter().text(pos2(r2.min.x + 28.0, r2.center().y), Align2::LEFT_CENTER, &msg, Tokens::ui(11.5), t.accent);
        let stop_r = Rect::from_min_size(pos2(r2.max.x - 66.0, y2), vec2(58.0, h2));
        let stop_lbl = tl!("Stop");
        if draw_pill(ui, egui::Id::unique(("roto-stop", clip.0, idx)), stop_r, stop_lbl, stop_lbl, Some(t.accent), &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": job_id})));
        }
        ui.ctx().request_repaint();
    } else {
        let mut x2 = r2.min.x + 26.0;
        let acts = [
            ("back", tl!("<< Back"), tl!("Propagate matte backward using optical flow"), 62.0, false),
            ("fwd", tl!("Fwd >>"), tl!("Propagate matte forward using optical flow"), 62.0, true),
            ("clear", tl!("Clear"), tl!("Clear strokes on current frame"), 48.0, false),
            ("mask", tl!("To Mask"), tl!("Convert matte to editable Bézier Opacity mask"), 66.0, false),
        ];
        for (tag, lbl, tip, w, is_primary) in acts {
            if x2 + w > r2.max.x - 4.0 {
                break;
            }
            let br = Rect::from_min_size(pos2(x2, y2), vec2(w, h2));
            let col = if is_primary { Some(t.accent) } else { None };
            if draw_pill(ui, egui::Id::unique(("roto-act", clip.0, idx, tag)), br, lbl, tip, col, &t).clicked() {
                match tag {
                    "back" => actions.push(("roto.propagate".into(), json!({"clip": clip.0, "effect": idx, "direction": "backward"}))),
                    "fwd" => actions.push(("roto.propagate".into(), json!({"clip": clip.0, "effect": idx, "direction": "forward"}))),
                    "clear" => actions.push(("roto.clearStrokes".into(), json!({"clip": clip.0, "effect": idx, "all": false}))),
                    _ => actions.push(("roto.toMask".into(), json!({"clip": clip.0, "effect": idx}))),
                }
            }
            x2 += w + 4.0;
        }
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
        0 => if alt_held { RotoBrushKind::Bg } else { RotoBrushKind::Fg },
        1 => if alt_held { RotoBrushKind::Fg } else { RotoBrushKind::Bg },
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

    // Draw existing strokes at current frame faintly so the user sees where they painted
    let painter = ui.painter().with_clip_rect(pic);
    let keys = parse_strokes(strokes_json(eff));
    let rate = app.session.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let half_frame = (rate.frame_duration().0 / 2).max(1);
    if let Some(bucket) = keys.iter().find(|k| (k.time - mt.0).abs() <= half_frame) {
        for st in &bucket.strokes {
            let col = brush_color(st.kind).gamma_multiply(0.55);
            let sw = (st.radius * size.0 as f32 * screen_scale * 2.0).clamp(2.0, 48.0);
            if st.pts.len() == 1 {
                painter.circle_filled(norm_to_screen(st.pts[0]), sw * 0.5, col);
            } else {
                let pts: Vec<Pos2> = st.pts.iter().map(|&p| norm_to_screen(p)).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(sw, col)));
            }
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

    // Draw live stroke while dragging
    if let Some(kind) = draft.kind
        && !draft.pts.is_empty()
    {
        let col = brush_color(kind).gamma_multiply(0.8);
        let pts: Vec<Pos2> = draft.pts.iter().map(|&p| norm_to_screen(p)).collect();
        if pts.len() == 1 {
            painter.circle_filled(pts[0], screen_radius, col);
        } else {
            painter.add(egui::Shape::line(pts, Stroke::new(screen_radius * 2.0, col)));
        }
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
            let _ = app.session.execute(
                "roto.addStroke",
                json!({"clip": clip.0, "effect": ei, "kind": kind_str, "radius": radius_norm, "points": pts_json}),
            );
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
