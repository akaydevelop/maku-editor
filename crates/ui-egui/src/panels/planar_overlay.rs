//! Mod: Planar Tracker UI — Effect Controls action bar and Program Monitor Planar Surface / 8×8
//! perspective grid overlay.

use std::sync::atomic::Ordering;

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_geom::{Homography, Vec2};
use filmcraft_project::{ClipId, EffectInstance};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::theme::Tokens;

const ROW_H: f32 = 24.0;

fn draw_pill_button(ui: &mut egui::Ui, id: egui::Id, rect: Rect, label: &str, tip: &str, accent: bool, t: &Tokens) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click()).on_hover_text(tip);
    let bg = if accent {
        if resp.hovered() { t.accent } else { t.accent.gamma_multiply(0.85) }
    } else if resp.hovered() {
        t.hover
    } else {
        t.field_bg
    };
    let fg = if accent { Color32::WHITE } else { t.text };
    ui.painter().rect_filled(rect, 3.0, bg);
    ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, if accent { t.accent } else { t.field_border }), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, Tokens::ui(11.0), fg);
    resp
}

fn pill_width(ui: &egui::Ui, label: &str, min_w: f32) -> f32 {
    let text_w = ui.painter().layout_no_wrap(label.to_string(), Tokens::ui(11.0), Color32::WHITE).size().x;
    (text_w + 14.0).max(min_w)
}

