//! Curve Editor panel: shape the speed of an animation between keyframes with a cubic-bezier curve.
//! Drag the two handles (a handle above the top or below the bottom gives overshoot or
//! anticipation), type exact values, or pick one of the built-in curves or your own saved ones;
//! the dot underneath plays the motion. "Apply" eases the selected keyframes' segments
//! (`keyframes.setEasing`): every segment between two selected keys of a parameter, or the one
//! leaving a parameter's only selected key. "Read" loads the curve of the first selected segment.
//!
//! Automation ids: `curves.handle.<1|2>`, `curves.value.<x1|y1|x2|y2>`, `curves.apply`,
//! `curves.read`, `curves.mirror`, `curves.liveApply`, `curves.preset.<Family Variant>` (English, e.g.
//! `curves.preset.Back Out`), `curves.preset.saved.<name>`,
//! `curves.savePreset`, `curves.presetName`.

use egui::{Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{ClipId, Interpolation, Param};
use serde_json::json;

use crate::FilmcraftApp;
use crate::state::KeyframeRef;

/// `[x1, y1, x2, y2]`, CSS cubic-bezier order.
type Curve = [f32; 4];

const LINEAR: Curve = [0.0, 0.0, 1.0, 1.0];

/// Built-in curves by family: (family, [(variant, curve)]). Standard easing shapes.
const FAMILIES: [(&str, [(&str, Curve); 3]); 9] = [
    ("Basic", [("Ease In", [0.42, 0.0, 1.0, 1.0]), ("Ease Out", [0.0, 0.0, 0.58, 1.0]), ("Ease In-Out", [0.42, 0.0, 0.58, 1.0])]),
    ("Sine", [("In", [0.12, 0.0, 0.39, 0.0]), ("Out", [0.61, 1.0, 0.88, 1.0]), ("In-Out", [0.37, 0.0, 0.63, 1.0])]),
    ("Quad", [("In", [0.11, 0.0, 0.5, 0.0]), ("Out", [0.5, 1.0, 0.89, 1.0]), ("In-Out", [0.45, 0.0, 0.55, 1.0])]),
    ("Cubic", [("In", [0.32, 0.0, 0.67, 0.0]), ("Out", [0.33, 1.0, 0.68, 1.0]), ("In-Out", [0.65, 0.0, 0.35, 1.0])]),
    ("Quart", [("In", [0.5, 0.0, 0.75, 0.0]), ("Out", [0.25, 1.0, 0.5, 1.0]), ("In-Out", [0.76, 0.0, 0.24, 1.0])]),
    ("Quint", [("In", [0.64, 0.0, 0.78, 0.0]), ("Out", [0.22, 1.0, 0.36, 1.0]), ("In-Out", [0.83, 0.0, 0.17, 1.0])]),
    ("Expo", [("In", [0.7, 0.0, 0.84, 0.0]), ("Out", [0.16, 1.0, 0.3, 1.0]), ("In-Out", [0.87, 0.0, 0.13, 1.0])]),
    ("Circ", [("In", [0.55, 0.0, 1.0, 0.45]), ("Out", [0.0, 0.55, 0.45, 1.0]), ("In-Out", [0.85, 0.0, 0.15, 1.0])]),
    ("Back", [("In", [0.36, 0.0, 0.66, -0.56]), ("Out", [0.34, 1.56, 0.64, 1.0]), ("In-Out", [0.68, -0.6, 0.32, 1.6])]),
];

/// The panel's state, kept between sessions (egui's persisted memory).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Store {
    curve: Curve,
    live: bool,
    name: String,
    saved: Vec<(String, Curve)>,
}

impl Default for Store {
    fn default() -> Self {
        Self { curve: [0.42, 0.0, 0.58, 1.0], live: false, name: String::new(), saved: Vec::new() }
    }
}

fn store_id() -> egui::Id {
    egui::Id::unique("curve-editor-store")
}

/// y of the curve at x (both normalized).
fn eval(c: Curve, x: f32) -> f32 {
    filmcraft_project::keyframe::cubic_bezier_y_for_x(f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), f64::from(c[3]), f64::from(x.clamp(0.0, 1.0))) as f32
}

