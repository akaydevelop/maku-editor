//! Label Colours: a small panel of the label colour swatches. A click recolours every clip and project
//! item in the selection (one `edit.label`, one undo step); the swatch of the first selected item's colour
//! wears a ring, and each swatch names its colour on hover.
//!
//! The swatches are rounded 4 px pills laid out in a grid that adapts to the panel: eight across and two
//! rows when there is room, four across in a narrow panel, sixteen in one row when it is short and wide.
//!
//! Automation ids: `labelColors.<label>` (e.g. `labelColors.violet`).

use egui::{Color32, Rect, Sense, StrokeKind, vec2};
use filmcraft_project::Label;
use serde_json::json;

use super::labels::{menu_name, rgba};
use crate::FilmcraftApp;

/// The corner radius of a swatch, and the gap between two.
const RADIUS: f32 = 4.0;
const GAP: f32 = 4.0;
/// The largest and smallest a swatch gets: big enough to hit, small enough for a narrow dock.
const MAX_SIDE: f32 = 26.0;
const MIN_SIDE: f32 = 14.0;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 8.0))).id_salt("label-colors"));
    let ui = &mut child;
    let labels = app.session.prefs.labels.clone();
    let (clips, items, sequence) = targets(app);
    let enabled = !clips.is_empty() || !items.is_empty();
    let active = active_label(app);
    let (per_row, side) = fit(ui.available_size(), Label::ALL.len());
    let mut clicked: Option<Label> = None;
    egui::ScrollArea::vertical().id_salt("label-colors-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        ui.add_enabled_ui(enabled, |ui| {
            for row in Label::ALL.chunks(per_row) {
                ui.horizontal(|ui| {
                    for label in row {
                        let name = menu_name(&labels, *label);
                        let on = active == Some(*label);
                        let (r, painter) = ui.allocate_painter(vec2(side, side), Sense::click());
                        let fill = Color32::from(rgba(&labels, *label, None));
                        let body = r.rect.shrink(1.0);
                        painter.rect_filled(body, RADIUS, if on { fill } else { fill.gamma_multiply(if r.hovered() { 1.0 } else { 0.86 }) });
                        if on {
                            painter.rect_stroke(body, RADIUS, egui::Stroke::new(1.5, t.text), StrokeKind::Inside);
                        }
                        if r.has_focus() {
                            painter.rect_stroke(r.rect.shrink(0.5), RADIUS, egui::Stroke::new(1.5, t.focus), StrokeKind::Inside);
                        }
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, &name));
                        let r = r.on_hover_text(&name);
                        if r.clicked() {
                            clicked = Some(*label);
                        }
                        app.auto.add(&format!("labelColors.{}", label_id(*label)), r.rect, &name);
                    }
                });
            }
        });
    });
    if let Some(label) = clicked
        && let Err(e) = app.session.execute("edit.label", json!({"clips": clips, "items": items, "sequence": sequence, "label": label.name()}))
    {
        app.ui.status = e.to_string();
    }
}

/// The label's automation id: its lowercase name, e.g. `labelColors.mango`.
fn label_id(label: Label) -> String {
    label.name().to_ascii_lowercase()
}

/// The clips and project items the panel recolours, and the sequence the clips are in.
fn targets(app: &FilmcraftApp) -> (Vec<u64>, Vec<u64>, Option<u64>) {
    let s = &app.session;
    (s.state.selection.iter().map(|c| c.0).collect(), s.state.project_selection.iter().map(|i| i.0).collect(), s.state.active_sequence.map(|q| q.0))
}

/// The label of the first selected item, when a custom colour does not override it.
fn active_label(app: &FilmcraftApp) -> Option<Label> {
    let s = &app.session;
    if let Some(q) = s.active_sequence() {
        for c in &s.state.selection {
            if let Some((_, it)) = q.find_item(*c) {
                return it.custom_label_color.is_none().then_some(it.label);
            }
        }
    }
    for i in &s.state.project_selection {
        if let Some(it) = s.project.item(*i) {
            return it.custom_label_color.is_none().then_some(it.label);
        }
    }
    None
}

/// How many swatches go in one row and how wide each is, for a panel of `avail`: as many columns as
/// keep a readable square, widening the rows when the height would overflow (so a short, wide panel
/// becomes one bar of sixteen).
fn fit(avail: egui::Vec2, n: usize) -> (usize, f32) {
    let room = |per_row: usize| -> f32 { ((avail.x - GAP * (per_row.saturating_sub(1)) as f32) / per_row.max(1) as f32).min(MAX_SIDE) };
    let mut per_row = ((avail.x + GAP) / (MIN_SIDE + GAP)).floor().clamp(1.0, n as f32) as usize;
    loop {
        let side = room(per_row);
        let rows = n.div_ceil(per_row);
        if side >= MIN_SIDE && rows as f32 * (side + GAP) - GAP <= avail.y {
            return (per_row, side);
        }
        if per_row >= n {
            return (n, room(n).max(8.0));
        }
        per_row += 1;
    }
}
