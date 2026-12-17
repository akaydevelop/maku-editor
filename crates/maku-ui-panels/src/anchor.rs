//! Anchor Point panel: a 3 × 3 grid that moves the Motion anchor point of the selected video clips
//! to a corner, an edge midpoint or the centre of each clip, of the box around the selection, or
//! of the sequence frame. With "Keep picture in place" on (the default) Position moves with it,
//! so only the point that Scale and Rotation turn about changes. Every click is one
//! `motion.alignAnchor`, one undo step for all the clips.
//!
//! Automation ids: `anchor.relativeTo.<clip|selection|frame>`, `anchor.keepPosition`,
//! `anchor.point.<topLeft|top|…|bottomRight>`.

use egui::{Rect, Sense, vec2};
use filmcraft_project::ClipId;
use serde_json::json;

use crate::MakuPanelHost;

/// The grid, row by row: (command name, label).
const POINTS: [[(&str, &str); 3]; 3] = [
    [("topLeft", "Top Left"), ("top", "Top"), ("topRight", "Top Right")],
    [("left", "Left"), ("center", "Center"), ("right", "Right")],
    [("bottomLeft", "Bottom Left"), ("bottom", "Bottom"), ("bottomRight", "Bottom Right")],
];

const REFERENCES: [(&str, &str, &str); 3] = [
    ("clip", "Clip", "Each clip's own picture"),
    ("selection", "Selection", "The box around all the selected clips"),
    ("frame", "Frame", "The sequence frame"),
];

/// Choices kept between sessions in `<data_dir>/anchor_prefs.json`.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Choices {
    reference: usize,
    keep: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self { reference: 0, keep: true }
    }
}

/// Selected video clips that have Motion.
fn targets(app: &impl MakuPanelHost) -> Vec<ClipId> {
    let session = app.session();
    let Some(seq) = session.active_sequence() else { return Vec::new() };
    session
        .state
        .selection
        .iter()
        .copied()
        .filter(|c| seq.find_item(*c).is_some_and(|(track, it)| seq.video_tracks.iter().any(|t| t.id == track) && it.effect("motion").is_some()))
        .collect()
}

/// The grid point the first target's anchor point sits on, as fractions of its picture.
fn current(app: &impl MakuPanelHost, clip: ClipId) -> Option<(usize, usize)> {
    let session = app.session();
    let seq = session.active_sequence()?;
    let (_, it) = seq.find_item(clip)?;
    let (w, h) = session.project.source_size(it.item)?;
    let ph = session.playhead();
    let mt = it.effect_time_at(ph.clamp(it.start, (it.end() - filmcraft_time::Tick(1)).max(it.start)));
    let a = it.effect("motion")?.vec2_at("anchor", mt);
    let (fx, fy) = if a.x.is_nan() || a.y.is_nan() { (0.5, 0.5) } else { (a.x / f64::from(w.max(1)), a.y / f64::from(h.max(1))) };
    let snap = |f: f64| [0.0, 0.5, 1.0].iter().position(|g| (f - g).abs() < 0.002);
    Some((snap(fy)?, snap(fx)?))
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))).id_salt("anchor-panel"));
    let ui = &mut child;
    let key = egui::Id::unique("anchor-panel-choices");
    let mut choices: Choices = crate::panel_store::load(ui.ctx(), app.session().prefs_path.as_deref(), "anchor_prefs.json", key);
    if choices.reference >= REFERENCES.len() {
        choices.reference = 0;
    }
    let clips = targets(app);
    let current_ref = REFERENCES.get(choices.reference).unwrap_or(&REFERENCES[0]).0;
    let lit = (current_ref == "clip").then(|| clips.first().and_then(|c| current(app, *c))).flatten();
    // Mod: fits small panels. A short, wide panel puts the grid beside the options; the grid takes
    // the room the options leave (down to small buttons), and a panel smaller still scrolls.
    let avail = ui.available_size();
    let wide = avail.x >= avail.y * 1.3 && avail.y < 260.0;
    let side = if wide { (avail.y - 16.0) / 3.0 } else { ((avail.x - 16.0) / 3.0).min((avail.y - OPTIONS_H - 26.0) / 3.0) }.clamp(MIN_SIDE, 56.0);
    let mut clicked: Option<&str> = None;
    egui::ScrollArea::both().id_salt("anchor-scroll").auto_shrink([false, false]).show(ui, |ui| {
        if wide {
            ui.horizontal_top(|ui| {
                clicked = grid(app, ui, side, lit, !clips.is_empty());
                ui.add_space(10.0);
                ui.vertical(|ui| options(app, ui, &mut choices, clips.len()));
            });
        } else {
            reference_row(app, ui, &mut choices);
            ui.add_space(8.0);
            clicked = grid(app, ui, side, lit, !clips.is_empty());
            ui.add_space(8.0);
            footer(app, ui, &mut choices, clips.len());
        }
    });

    crate::panel_store::save(ui.ctx(), app.session().prefs_path.as_deref(), "anchor_prefs.json", key, choices);
    if let Some(to) = clicked {
        let rel = REFERENCES.get(choices.reference).unwrap_or(&REFERENCES[0]).0;
        let p = json!({
            "clips": clips.iter().map(|c| c.0).collect::<Vec<_>>(),
            "to": to,
            "relativeTo": rel,
            "keepPosition": choices.keep,
        });
        if let Err(e) = app.session_mut().execute("motion.alignAnchor", p) {
            app.set_status(e.to_string());
        }
    }
}