fn mirror(c: Curve) -> Curve {
    [1.0 - c[2], 1.0 - c[3], 1.0 - c[0], 1.0 - c[1]]
}

fn param_of<'a>(app: &'a FilmcraftApp, k: &KeyframeRef) -> Option<&'a Param> {
    let (_, it) = app.session.active_sequence()?.find_item(ClipId(k.clip))?;
    let e = it.effects.get(k.effect)?;
    match k.mask {
        Some(m) => e.masks.get(m)?.param(&k.param),
        None => e.params.get(&k.param),
    }
}

/// Segments the selection eases (as `keyframes.setEasing` counts them), and the first one's
/// current curve.
fn selection_segments(app: &FilmcraftApp) -> (usize, Option<Curve>) {
    let sel = &app.ui.keyframe_selection;
    let mut lanes: Vec<(&KeyframeRef, Vec<filmcraft_time::Tick>)> = Vec::new();
    for k in sel {
        match lanes.iter_mut().find(|(r, _)| r.clip == k.clip && r.effect == k.effect && r.mask == k.mask && r.param == k.param) {
            Some((_, times)) => times.push(k.time),
            None => lanes.push((k, vec![k.time])),
        }
    }
    let mut count = 0;
    let mut first: Option<Curve> = None;
    for (r, times) in lanes {
        let Some(p) = param_of(app, r) else { continue };
        let picked: Vec<usize> = p.keyframes.iter().enumerate().filter(|(_, k)| times.contains(&k.time)).map(|(i, _)| i).collect();
        let segs: Vec<usize> = match picked.as_slice() {
            [] => Vec::new(),
            [one] => (*one + 1 < p.keyframes.len()).then_some(*one).into_iter().collect(),
            many => many.windows(2).filter(|w| w[1] == w[0] + 1).map(|w| w[0]).collect(),
        };
        if first.is_none()
            && let Some(&i) = segs.first()
        {
            let (a, b) = (&p.keyframes[i], &p.keyframes[i + 1]);
            first = Some(match a.interp {
                Interpolation::Linear | Interpolation::Hold => LINEAR,
                _ => [a.out_influence as f32, a.out_y as f32, (1.0 - b.in_influence) as f32, (1.0 - b.in_y) as f32],
            });
        }
        count += segs.len();
    }
    (count, first)
}

fn apply(app: &mut FilmcraftApp, curve: Curve) {
    let keys = serde_json::to_value(&app.ui.keyframe_selection).unwrap_or_default();
    let p = json!({"keyframes": keys, "curve": curve.map(f64::from)});
    if let Err(e) = app.session.execute("keyframes.setEasing", p) {
        app.ui.status = e.to_string();
    }
}

/// A small drawing of `c` in `r` (preset thumbnails).
fn thumb(painter: &egui::Painter, r: Rect, c: Curve, color: Color32, faint: Color32) {
    let inner = r.shrink2(vec2(r.width() * 0.18, r.height() * 0.28));
    let at = |x: f32, y: f32| pos2(inner.left() + x * inner.width(), inner.bottom() - y * inner.height());
    painter.line_segment([at(0.0, 0.0), at(1.0, 1.0)], Stroke::new(1.0, faint));
    let pts: Vec<Pos2> = (0..=24).map(|i| i as f32 / 24.0).map(|x| at(x, eval(c, x))).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.6, color)));
}

