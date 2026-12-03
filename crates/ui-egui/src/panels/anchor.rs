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

use crate::FilmcraftApp;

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

/// Choices kept between sessions in egui's persisted memory.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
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
fn targets(app: &FilmcraftApp) -> Vec<ClipId> {
    let Some(seq) = app.session.active_sequence() else { return Vec::new() };
    app.session
        .state
        .selection
        .iter()
        .copied()
        .filter(|c| seq.find_item(*c).is_some_and(|(track, it)| seq.video_tracks.iter().any(|t| t.id == track) && it.effect("motion").is_some()))
        .collect()
}

/// The grid point the first target's anchor point sits on, as fractions of its picture.
fn current(app: &FilmcraftApp, clip: ClipId) -> Option<(usize, usize)> {
    let seq = app.session.active_sequence()?;
    let (_, it) = seq.find_item(clip)?;
    let (w, h) = filmcraft_render::source_size(&app.session.project, it.item)?;
    let ph = app.session.playhead();
    let mt = it.effect_time_at(ph.clamp(it.start, (it.end() - filmcraft_time::Tick(1)).max(it.start)));
    let a = it.effect("motion")?.vec2_at("anchor", mt);
    let (fx, fy) = if a.x.is_nan() || a.y.is_nan() { (0.5, 0.5) } else { (a.x / f64::from(w.max(1)), a.y / f64::from(h.max(1))) };
    let snap = |f: f64| [0.0, 0.5, 1.0].iter().position(|g| (f - g).abs() < 0.002);
    Some((snap(fy)?, snap(fx)?))
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))).id_salt("anchor-panel"));
    let ui = &mut child;
    let key = egui::Id::unique("anchor-panel-choices");
    let mut choices: Choices = ui.data_mut(|d| d.get_persisted(key)).unwrap_or_default();
    let clips = targets(app);

    ui.label(egui::RichText::new(tl!("Relative to")).color(t.text_dim).size(11.0));
    ui.horizontal(|ui| {
        for (i, (id, label, hint)) in REFERENCES.iter().enumerate() {
            let r = ui.selectable_label(choices.reference == i, crate::i18n::t(label)).on_hover_text(crate::i18n::t(hint));
            if r.clicked() {
                choices.reference = i;
            }
            app.auto.add(&format!("anchor.relativeTo.{id}"), r.rect, crate::i18n::t(label));
        }
    });
    ui.add_space(10.0);

    let lit = (REFERENCES[choices.reference].0 == "clip").then(|| clips.first().and_then(|c| current(app, *c))).flatten();
    let side = ((ui.available_width() - 16.0) / 3.0).clamp(28.0, 56.0);
    let mut clicked: Option<&str> = None;
    ui.add_enabled_ui(!clips.is_empty(), |ui| {
        // the reference box drawn behind the grid, so the nine buttons read as its points
        let grid = Rect::from_min_size(ui.cursor().min, vec2(side * 3.0 + 16.0, side * 3.0 + 16.0));
        let inner = grid.shrink(side / 2.0 + 4.0);
        ui.painter().rect_stroke(inner, 2.0, egui::Stroke::new(1.0, t.separator), egui::StrokeKind::Middle);
        egui::Grid::new("anchor-grid").spacing(vec2(8.0, 8.0)).show(ui, |ui| {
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
                    painter.rect_filled(r.rect.shrink(side * 0.18), 4.0, fill);
                    painter.circle_stroke(c, side * 0.14, egui::Stroke::new(1.5, if on { t.text } else { t.icon }));
                    painter.line_segment([c - vec2(side * 0.2, 0.0), c + vec2(side * 0.2, 0.0)], egui::Stroke::new(1.0, if on { t.text } else { t.icon }));
                    painter.line_segment([c - vec2(0.0, side * 0.2), c + vec2(0.0, side * 0.2)], egui::Stroke::new(1.0, if on { t.text } else { t.icon }));
                    if r.has_focus() {
                        painter.rect_stroke(r.rect.shrink(1.0), 4.0, egui::Stroke::new(1.5, t.focus), egui::StrokeKind::Inside);
                    }
                    let name = crate::i18n::t(label).to_string();
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, &name));
                    let r = r.on_hover_text(tlf!("Anchor point to {point}", point = name));
                    if r.clicked() {
                        clicked = Some(id);
                    }
                    app.auto.add(&format!("anchor.point.{id}"), r.rect, &name);
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(10.0);

    let r = ui.checkbox(&mut choices.keep, tl!("Keep picture in place")).on_hover_text(tl!("Move Position with the anchor point so the picture does not move"));
    app.auto.add("anchor.keepPosition", r.rect, tl!("Keep picture in place"));
    ui.add_space(6.0);
    let status = match clips.len() {
        0 => tl!("Select video clips in the Timeline").to_string(),
        1 => tl!("1 clip selected").to_string(),
        n => tlf!("{n} clips selected", n = n),
    };
    ui.label(egui::RichText::new(status).color(t.text_dim).size(11.0));

    ui.data_mut(|d| d.insert_persisted(key, choices));
    if let Some(to) = clicked {
        let p = json!({
            "clips": clips.iter().map(|c| c.0).collect::<Vec<_>>(),
            "to": to,
            "relativeTo": REFERENCES[choices.reference].0,
            "keepPosition": choices.keep,
        });
        if let Err(e) = app.session.execute("motion.alignAnchor", p) {
            app.ui.status = e.to_string();
        }
    }
}