/// The height of the options above and below the grid (Relative to, Keep picture in place, status).
const OPTIONS_H: f32 = 96.0;
/// The smallest grid button that still reads as a point.
const MIN_SIDE: f32 = 22.0;

fn options(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, choices: &mut Choices, n: usize) {
    reference_row(app, ui, choices);
    ui.add_space(6.0);
    footer(app, ui, choices, n);
}

fn reference_row(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, choices: &mut Choices) {
    let t = app.tokens();
    ui.label(egui::RichText::new(tl!("Relative to")).color(t.text_dim).size(11.0));
    // wraps to more lines in a narrow panel instead of running past its edge
    ui.horizontal_wrapped(|ui| {
        for (i, (id, label, hint)) in REFERENCES.iter().enumerate() {
            let r = ui.selectable_label(choices.reference == i, crate::t(label)).on_hover_text(crate::t(hint));
            if r.clicked() {
                choices.reference = i;
            }
            app.auto_mut().add(&format!("anchor.relativeTo.{id}"), r.rect, crate::t(label));
        }
    });
}

fn footer(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, choices: &mut Choices, n: usize) {
    let t = app.tokens();
    let r = ui.checkbox(&mut choices.keep, tl!("Keep picture in place")).on_hover_text(tl!("Move Position with the anchor point so the picture does not move"));
    app.auto_mut().add("anchor.keepPosition", r.rect, tl!("Keep picture in place"));
    ui.add_space(4.0);
    let status = match n {
        0 => tl!("Select video clips in the Timeline").to_string(),
        1 => tl!("1 clip selected").to_string(),
        n => tlf!("{n} clips selected", n = n),
    };
    ui.add(egui::Label::new(egui::RichText::new(status).color(t.text_dim).size(11.0)).wrap());
}

/// The 3 × 3 grid of buttons `side` points square; the clicked point's command name.
fn grid(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, side: f32, lit: Option<(usize, usize)>, enabled: bool) -> Option<&'static str> {
    let t = app.tokens();
    let gap = (side * 0.15).clamp(4.0, 8.0);
    let mut clicked = None;
    ui.add_enabled_ui(enabled, |ui| {
        // the reference box drawn behind the grid, so the nine buttons read as its points
        let grid = Rect::from_min_size(ui.cursor().min, vec2(side * 3.0 + gap * 2.0, side * 3.0 + gap * 2.0));
        let inner = grid.shrink(side / 2.0);
        ui.painter().rect_stroke(inner, 2.0, egui::Stroke::new(1.0, t.separator), egui::StrokeKind::Middle);
        egui::Grid::new("anchor-grid").spacing(vec2(gap, gap)).show(ui, |ui| {
            for (row, points) in POINTS.iter().enumerate() {
                for (col, (id, label)) in points.iter().enumerate() {
                    let on = lit == Some((row, col));
                    let (r, painter) = ui.allocate_painter(vec2(side, side), Sense::click());
                    let hovered = r.hovered() || r.has_focus();
                    let fill = if on {
                        t.accent
                    } else if hovered {
                        t.hover
                    } else {
                        t.control_well
                    };
                    let c = r.rect.center();
                    let ink = egui::Stroke::new(if side < 32.0 { 1.0 } else { 1.5 }, if on { t.text } else { t.icon });
                    painter.rect_filled(r.rect.shrink(side * 0.12), 4.0, fill);
                    painter.circle_stroke(c, side * 0.14, ink);
                    painter.line_segment([c - vec2(side * 0.22, 0.0), c + vec2(side * 0.22, 0.0)], egui::Stroke::new(1.0, ink.color));
                    painter.line_segment([c - vec2(0.0, side * 0.22), c + vec2(0.0, side * 0.22)], egui::Stroke::new(1.0, ink.color));
                    if r.has_focus() {
                        painter.rect_stroke(r.rect.shrink(1.0), 4.0, egui::Stroke::new(1.5, t.focus), egui::StrokeKind::Inside);
                    }
                    let name = crate::t(label).to_string();
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, &name));
                    let r = r.on_hover_text(tlf!("Anchor point to {point}", point = name));
                    if r.clicked() {
                        clicked = Some(*id);
                    }
                    app.auto_mut().add(&format!("anchor.point.{id}"), r.rect, &name);
                }
                ui.end_row();
            }
        });
    });
    clicked
}