/// Space around the graph's 0..1 square: sides, and above / below (a share of the side) for
/// overshoot; the motion lane under it.
const PAD: f32 = 18.0;
const ROOM: f32 = 0.16;
const LANE: f32 = 22.0;
/// Height of the value fields, the buttons and Apply under the graph.
const CONTROLS_H: f32 = 104.0;
/// Narrowest panel that puts the curve library beside the editor instead of under it.
const SIDE_BY_SIDE: f32 = 540.0;

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let mut store: Store = ui.data_mut(|d| d.get_persisted(store_id())).unwrap_or_default();
    let (segments, current) = selection_segments(app);
    let inner = rect.shrink2(vec2(10.0, 8.0));
    let graph_h = |side: f32| side * (1.0 + 2.0 * ROOM) + LANE;
    // the editor always fits (graph scaled down, never pushed out of view); the library scrolls
    let (editor_rect, library_rect) = if inner.width() >= SIDE_BY_SIDE {
        let col = (inner.width() * 0.5).min(420.0);
        let side = (col - 2.0 * PAD).min((inner.height() - CONTROLS_H - LANE) / (1.0 + 2.0 * ROOM)).max(60.0);
        let (l, r) = inner.split_left_right_at_x(inner.left() + (side + 2.0 * PAD).max(300.0).min(col));
        (l, r.with_min_x(r.left() + 12.0))
    } else {
        // keep at least a row of curves visible under the editor
        let side = (inner.width() - 2.0 * PAD).min(360.0).min((inner.height() - CONTROLS_H - LANE - 70.0) / (1.0 + 2.0 * ROOM)).max(60.0);
        let (top, bottom) = inner.split_top_bottom_at_y(inner.top() + graph_h(side) + CONTROLS_H);
        (top, bottom.with_min_y(bottom.top() + 8.0))
    };
    let side = ((editor_rect.height() - CONTROLS_H - LANE) / (1.0 + 2.0 * ROOM)).min(editor_rect.width() - 2.0 * PAD).clamp(60.0, 360.0);
    let mut ed = ui.new_child(egui::UiBuilder::new().max_rect(editor_rect).id_salt("curve-editor"));
    editor(app, &mut ed, &mut store, side, segments, current);
    let mut lib = ui.new_child(egui::UiBuilder::new().max_rect(library_rect).id_salt("curve-library"));
    egui::ScrollArea::vertical().id_salt("curve-library-scroll").auto_shrink([false, false]).show(&mut lib, |ui| library(app, ui, &mut store, segments));
    ui.data_mut(|d| d.insert_persisted(store_id(), store));
}