/// Action rows shown at the top of a `planar_tracker` effect in Effect Controls.
#[allow(clippy::too_many_arguments)]
pub(crate) fn effect_controls_rows(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    body: Rect,
    lane: &crate::panels::effect_controls::Lane,
    clip: ClipId,
    idx: usize,
    _e: &EffectInstance,
    actions: &mut Vec<(String, Value)>,
) {
    let t = app.tokens;

    // Row 1: Track controls (or live progress + Stop while tracking)
    let (r1, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r1, &lane.vis, &t);

    let active_job = app.session.planar_jobs.iter().find(|j| j.clip == clip && j.effect == idx).map(|pj| pj.job);
    if let Some(job_id) = active_job {
        let (done, total) = app
            .session
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed)))
            .unwrap_or((0, 0));
        let msg = tlf!("Tracking {done}/{total}…", done = done, total = total);
        ui.painter().text(pos2(r1.min.x + 28.0, r1.center().y), Align2::LEFT_CENTER, &msg, Tokens::ui(11.5), t.accent);
        let stop_lbl = tl!("Stop");
        let stop_w = pill_width(ui, stop_lbl, 52.0);
        let stop_r = Rect::from_min_size(pos2((r1.max.x - stop_w - 8.0).max(r1.min.x + 120.0), r1.min.y + 3.0), vec2(stop_w, ROW_H - 6.0));
        if draw_pill_button(ui, egui::Id::unique(("planar-stop", clip.0, idx)), stop_r, stop_lbl, stop_lbl, true, &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": job_id})));
        }
        ui.ctx().request_repaint();
    } else {
        let mut x = r1.min.x + 26.0;
        let y = r1.min.y + 3.0;
        let h = ROW_H - 6.0;
        let buttons = [
            ("<<", tl!("Track backward"), "backward", None, 28.0),
            ("<1", tl!("Track 1 frame backward"), "backward", Some(1u64), 26.0),
            ("1>", tl!("Track 1 frame forward"), "forward", Some(1u64), 26.0),
            (">>", tl!("Track forward"), "forward", None, 28.0),
        ];
        for (i, (lbl, tip, dir, frames, w)) in buttons.into_iter().enumerate() {
            let br = Rect::from_min_size(pos2(x, y), vec2(w, h));
            let resp = draw_pill_button(ui, egui::Id::unique(("planar-trk", clip.0, idx, i)), br, lbl, tip, i == 3, &t);
            if resp.clicked() {
                let mut payload = json!({"clip": clip.0, "effect": idx, "direction": dir});
                if let Some(f) = frames {
                    payload["frames"] = json!(f);
                }
                actions.push(("planar.track".into(), payload));
            }
            x += w + 4.0;
        }
        let exp_lbl = tl!("Expand Surface");
        let avail = (r1.max.x - x - 8.0).max(0.0);
        let exp_w = pill_width(ui, exp_lbl, 64.0).min(avail);
        if exp_w >= 48.0 {
            let exp_r = Rect::from_min_size(pos2(x + 2.0, y), vec2(exp_w, h));
            if draw_pill_button(ui, egui::Id::unique(("planar-exp", clip.0, idx)), exp_r, exp_lbl, tl!("Fit planar surface to full frame"), false, &t).clicked() {
                actions.push(("planar.expandSurface".into(), json!({"clip": clip.0, "effect": idx})));
            }
        }
    }

    // Row 2+: Search Mask + Bake outputs — measure labels dynamically and wrap cleanly onto rows
    let bake_btns = [
        (tl!("+ Search Mask"), tl!("Add polygon search spline to Planar Tracker"), "mask"),
        (tl!("Bake Corner Pin"), tl!("Bake planar track to Corner Pin keyframes"), "cornerPin"),
        (tl!("Bake Motion"), tl!("Bake planar track to Motion Position/Scale/Rotation"), "motion"),
    ];
    let left_pad = 26.0;
    let right_pad = 6.0;
    let max_row_w = (body.width() - left_pad - right_pad).max(80.0);
    let mut rows_layout: Vec<Vec<(&str, &str, &str, f32)>> = vec![Vec::new()];
    let mut cur_w = 0.0f32;
    for (lbl, tip, kind) in bake_btns {
        let w = pill_width(ui, lbl, 56.0).min(max_row_w);
        if cur_w > 0.0 && cur_w + 4.0 + w > max_row_w {
            rows_layout.push(Vec::new());
            cur_w = 0.0;
        }
        if let Some(last) = rows_layout.last_mut() {
            last.push((lbl, tip, kind, w));
        }
        cur_w += if cur_w > 0.0 { 4.0 + w } else { w };
    }
    for row_items in rows_layout {
        let (rr, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
        crate::panels::effect_controls::row_line(ui, rr, &lane.vis, &t);
        let y2 = rr.min.y + 3.0;
        let h2 = ROW_H - 6.0;
        let mut x2 = rr.min.x + left_pad;
        for (lbl, tip, kind, w) in row_items {
            let br = Rect::from_min_size(pos2(x2, y2), vec2(w, h2));
            if draw_pill_button(ui, egui::Id::unique(("planar-act", clip.0, idx, kind)), br, lbl, tip, false, &t).clicked() {
                match kind {
                    "mask" => actions.push(("masks.add".into(), json!({"clip": clip.0, "effect": idx, "shape": "polygon"}))),
                    _ => actions.push(("planar.bake".into(), json!({"clip": clip.0, "effect": idx, "target": kind}))),
                }
            }
            x2 += w + 4.0;
        }
    }
}

