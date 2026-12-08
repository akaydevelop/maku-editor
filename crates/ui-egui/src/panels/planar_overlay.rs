//! Mod: Planar Tracker UI — Effect Controls action bar and Program Monitor Planar Surface / 8×8
//! perspective grid overlay.

use std::sync::atomic::Ordering;

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_geom::{Homography, Vec2};
use filmcraft_project::{ClipId, EffectInstance};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

const ROW_H: f32 = 24.0;
const BTN_W: f32 = 24.0;
const BTN_H: f32 = 20.0;
const BTN_GAP: f32 = 4.0;

fn lerp_col(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).clamp(0.0, 255.0).round() as u8 };
    Color32::from_rgba_unmultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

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
    ui.painter().rect_filled(rect, 4.0, bg);
    ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, if accent { t.accent } else { t.field_border }), egui::StrokeKind::Inside);
    ui.painter().with_clip_rect(rect.shrink(2.0)).text(rect.center(), Align2::CENTER_CENTER, label, Tokens::ui(11.0), fg);
    resp
}

#[derive(Clone, Copy)]
enum PlanarGlyph {
    Std(Icon),
    ExpandSurface,
    SearchMask,
    CornerPin,
    Motion,
}

fn paint_glyph(painter: &egui::Painter, rect: Rect, glyph: PlanarGlyph, color: Color32) {
    let p = |x: f32, y: f32| pos2(rect.left() + rect.width() * (x / 16.0), rect.top() + rect.height() * (y / 16.0));
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(p(x0, y0), p(x1, y1));
    match glyph {
        PlanarGlyph::Std(ic) => icons::paint(painter, rect, ic, color),
        PlanarGlyph::ExpandSurface => {
            // Four crisp filled corner frame brackets
            painter.rect_filled(r(1.5, 2.0, 6.5, 4.2), 0.5, color);
            painter.rect_filled(r(1.5, 2.0, 3.7, 7.0), 0.5, color);
            painter.rect_filled(r(9.5, 2.0, 14.5, 4.2), 0.5, color);
            painter.rect_filled(r(12.3, 2.0, 14.5, 7.0), 0.5, color);
            painter.rect_filled(r(1.5, 9.0, 3.7, 14.0), 0.5, color);
            painter.rect_filled(r(1.5, 11.8, 6.5, 14.0), 0.5, color);
            painter.rect_filled(r(12.3, 9.0, 14.5, 14.0), 0.5, color);
            painter.rect_filled(r(9.5, 11.8, 14.5, 14.0), 0.5, color);
        }
        PlanarGlyph::SearchMask => {
            // Filled polygon silhouette + solid '+' badge in bottom-right
            painter.add(egui::Shape::convex_polygon(
                vec![p(7.0, 1.8), p(12.4, 5.6), p(10.6, 11.4), p(3.8, 11.4), p(1.8, 5.8)],
                color.gamma_multiply(0.82),
                Stroke::NONE,
            ));
            painter.rect_filled(r(10.0, 11.0, 15.2, 12.6), 0.5, color);
            painter.rect_filled(r(11.8, 9.2, 13.4, 14.4), 0.5, color);
        }
        PlanarGlyph::CornerPin => {
            // Filled tilted perspective quad + 4 bold solid corner pin dots
            painter.add(egui::Shape::convex_polygon(
                vec![p(4.8, 4.0), p(10.8, 4.9), p(12.4, 11.2), p(3.6, 12.2)],
                color.gamma_multiply(0.75),
                Stroke::NONE,
            ));
            painter.rect_filled(r(2.8, 1.8, 5.8, 4.8), 0.8, color);
            painter.rect_filled(r(9.6, 2.8, 12.6, 5.8), 0.8, color);
            painter.rect_filled(r(1.6, 10.6, 4.6, 13.6), 0.8, color);
            painter.rect_filled(r(11.2, 9.6, 14.2, 12.6), 0.8, color);
        }
        PlanarGlyph::Motion => {
            // Filled 4-way move arrows
            painter.rect_filled(r(7.0, 3.6, 9.0, 12.4), 0.5, color);
            painter.rect_filled(r(3.6, 7.0, 12.4, 9.0), 0.5, color);
            painter.add(egui::Shape::convex_polygon(vec![p(8.0, 1.0), p(5.0, 4.4), p(11.0, 4.4)], color, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(vec![p(8.0, 15.0), p(11.0, 11.6), p(5.0, 11.6)], color, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(vec![p(1.0, 8.0), p(4.4, 11.0), p(4.4, 5.0)], color, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(vec![p(15.0, 8.0), p(11.6, 5.0), p(11.6, 11.0)], color, Stroke::NONE));
        }
    }
}

fn draw_icon_button(ui: &mut egui::Ui, id: egui::Id, rect: Rect, glyph: PlanarGlyph, tip: &str, primary: bool, anim_on: bool, t: &Tokens) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click()).on_hover_text(tip);
    let hover_t = if anim_on {
        ui.ctx().animate_bool_with_time(id.with("hov"), resp.hovered(), 0.12)
    } else if resp.hovered() {
        1.0
    } else {
        0.0
    };
    let (bg, fg) = if primary {
        let base_bg = t.accent.gamma_multiply(0.22);
        let hov_bg = t.accent;
        let base_fg = t.accent;
        let hov_fg = Color32::from_rgb(0x18, 0x12, 0x15);
        (lerp_col(base_bg, hov_bg, hover_t), lerp_col(base_fg, hov_fg, hover_t))
    } else {
        let base_bg = Color32::from_white_alpha(12);
        let hov_bg = t.accent.gamma_multiply(0.22);
        let base_fg = t.text_dim;
        let hov_fg = t.text;
        (lerp_col(base_bg, hov_bg, hover_t), lerp_col(base_fg, hov_fg, hover_t))
    };
    ui.painter().rect_filled(rect, 5.0, bg);
    let ico_r = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
    paint_glyph(ui.painter(), ico_r, glyph, fg);
    resp
}

fn bake_target_popup(
    app: &FilmcraftApp,
    resp: &egui::Response,
    clip: ClipId,
    idx: usize,
    target_kind: &'static str,
    header: &str,
    actions: &mut Vec<(String, Value)>,
) {
    let ph = app.session.playhead();
    let mut others: Vec<(ClipId, String)> = Vec::new();
    let mut self_label = tl!("This clip").to_string();
    if let Some(seq) = app.session.active_sequence() {
        for (ti, tr) in seq.video_tracks.iter().enumerate().rev() {
            let tname = if tr.name.is_empty() { format!("V{}", ti + 1) } else { tr.name.clone() };
            for it in &tr.items {
                if it.id == clip {
                    self_label = format!("{tname} · {} ({})", it.name, tl!("this clip"));
                } else if ph >= it.start && ph < it.end() {
                    others.push((it.id, format!("{tname} · {}", it.name)));
                }
            }
        }
    }
    egui::Popup::menu(resp).show(|ui| {
        ui.label(egui::RichText::new(header).size(11.0).strong());
        ui.separator();
        if others.is_empty() {
            ui.label(egui::RichText::new(tl!("Place a clip/image on another track (e.g. V2) at the playhead")).size(10.5).weak());
        } else {
            for (dest_id, label) in &others {
                if ui.button(label).clicked() {
                    actions.push((
                        "planar.bake".into(),
                        json!({"clip": clip.0, "effect": idx, "target": target_kind, "destClip": dest_id.0}),
                    ));
                    ui.close();
                }
            }
        }
        ui.separator();
        if ui.button(&self_label).clicked() {
            actions.push((
                "planar.bake".into(),
                json!({"clip": clip.0, "effect": idx, "target": target_kind, "destClip": clip.0}),
            ));
            ui.close();
        }
    });
}

/// Action rows shown at the top of a `planar_tracker` effect in Effect Controls (Option 2:
/// native two-column Effect Controls grid with filled vector icons + hover tooltips).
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
    let anim_on = app.session.prefs.appearance.animations;

    // Row 1: Track | [<<] [<1] [1>] [>>]  (or live progress + Stop while tracking)
    let (r1, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r1, &lane.vis, &t);
    let lx = r1.min.x + 40.0;
    let vx = r1.min.x + (r1.width() * 0.5).max(150.0);
    crate::panels::effect_controls::row_label(ui, pos2(lx, r1.center().y), tl!("Track"), vx - 6.0 - lx, Tokens::ui(12.0), t.text);

    let active_job = app.session.planar_jobs.iter().find(|j| j.clip == clip && j.effect == idx).map(|pj| pj.job);
    if let Some(job_id) = active_job {
        let (done, total) = app
            .session
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .map(|j| (j.progress.done.load(Ordering::Relaxed), j.progress.total.load(Ordering::Relaxed)))
            .unwrap_or((0, 0));
        let right = (r1.max.x - 10.0).max(vx + 72.0);
        let stop_w = 50.0;
        let stop_r = Rect::from_min_size(pos2(right - stop_w, r1.center().y - BTN_H * 0.5), vec2(stop_w, BTN_H));
        let msg_r = Rect::from_min_max(pos2(vx, r1.min.y), pos2((stop_r.left() - 6.0).max(vx), r1.max.y));
        let msg = tlf!("Tracking {done}/{total}…", done = done, total = total);
        ui.painter().with_clip_rect(msg_r).text(msg_r.left_center(), Align2::LEFT_CENTER, &msg, Tokens::ui(11.0), t.accent);
        let stop_lbl = tl!("Stop");
        if draw_pill_button(ui, egui::Id::unique(("planar-stop", clip.0, idx)), stop_r, stop_lbl, stop_lbl, true, &t).clicked() {
            actions.push(("jobs.cancel".into(), json!({"job": job_id})));
        }
        ui.ctx().request_repaint();
    } else {
        let buttons = [
            (PlanarGlyph::Std(Icon::TrackMaskBack), tl!("Track backward"), "backward", None),
            (PlanarGlyph::Std(Icon::TrackMaskBackFrame), tl!("Track 1 frame backward"), "backward", Some(1u64)),
            (PlanarGlyph::Std(Icon::TrackMaskFwdFrame), tl!("Track 1 frame forward"), "forward", Some(1u64)),
            (PlanarGlyph::Std(Icon::TrackMaskFwd), tl!("Track forward"), "forward", None),
        ];
        let mut bx = vx;
        for (i, (glyph, tip, dir, frames)) in buttons.into_iter().enumerate() {
            let br = Rect::from_min_size(pos2(bx, r1.center().y - BTN_H * 0.5), vec2(BTN_W, BTN_H));
            let resp = draw_icon_button(ui, egui::Id::unique(("planar-trk", clip.0, idx, i)), br, glyph, tip, i == 3, anim_on, &t);
            if resp.clicked() {
                let mut payload = json!({"clip": clip.0, "effect": idx, "direction": dir});
                if let Some(f) = frames {
                    payload["frames"] = json!(f);
                }
                actions.push(("planar.track".into(), payload));
            }
            bx += BTN_W + BTN_GAP;
        }
    }

    // Row 2: Surface / Apply | [Expand] [+Mask] | [Corner Pin] [Motion]
    let (r2, _) = ui.allocate_exact_size(vec2(body.width(), ROW_H), Sense::hover());
    crate::panels::effect_controls::row_line(ui, r2, &lane.vis, &t);
    crate::panels::effect_controls::row_label(ui, pos2(lx, r2.center().y), tl!("Surface / Apply"), vx - 6.0 - lx, Tokens::ui(12.0), t.text);

    let mut bx = vx;
    let expand_r = Rect::from_min_size(pos2(bx, r2.center().y - BTN_H * 0.5), vec2(BTN_W, BTN_H));
    if draw_icon_button(
        ui,
        egui::Id::unique(("planar-act", clip.0, idx, "expand")),
        expand_r,
        PlanarGlyph::ExpandSurface,
        tl!("Fit planar surface to full frame"),
        false,
        anim_on,
        &t,
    )
    .clicked()
    {
        actions.push(("planar.expandSurface".into(), json!({"clip": clip.0, "effect": idx})));
    }
    bx += BTN_W + BTN_GAP;

    let mask_r = Rect::from_min_size(pos2(bx, r2.center().y - BTN_H * 0.5), vec2(BTN_W, BTN_H));
    if draw_icon_button(
        ui,
        egui::Id::unique(("planar-act", clip.0, idx, "mask")),
        mask_r,
        PlanarGlyph::SearchMask,
        tl!("Add polygon search spline to Planar Tracker"),
        false,
        anim_on,
        &t,
    )
    .clicked()
    {
        actions.push(("masks.add".into(), json!({"clip": clip.0, "effect": idx, "shape": "polygon"})));
    }
    bx += BTN_W + 6.0;

    // Subtle vertical divider separating surface tools from bake/apply actions
    ui.painter().line_segment([pos2(bx, r2.center().y - 7.0), pos2(bx, r2.center().y + 7.0)], Stroke::new(1.0, t.separator));
    bx += 7.0;

    let cp_r = Rect::from_min_size(pos2(bx, r2.center().y - BTN_H * 0.5), vec2(BTN_W, BTN_H));
    let cp_resp = draw_icon_button(
        ui,
        egui::Id::unique(("planar-act", clip.0, idx, "cornerPin")),
        cp_r,
        PlanarGlyph::CornerPin,
        tl!("Bake planar track to Corner Pin keyframes"),
        false,
        anim_on,
        &t,
    );
    bake_target_popup(app, &cp_resp, clip, idx, "cornerPin", tl!("Apply Corner Pin to…"), actions);
    bx += BTN_W + BTN_GAP;

    let mot_r = Rect::from_min_size(pos2(bx, r2.center().y - BTN_H * 0.5), vec2(BTN_W, BTN_H));
    let mot_resp = draw_icon_button(
        ui,
        egui::Id::unique(("planar-act", clip.0, idx, "motion")),
        mot_r,
        PlanarGlyph::Motion,
        tl!("Bake planar track to Motion Position/Scale/Rotation"),
        false,
        anim_on,
        &t,
    );
    bake_target_popup(app, &mot_resp, clip, idx, "motion", tl!("Apply Motion to…"), actions);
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