/// The graph with its handles, the motion preview, the exact values and Apply.
fn editor(app: &mut FilmcraftApp, ui: &mut egui::Ui, store: &mut Store, side: f32, segments: usize, current: Option<Curve>) {
    let t = app.tokens;
    let mut released = false;
    // the graph: the 0..1 square in the middle, room above and below for overshoot
    let w = side + 2.0 * PAD;
    let (resp, painter) = ui.allocate_painter(vec2(w, side * (1.0 + 2.0 * ROOM) + LANE), Sense::hover());
    let area = resp.rect;
    let sq = Rect::from_min_size(pos2(area.left() + PAD, area.top() + side * ROOM), vec2(side, side));
    let at = |x: f32, y: f32| pos2(sq.left() + x * sq.width(), sq.bottom() - y * sq.height());
    let from = |p: Pos2| ((p.x - sq.left()) / sq.width(), (sq.bottom() - p.y) / sq.height());
    painter.rect_filled(area, 6.0, t.control_well);
    for i in 0..=4 {
        let f = i as f32 / 4.0;
        let s = Stroke::new(1.0, if i == 0 || i == 4 { t.separator } else { t.separator.gamma_multiply(0.45) });
        painter.line_segment([at(f, 0.0), at(f, 1.0)], s);
        painter.line_segment([at(0.0, f), at(1.0, f)], s);
    }
    painter.line_segment([at(0.0, 0.0), at(1.0, 1.0)], Stroke::new(1.0, t.text_faint.gamma_multiply(0.5)));
    let c = store.curve;
    let pts: Vec<Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|x| at(x, eval(c, x))).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.5, t.accent)));
    for (n, (anchor, hx, hy)) in [(at(0.0, 0.0), 0usize, 1usize), (at(1.0, 1.0), 2, 3)].into_iter().enumerate() {
        let h = at(store.curve[hx], store.curve[hy]);
        painter.line_segment([anchor, h], Stroke::new(1.2, t.text_dim));
        let id = ui.scope_id().with(("curve-handle", n));
        let r = ui.interact(Rect::from_center_size(h, vec2(18.0, 18.0)), id, Sense::drag());
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let (x, y) = from(p);
            store.curve[hx] = (x.clamp(0.0, 1.0) * 100.0).round() / 100.0;
            store.curve[hy] = (y.clamp(-1.0, 2.0) * 100.0).round() / 100.0;
        }
        released |= r.drag_stopped();
        let hot = r.hovered() || r.dragged();
        painter.circle(h, if hot { 7.0 } else { 6.0 }, t.panel_bg, Stroke::new(2.0, if hot { t.accent_hover } else { t.accent }));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, format!("{} {}", tl!("Handle"), n + 1)));
        app.auto.add(&format!("curves.handle.{}", n + 1), r.rect, &format!("{} {}", tl!("Handle"), n + 1));
    }
    painter.circle_filled(at(0.0, 0.0), 3.5, t.text);
    painter.circle_filled(at(1.0, 1.0), 3.5, t.text);
    // the motion: the eased dot runs beside a faint linear one, pausing at each end
    let period = 2.4_f64;
    let phase = (ui.input(|i| i.time) % period / period) as f32;
    let u = ((phase - 0.1) / 0.8).clamp(0.0, 1.0);
    let lane = Rect::from_min_size(pos2(sq.left(), area.bottom() - LANE + 4.0), vec2(sq.width(), 6.0));
    painter.rect_filled(lane, 3.0, t.control_surface);
    painter.circle_filled(pos2(lane.left() + u * lane.width(), lane.center().y), 4.0, t.text_faint);
    let eased = eval(store.curve, u).clamp(-0.4, 1.4);
    painter.circle_filled(pos2(lane.left() + eased * lane.width(), lane.center().y), 6.0, t.accent);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        for (i, (id, label)) in [("x1", "X1"), ("y1", "Y1"), ("x2", "X2"), ("y2", "Y2")].into_iter().enumerate() {
            let range = if i % 2 == 0 { 0.0..=1.0 } else { -1.0..=2.0 };
            ui.label(egui::RichText::new(label).color(t.text_dim).size(11.0));
            let r = ui.add(egui::DragValue::new(&mut store.curve[i]).range(range).speed(0.005).fixed_decimals(2));
            released |= r.drag_stopped() || r.lost_focus();
            app.auto.add(&format!("curves.value.{id}"), r.rect, label);
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let m = ui.button(tl!("Mirror")).on_hover_text(tl!("Swap the ease-in and ease-out sides"));
        app.auto.add("curves.mirror", m.rect, tl!("Mirror"));
        if m.clicked() {
            store.curve = mirror(store.curve);
            released = true;
        }
        let read = ui.add_enabled(current.is_some(), egui::Button::new(tl!("Read"))).on_hover_text(tl!("Load the curve of the first selected segment"));
        app.auto.add("curves.read", read.rect, tl!("Read"));
        if read.clicked()
            && let Some(c) = current
        {
            store.curve = c;
        }
        let live = ui.checkbox(&mut store.live, tl!("Apply while editing"));
        app.auto.add("curves.liveApply", live.rect, tl!("Apply while editing"));
    });
    ui.add_space(4.0);
    let label = match segments {
        0 => tl!("Select keyframes in Effect Controls").to_string(),
        1 => tl!("Apply to 1 segment").to_string(),
        n => tlf!("Apply to {n} segments", n = n),
    };
    let a = ui.add_enabled(segments > 0, egui::Button::new(label).min_size(vec2(ui.available_width(), 28.0)));
    app.auto.add("curves.apply", a.rect, tl!("Apply"));
    if a.clicked() || (released && store.live && segments > 0) {
        apply(app, store.curve);
    }
}