/// Interactive Planar Surface & 8×8 perspective grid overlay on the Program Monitor.
pub fn monitor_overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, pic: Rect, frame: (u32, u32)) {
    let Some(seq) = app.session.active_sequence() else { return };
    let ph = app.session.playhead();

    // Activate when planar_tracker is selected directly, or when a mask belonging to planar_tracker is selected.
    let (clip, ei) = if let Some(sel) = app.session.state.selected_effect.as_ref().filter(|e| e.effect == "planar_tracker") {
        let Some((_, it)) = seq.find_item(sel.clip) else { return };
        let Some(ei) = sel.index(&it.effects) else { return };
        (sel.clip, ei)
    } else if let Some(ms) = app.session.state.selected_mask {
        let Some((_, it)) = seq.find_item(ms.clip) else { return };
        if it.effects.get(ms.effect).is_some_and(|e| e.effect == "planar_tracker") {
            (ms.clip, ms.effect)
        } else {
            return;
        }
    } else {
        return;
    };

    if !app.session.state.selection.contains(&clip) {
        return;
    }
    let Some((_, it)) = seq.find_item(clip) else { return };
    if ph < it.start || ph >= it.end() {
        return;
    }
    let it = it.clone();
    let Some(eff) = it.effects.get(ei) else { return };
    let show_surface = eff.param("show_surface").and_then(|p| p.value.as_bool()).unwrap_or(true);
    let show_grid = eff.param("show_grid").and_then(|p| p.value.as_bool()).unwrap_or(true);
    if !show_surface && !show_grid {
        return;
    }

    let mt = it.effect_time_at(ph);
    let size = filmcraft_render::source_size(&app.session.project, it.item).unwrap_or(frame);
    let Some(to_screen) = crate::panels::masks::clip_to_screen(app, &it, mt, pic, frame) else { return };
    let Some(to_clip) = to_screen.inverse() else { return };

    let to_pos = |v: Vec2| -> Pos2 {
        let q = to_screen.apply(v);
        pos2(q.x as f32, q.y as f32)
    };
    let to_vec = |p: Pos2| -> Vec2 { to_clip.apply(Vec2::new(p.x as f64, p.y as f64)) };

    let mut quad = filmcraft_engine::planar::surface_quad_at(eff, mt, size);
    let screen_q: [Pos2; 4] = [to_pos(quad[0]), to_pos(quad[1]), to_pos(quad[2]), to_pos(quad[3])];
    let painter = ui.painter().with_clip_rect(pic.expand(20.0));

    // 8×8 perspective grid projected through the quad homography
    if show_grid && let Some(h_grid) = Homography::square_to_quad(quad) {
        let grid_col = Color32::from_rgba_unmultiplied(0xEC, 0x48, 0x99, 120);
        let grid_stroke = Stroke::new(1.0, grid_col);
        for i in 1..8 {
            let f = i as f64 / 8.0;
            if let (Some(a), Some(b)) = (h_grid.apply(Vec2::new(f, 0.0)), h_grid.apply(Vec2::new(f, 1.0))) {
                painter.line_segment([to_pos(a), to_pos(b)], grid_stroke);
            }
            if let (Some(a), Some(b)) = (h_grid.apply(Vec2::new(0.0, f)), h_grid.apply(Vec2::new(1.0, f))) {
                painter.line_segment([to_pos(a), to_pos(b)], grid_stroke);
            }
        }
        // Diagonals for perspective vanishing check
        let diag_stroke = Stroke::new(0.8, Color32::from_rgba_unmultiplied(0xEC, 0x48, 0x99, 75));
        painter.line_segment([screen_q[0], screen_q[2]], diag_stroke);
        painter.line_segment([screen_q[1], screen_q[3]], diag_stroke);
    }

    // Planar surface border + draggable corners
    if show_surface {
        let surf_col = Color32::from_rgb(0x38, 0xBD, 0xF8);
        painter.add(egui::Shape::closed_line(screen_q.to_vec(), Stroke::new(1.8, surf_col)));

        let labels = ["TL", "TR", "BR", "BL"];
        let mut changed_merge: Option<String> = None;
        for (ci, sp) in screen_q.iter().enumerate() {
            let hr = Rect::from_center_size(*sp, vec2(14.0, 14.0));
            let resp = ui.interact(hr, egui::Id::unique(("planar-corner", clip.0, ei, ci)), Sense::drag());
            if resp.dragged_by(egui::PointerButton::Primary)
                && let Some(pos) = resp.interact_pointer_pos()
            {
                quad[ci] = to_vec(pos);
                changed_merge = Some(format!("planar-corner-{}-{}-{ci}", clip.0, ei));
            }
            let fill = if resp.hovered() || resp.dragged() { Color32::WHITE } else { surf_col };
            painter.rect_filled(Rect::from_center_size(*sp, vec2(8.0, 8.0)), 1.5, fill);
            painter.rect_stroke(Rect::from_center_size(*sp, vec2(8.0, 8.0)), 1.5, Stroke::new(1.2, Color32::BLACK), egui::StrokeKind::Outside);
            painter.text(*sp + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, labels[ci], Tokens::ui(9.5), surf_col);
        }

        if let Some(merge) = changed_merge {
            let corners: Vec<[f64; 2]> = quad.iter().map(|v| [v.x, v.y]).collect();
            let _ = app.session.execute("planar.setSurface", json!({"clip": clip.0, "effect": ei, "corners": corners, "merge": merge}));
        }
    }
}