/// Built-in and saved curves: a click loads one, a double click (or a click with "Apply while
/// editing" on) also applies it.
fn library(app: &mut FilmcraftApp, ui: &mut egui::Ui, store: &mut Store, segments: usize) {
    let t = app.tokens;
    ui.label(egui::RichText::new(tl!("Curves")).color(t.text_dim).size(11.0));
    let cell = vec2(54.0, 40.0);
    let mut pick: Option<(Curve, bool)> = None;
    let mut preset = |ui: &mut egui::Ui, app: &mut FilmcraftApp, key: &str, name: &str, c: Curve| -> egui::Response {
        let (r, painter) = ui.allocate_painter(cell, Sense::click());
        let on = store.curve == c;
        painter.rect(
            r.rect,
            4.0,
            if on {
                t.row_selected
            } else if r.hovered() {
                t.hover
            } else {
                t.control_well
            },
            Stroke::new(1.0, if on { t.accent } else { t.separator }),
            egui::StrokeKind::Inside,
        );
        thumb(&painter, r.rect, c, if on { t.accent } else { t.text }, t.text_faint.gamma_multiply(0.4));
        if r.has_focus() {
            painter.rect_stroke(r.rect, 4.0, Stroke::new(1.5, t.focus), egui::StrokeKind::Inside);
        }
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
        // only what can be seen (the library scrolls): a click on a hidden one would hit another panel
        if ui.is_rect_visible(r.rect) {
            app.auto.add(&format!("curves.preset.{key}"), r.rect, name);
        }
        let r = r.on_hover_text(tlf!("{name} — double-click applies", name = name));
        if r.clicked() {
            pick = Some((c, false));
        }
        if r.double_clicked() {
            pick = Some((c, true));
        }
        r
    };
    egui::Grid::new("curve-families").spacing(vec2(6.0, 6.0)).show(ui, |ui| {
        for (family, variants) in FAMILIES {
            ui.label(egui::RichText::new(crate::i18n::t(family)).color(t.text_dim).size(11.0));
            for (variant, c) in variants {
                let name = format!("{} {}", crate::i18n::t(family), crate::i18n::t(variant));
                preset(ui, app, &format!("{family} {variant}"), &name, c);
            }
            ui.end_row();
        }
    });
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tl!("My Curves")).color(t.text_dim).size(11.0));
    let mut remove: Option<usize> = None;
    ui.horizontal_wrapped(|ui| {
        let saved = store.saved.clone();
        for (i, (name, c)) in saved.iter().enumerate() {
            ui.vertical(|ui| {
                let r = preset(ui, app, &format!("saved.{name}"), name, *c);
                r.context_menu(|ui| {
                    if ui.button(tl!("Delete")).clicked() {
                        remove = Some(i);
                        ui.close();
                    }
                });
                ui.add_sized([cell.x, 14.0], egui::Label::new(egui::RichText::new(name).size(10.0).color(t.text_dim)).truncate());
            });
        }
    });
    if let Some(i) = remove {
        store.saved.remove(i);
    }
    ui.horizontal(|ui| {
        let n = ui.add(egui::TextEdit::singleline(&mut store.name).hint_text(tl!("Name")).desired_width((ui.available_width() - 90.0).max(60.0)));
        app.auto.add("curves.presetName", n.rect, tl!("Name"));
        let can = !store.name.trim().is_empty();
        let s = ui.add_enabled(can, egui::Button::new(tl!("Save Curve")));
        app.auto.add("curves.savePreset", s.rect, tl!("Save Curve"));
        if s.clicked() || (can && n.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            let name = store.name.trim().to_string();
            store.saved.retain(|(n, _)| *n != name);
            store.saved.push((name, store.curve));
            store.name.clear();
        }
    });
    if let Some((c, now)) = pick {
        store.curve = c;
        if (now || store.live) && segments > 0 {
            apply(app, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirroring_twice_gives_the_same_curve_and_mirrors_ease_in_into_ease_out() {
        let ease_in = FAMILIES[0].1[0].1;
        let ease_out = FAMILIES[0].1[1].1;
        assert!(mirror(mirror(ease_in)).iter().zip(ease_in).all(|(a, b)| (a - b).abs() < 1e-6));
        let m = mirror(ease_in);
        assert!(m.iter().zip(ease_out).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn every_built_in_curve_starts_at_0_and_ends_at_1() {
        for (_, variants) in FAMILIES {
            for (_, c) in variants {
                assert!(eval(c, 0.0).abs() < 1e-3 && (eval(c, 1.0) - 1.0).abs() < 1e-3);
            }
        }
    }
}
