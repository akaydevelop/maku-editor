//! Curve Editor panel: shape the speed of an animation between keyframes with a cubic-bezier curve.
//! Drag the two handles (a handle above the top or below the bottom gives overshoot or
//! anticipation), type exact values, or pick one of the built-in curves or your own saved ones;
//! the dot underneath plays the motion. "Apply" eases the selected keyframes' segments
//! (`keyframes.setEasing`): every segment between two selected keys of a parameter, or the one
//! leaving a parameter's only selected key. "Read" loads the curve of the first selected segment.
//!
//! The right-hand curve library uses a collection sidebar ("My Curves", "Favorites", user-created
//! custom folders, and the built-in easing families) beside a responsive curve thumbnail grid.
//!
//! Automation ids: `curves.handle.<1|2>`, `curves.value.<x1|y1|x2|y2>`, `curves.apply`,
//! `curves.read`, `curves.mirror`, `curves.liveApply`, `curves.preset.<Family Variant>` (English, e.g.
//! `curves.preset.Back Out`), `curves.preset.saved.<name>`,
//! `curves.savePreset`, `curves.presetName`, `curves.collection.<key>`.

use std::collections::HashMap;

use egui::epaint::{PathShape, PathStroke};
use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{ClipId, Interpolation, Param};
use filmcraft_ui_theme::theme::Tokens;
use filmcraft_ui_theme::{icons, legacy_dropdown};
use serde_json::json;

use crate::{KeyframeRef, MakuPanelHost};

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

const COL_SAVED: &str = "saved";
const COL_FAV: &str = "fav";
const COL_ALL: &str = "all";
const FOLDER_PREFIX: &str = "folder:";

fn default_collection() -> String {
    "Basic".to_string()
}

/// The panel's state, kept between sessions in `<data_dir>/curves.json`.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Store {
    curve: Curve,
    live: bool,
    name: String,
    saved: Vec<(String, Curve)>,
    /// Active collection in the library rail: `"saved"`, `"fav"`, `"all"`, `"folder:<name>"`, or
    /// one of the built-in family ids (`"Basic"`, `"Cubic"`, etc.).
    #[serde(default = "default_collection")]
    collection: String,
    /// Favorited preset keys (`"<Family> <Variant>"` or `"saved.<name>"`).
    #[serde(default)]
    favorites: Vec<String>,
    /// User-created library folders for organising saved curves.
    #[serde(default)]
    folders: Vec<String>,
    /// Maps a saved curve's name to its custom folder name (absent = default "My Curves").
    #[serde(default)]
    saved_folders: HashMap<String, String>,
    #[serde(skip)]
    save_open: bool,
    #[serde(skip)]
    folder_open: bool,
    #[serde(skip)]
    folder_draft: String,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            curve: [0.42, 0.0, 0.58, 1.0],
            live: false,
            name: String::new(),
            saved: Vec::new(),
            collection: default_collection(),
            favorites: Vec::new(),
            folders: Vec::new(),
            saved_folders: HashMap::new(),
            save_open: false,
            folder_open: false,
            folder_draft: String::new(),
        }
    }
}

impl Store {
    fn active_folder(&self) -> Option<&str> {
        self.collection.strip_prefix(FOLDER_PREFIX)
    }

    fn save_current(&mut self, raw_name: &str) {
        let name = raw_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.saved.retain(|(n, _)| *n != name);
        self.saved.push((name.clone(), self.curve));
        if let Some(folder) = self.active_folder().map(str::to_string) {
            self.saved_folders.insert(name, folder);
        } else {
            self.saved_folders.remove(&name);
            self.collection = COL_SAVED.to_string();
        }
        self.name.clear();
        self.save_open = false;
    }

    fn delete_saved(&mut self, name: &str) {
        self.saved.retain(|(n, _)| n != name);
        self.saved_folders.remove(name);
        let fav_key = format!("saved.{name}");
        self.favorites.retain(|k| k != &fav_key);
    }

    fn add_folder(&mut self, raw_name: &str) {
        let name = raw_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let canonical = if let Some(existing) = self.folders.iter().find(|f| f.eq_ignore_ascii_case(&name)) {
            existing.clone()
        } else {
            self.folders.push(name.clone());
            name
        };
        self.collection = format!("{FOLDER_PREFIX}{canonical}");
        self.folder_draft.clear();
        self.folder_open = false;
    }

    fn delete_folder(&mut self, folder: &str) {
        self.folders.retain(|f| f != folder);
        self.saved_folders.retain(|_, v| v != folder);
        if self.active_folder() == Some(folder) {
            self.collection = COL_SAVED.to_string();
        }
    }

    fn toggle_favorite(&mut self, key: &str) {
        if let Some(pos) = self.favorites.iter().position(|k| k == key) {
            self.favorites.remove(pos);
        } else {
            self.favorites.push(key.to_string());
        }
    }

    fn is_favorite(&self, key: &str) -> bool {
        self.favorites.iter().any(|k| k == key)
    }

    fn saved_in(&self, folder: Option<&str>) -> Vec<(String, Curve)> {
        self.saved
            .iter()
            .filter(|(name, _)| match folder {
                None => !self.saved_folders.contains_key(name),
                Some(f) => self.saved_folders.get(name).map(String::as_str) == Some(f),
            })
            .cloned()
            .collect()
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

fn same_curve(a: Curve, b: Curve) -> bool {
    (a[0] - b[0]).abs() < 0.006 && (a[1] - b[1]).abs() < 0.006 && (a[2] - b[2]).abs() < 0.006 && (a[3] - b[3]).abs() < 0.006
}

fn param_of<'a>(app: &'a impl MakuPanelHost, k: &KeyframeRef) -> Option<&'a Param> {
    let (_, it) = app.session().active_sequence()?.find_item(ClipId(k.clip))?;
    let e = it.effects.get(k.effect)?;
    match k.mask {
        Some(m) => e.masks.get(m)?.param(&k.param),
        None => e.params.get(&k.param),
    }
}

/// Segments the selection eases (as `keyframes.setEasing` counts them), and the first one's
/// current curve.
fn selection_segments(app: &impl MakuPanelHost) -> (usize, Option<Curve>) {
    let sel = app.keyframe_selection();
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

fn apply(app: &mut impl MakuPanelHost, curve: Curve) {
    let keys = serde_json::to_value(app.keyframe_selection()).unwrap_or_default();
    let p = json!({"keyframes": keys, "curve": curve.map(f64::from)});
    if let Err(e) = app.session_mut().execute("keyframes.setEasing", p) {
        app.set_status(e.to_string());
    }
}

/// A small drawing of `c` in `r` (preset thumbnails).
fn thumb(painter: &egui::Painter, r: Rect, c: Curve, color: Color32, faint: Color32) {
    let inner = r.shrink2(vec2(r.width() * 0.16, r.height() * 0.24));
    let at = |x: f32, y: f32| pos2(inner.left() + x * inner.width(), inner.bottom() - y.clamp(-0.35, 1.35) * inner.height());
    painter.line_segment([at(0.0, 0.0), at(1.0, 1.0)], Stroke::new(1.0, faint));
    let pts: Vec<Pos2> = (0..=24).map(|i| i as f32 / 24.0).map(|x| at(x, eval(c, x))).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.8, color)));
}

/// Draw the compact horizontal-mirror glyph (vertical bar + mirrored triangles) inside `r`.
fn paint_mirror_icon(painter: &egui::Painter, r: Rect, color: Color32) {
    let cx = r.center().x;
    let cy = r.center().y;
    let half = r.height().min(r.width()) * 0.34;
    painter.line_segment([pos2(cx, cy - half), pos2(cx, cy + half)], Stroke::new(1.3, color));
    let left_tri = vec![pos2(cx - 2.2, cy - half * 0.65), pos2(cx - half * 0.95, cy), pos2(cx - 2.2, cy + half * 0.65)];
    painter.add(PathShape::convex_polygon(left_tri, color, Stroke::NONE));
    let right_tri = vec![pos2(cx + 2.2, cy - half * 0.65), pos2(cx + half * 0.95, cy), pos2(cx + 2.2, cy + half * 0.65)];
    painter.add(PathShape::closed_line(right_tri, PathStroke::new(1.2, color)));
}

/// Narrowest panel that puts the curve library beside the editor instead of under it.
const SIDE_BY_SIDE: f32 = 300.0;
/// Narrowest panel that shows the full 3-column layout (editor + collection sidebar rail + grid).
const WIDE_RAIL_PANEL: f32 = 500.0;
/// Narrowest library width that uses the left collection sidebar rail instead of a compact dropdown.
const WIDE_LIBRARY_RAIL: f32 = 286.0;

#[derive(Clone, Copy)]
struct EditorLayout {
    width: f32,
    compact: bool,
    room: f32,
    lane: f32,
    btn_sz: f32,
    coords_h: f32,
    bar_h: f32,
    gap: f32,
    side: f32,
}

impl EditorLayout {
    fn fit(width: f32, height: f32) -> Self {
        let compact = width < 215.0;
        let pad = if compact { 10.0 } else { 14.0 };
        let room = if compact { 0.11 } else { 0.13 };
        let lane = if compact { 17.0 } else { 20.0 };
        let btn_sz = if compact { 21.0 } else { 24.0 };
        let coords_h = 22.0;
        let bar_h = if compact { 36.0 } else { 38.0 };
        let gap = 6.0;
        let controls_h = gap + coords_h + gap + bar_h;
        let top_min = btn_sz + 14.0;
        let max_w = (width - 2.0 * pad).max(48.0);
        let avail_h = (height - controls_h - lane).max(64.0);
        let by_h_normal = avail_h / (1.0 + 2.0 * room);
        let by_h_pinned = (avail_h - top_min) / (1.0 + room);
        let max_h = if by_h_normal * room >= top_min { by_h_normal } else { by_h_pinned };
        let side = max_w.min(max_h).clamp(60.0, 300.0);
        Self { width, compact, room, lane, btn_sz, coords_h, bar_h, gap, side }
    }

    fn top_pad(&self) -> f32 {
        (self.side * self.room).max(self.btn_sz + 14.0)
    }

    fn bot_pad(&self) -> f32 {
        self.side * self.room
    }

    fn graph_height(&self) -> f32 {
        self.side + self.top_pad() + self.bot_pad() + self.lane
    }

    fn controls_height(&self) -> f32 {
        self.gap + self.coords_h + self.gap + self.bar_h
    }

    fn total_height(&self) -> f32 {
        self.graph_height() + self.controls_height()
    }
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let mut store: Store = crate::panel_store::load(ui.ctx(), app.session().prefs_path.as_deref(), "curves.json", store_id());
    let (segments, current) = selection_segments(app);
    let inner = rect.shrink2(vec2(8.0, 6.0));

    if inner.width() >= SIDE_BY_SIDE {
        let gap = if inner.width() >= WIDE_RAIL_PANEL { 10.0 } else { 8.0 };
        let editor_w = if inner.width() >= WIDE_RAIL_PANEL {
            let max_ed = (inner.width() - gap - WIDE_LIBRARY_RAIL).max(204.0);
            (inner.width() * 0.42).clamp(204.0, max_ed.min(300.0))
        } else {
            (inner.width() * 0.50).clamp(168.0, 224.0).min((inner.width() - gap) * 0.56)
        };
        let (editor_rect, right) = inner.split_left_right_at_x(inner.left() + editor_w);
        let library_rect = right.with_min_x((right.left() + gap).min(right.right()));
        let layout = EditorLayout::fit(editor_rect.width(), editor_rect.height());
        let mut ed = ui.new_child(egui::UiBuilder::new().max_rect(editor_rect).id_salt("curve-editor"));
        ed.set_clip_rect(ed.clip_rect().intersect(editor_rect));
        if layout.total_height() > editor_rect.height() + 1.0 {
            egui::ScrollArea::vertical().id_salt("curve-editor-scroll").auto_shrink([false, false]).show(&mut ed, |ui| {
                editor(app, ui, &mut store, layout, segments, current);
            });
        } else {
            editor(app, &mut ed, &mut store, layout, segments, current);
        }
        let mut lib = ui.new_child(egui::UiBuilder::new().max_rect(library_rect).id_salt("curve-library"));
        lib.set_clip_rect(lib.clip_rect().intersect(library_rect));
        library_proto4(app, &mut lib, &mut store, segments);
    } else {
        // Ultra-narrow panel: stack editor over compact library, scrolling only if needed.
        let layout = EditorLayout::fit(inner.width(), (inner.height() * 0.56).max(168.0));
        if layout.total_height() + 110.0 <= inner.height() {
            let (top, bottom) = inner.split_top_bottom_at_y(inner.top() + layout.total_height());
            let mut ed = ui.new_child(egui::UiBuilder::new().max_rect(top).id_salt("curve-editor"));
            ed.set_clip_rect(ed.clip_rect().intersect(top));
            editor(app, &mut ed, &mut store, layout, segments, current);
            let lib_rect = bottom.with_min_y(bottom.top() + 6.0);
            let mut lib = ui.new_child(egui::UiBuilder::new().max_rect(lib_rect).id_salt("curve-library"));
            lib.set_clip_rect(lib.clip_rect().intersect(lib_rect));
            library_proto4(app, &mut lib, &mut store, segments);
        } else {
            let mut all = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt("curve-all"));
            egui::ScrollArea::vertical().id_salt("curve-all-scroll").auto_shrink([false, false]).show(&mut all, |ui| {
                editor(app, ui, &mut store, layout, segments, current);
                ui.add_space(8.0);
                library_proto4(app, ui, &mut store, segments);
            });
        }
    }
    crate::panel_store::save(ui.ctx(), app.session().prefs_path.as_deref(), "curves.json", store_id(), store);
}

/// Left editor column placed into 3 exact bands (graph card, 1-row `X1 X2 Y1 Y2` coordinates, and
/// Apply + AUTO bar) so the bottom bar never clips and all 4 values always stay side by side.
fn editor(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store, layout: EditorLayout, segments: usize, current: Option<Curve>) {
    let (area, _) = ui.allocate_exact_size(vec2(layout.width, layout.total_height()), Sense::hover());
    let graph_rect = Rect::from_min_size(area.min, vec2(area.width(), layout.graph_height()));
    let coords_rect = Rect::from_min_size(pos2(area.min.x, graph_rect.max.y + layout.gap), vec2(area.width(), layout.coords_h));
    let bar_rect = Rect::from_min_size(pos2(area.min.x, coords_rect.max.y + layout.gap), vec2(area.width(), layout.bar_h));
    let released = graph(app, ui, store, graph_rect, layout, current);
    controls(app, ui, store, coords_rect, bar_rect, layout, segments, released);
}

/// The graph card with floating top-right Mirror (+ Read) buttons, handles and animated motion dot.
/// Returns `true` when a handle drag or mirror changed the curve.
fn graph(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store, area: Rect, layout: EditorLayout, current: Option<Curve>) -> bool {
    let t = app.tokens();
    let mut released = false;
    let side = layout.side;
    let painter = ui.painter_at(area);
    let sq = Rect::from_min_size(pos2(area.center().x - side * 0.5, area.top() + layout.top_pad()), vec2(side, side));
    let at = |x: f32, y: f32| pos2(sq.left() + x * sq.width(), sq.bottom() - y * sq.height());
    let from = |p: Pos2| ((p.x - sq.left()) / sq.width(), (sq.bottom() - p.y) / sq.height());

    painter.rect(area, 8.0, t.control_well, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);

    for i in 0..=4 {
        let f = i as f32 / 4.0;
        let s = Stroke::new(1.0, if i == 0 || i == 4 { t.separator } else { t.separator.gamma_multiply(0.45) });
        painter.line_segment([at(f, 0.0), at(f, 1.0)], s);
        painter.line_segment([at(0.0, f), at(1.0, f)], s);
    }
    painter.line_segment([at(0.0, 0.0), at(1.0, 1.0)], Stroke::new(1.0, t.text_faint.gamma_multiply(0.5)));

    let c = store.curve;
    let pts: Vec<Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|x| at(x, eval(c, x))).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.2, t.accent)));

    // Floating Mirror button pinned top-right above the 0..1 grid (never overlapping the (1,1) anchor)
    let btn = layout.btn_sz;
    let mirror_rect = Rect::from_min_size(pos2(area.right() - btn - 5.0, area.top() + 5.0), vec2(btn, btn));
    let mirror_resp = ui.interact(mirror_rect, ui.scope_id().with("curve-mirror"), Sense::click()).on_hover_text(tl!("Swap the ease-in and ease-out sides"));
    app.auto_mut().add("curves.mirror", mirror_rect, tl!("Mirror"));
    painter.rect(
        mirror_rect,
        5.0,
        if mirror_resp.hovered() { t.hover } else { t.panel_bg },
        Stroke::new(1.0, if mirror_resp.hovered() { t.accent } else { t.separator }),
        egui::StrokeKind::Inside,
    );
    paint_mirror_icon(&painter, mirror_rect, if mirror_resp.hovered() { t.text } else { t.text_dim });
    if mirror_resp.clicked() {
        store.curve = mirror(store.curve);
        released = true;
    }

    // Subtle Read button left of Mirror (loads curve of the selected keyframe segment)
    let read_rect = Rect::from_min_size(pos2(mirror_rect.left() - btn - 4.0, area.top() + 5.0), vec2(btn, btn));
    let read_sense = if current.is_some() { Sense::click() } else { Sense::hover() };
    let read_resp = ui.interact(read_rect, ui.scope_id().with("curve-read"), read_sense).on_hover_text(tl!("Load the curve of the first selected segment"));
    app.auto_mut().add("curves.read", read_rect, tl!("Read"));
    if current.is_some() || read_resp.hovered() {
        let fg = if current.is_some() { if read_resp.hovered() { t.text } else { t.text_dim } } else { t.text_faint.gamma_multiply(0.45) };
        painter.rect(
            read_rect,
            5.0,
            if current.is_some() && read_resp.hovered() { t.hover } else { t.panel_bg.gamma_multiply(if current.is_some() { 1.0 } else { 0.5 }) },
            Stroke::new(1.0, if current.is_some() && read_resp.hovered() { t.accent } else { t.separator.gamma_multiply(0.7) }),
            egui::StrokeKind::Inside,
        );
        let icon_sz = (btn * 0.54).clamp(11.0, 13.0);
        icons::paint(&painter, Rect::from_center_size(read_rect.center(), vec2(icon_sz, icon_sz)), icons::Icon::Reset, fg);
    }
    if read_resp.clicked()
        && let Some(cur) = current
    {
        store.curve = cur;
    }

    let mut handle_active = false;
    for (n, (anchor, hx, hy)) in [(at(0.0, 0.0), 0usize, 1usize), (at(1.0, 1.0), 2, 3)].into_iter().enumerate() {
        let h_pos = at(store.curve[hx], store.curve[hy]);
        painter.line_segment([anchor, h_pos], Stroke::new(1.2, t.text_dim));
        let id = ui.scope_id().with(("curve-handle", n));
        let r = ui.interact(Rect::from_center_size(h_pos, vec2(18.0, 18.0)), id, Sense::drag());
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let (x, y) = from(p);
            store.curve[hx] = (x.clamp(0.0, 1.0) * 100.0).round() / 100.0;
            store.curve[hy] = (y.clamp(-1.0, 2.0) * 100.0).round() / 100.0;
        }
        released |= r.drag_stopped();
        let hot = r.hovered() || r.dragged();
        handle_active |= hot;
        let radius = if layout.compact {
            if hot { 6.5 } else { 5.5 }
        } else if hot {
            7.5
        } else {
            6.5
        };
        painter.circle(h_pos, radius, t.control_well, Stroke::new(2.0, if hot { t.accent_hover } else { t.accent }));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, format!("{} {}", tl!("Handle"), n + 1)));
        app.auto_mut().add(&format!("curves.handle.{}", n + 1), r.rect, &format!("{} {}", tl!("Handle"), n + 1));
    }
    painter.circle_filled(at(0.0, 0.0), 3.0, t.text);
    painter.circle_filled(at(1.0, 1.0), 3.0, t.text);

    // Animate the motion preview ball only while the user interacts with Curves (hovering or dragging handles)
    // so an idle docked Curves panel doesn't force 60fps full-window repaints across heavy timelines.
    let active = ui.rect_contains_pointer(area) || handle_active;
    if active {
        let period = 2.4_f64;
        let phase = (ui.input(|i| i.time) % period / period) as f32;
        let u = ((phase - 0.1) / 0.8).clamp(0.0, 1.0);
        let lane = Rect::from_min_size(pos2(sq.left(), area.bottom() - layout.lane + 5.0), vec2(sq.width(), 4.5));
        painter.rect_filled(lane, 2.25, t.control_surface);
        painter.circle_filled(pos2(lane.left() + u * lane.width(), lane.center().y), 3.0, t.text_faint.gamma_multiply(0.55));
        let eased = eval(store.curve, u).clamp(-0.25, 1.25);
        painter.circle_filled(pos2(lane.left() + eased * lane.width(), lane.center().y), 4.8, t.accent);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    } else {
        let lane = Rect::from_min_size(pos2(sq.left(), area.bottom() - layout.lane + 5.0), vec2(sq.width(), 4.5));
        painter.rect_filled(lane, 2.25, t.control_surface);
        let u = 0.5_f32;
        painter.circle_filled(pos2(lane.left() + u * lane.width(), lane.center().y), 3.0, t.text_faint.gamma_multiply(0.55));
        let eased = eval(store.curve, u).clamp(-0.25, 1.25);
        painter.circle_filled(pos2(lane.left() + eased * lane.width(), lane.center().y), 4.8, t.accent);
    }
    released
}

/// Single-row side-by-side `X1 X2 Y1 Y2` coordinates strictly inside `coords_rect` + Apply / AUTO
/// bar strictly inside `bar_rect` (zero horizontal overflow, zero bottom clipping).
#[allow(clippy::too_many_arguments)]
fn controls(
    app: &mut impl MakuPanelHost,
    ui: &mut egui::Ui,
    store: &mut Store,
    coords_rect: Rect,
    bar: Rect,
    layout: EditorLayout,
    segments: usize,
    mut released: bool,
) {
    let t = app.tokens();
    let col_w = coords_rect.width();
    let compact = layout.compact;
    let p_coords = ui.painter_at(coords_rect);

    // Always 1 row: X1 [..]  X2 [..]  Y1 [..]  Y2 [..], divided into 4 exact non-overflowing slots.
    let fields = [(0usize, "x1", "X1"), (2usize, "x2", "X2"), (1usize, "y1", "Y1"), (3usize, "y2", "Y2")];
    let slot_gap = if col_w < 200.0 { 3.0 } else { 5.0 };
    let slot_w = ((col_w - slot_gap * 3.0) * 0.25).max(32.0);
    let lbl_w = if col_w < 200.0 { 11.5 } else { 13.5 };
    let lbl_size = if col_w < 200.0 { 9.0 } else { 10.0 };
    let val_size = if col_w < 200.0 { 10.0 } else { 11.0 };
    for (k, (idx, id, label)) in fields.into_iter().enumerate() {
        let sx = coords_rect.min.x + k as f32 * (slot_w + slot_gap);
        let slot = Rect::from_min_size(pos2(sx, coords_rect.min.y), vec2(slot_w, coords_rect.height()));
        p_coords.text(pos2(slot.min.x, slot.center().y), Align2::LEFT_CENTER, label, Tokens::ui(lbl_size), t.text_dim);
        let box_rect = Rect::from_min_max(pos2((slot.min.x + lbl_w + 1.5).min(slot.max.x - 16.0), slot.min.y), slot.max);
        let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(box_rect).id_salt(("curve-coord", id)));
        cell.set_clip_rect(cell.clip_rect().intersect(box_rect));
        cell.spacing_mut().interact_size = vec2(0.0, box_rect.height());
        cell.spacing_mut().button_padding = vec2(2.0, 1.0);
        cell.style_mut().override_font_id = Some(Tokens::mono(val_size));
        let range = if idx.is_multiple_of(2) { 0.0..=1.0 } else { -1.0..=2.0 };
        let r = cell.add_sized(box_rect.size(), egui::DragValue::new(&mut store.curve[idx]).range(range).speed(0.005).fixed_decimals(2));
        released |= r.drag_stopped() || r.lost_focus();
        app.auto_mut().add(&format!("curves.value.{id}"), box_rect, label);
    }

    // Bottom bar: Apply / selection prompt on the left + AUTO toggle on the right (exact `bar` rect)
    let p = ui.painter_at(bar);
    let auto_w = if compact { 36.0 } else { 40.0 };
    let apply_rect = Rect::from_min_max(bar.min, pos2((bar.max.x - auto_w).max(bar.min.x + 56.0), bar.max.y));
    let auto_rect = Rect::from_min_max(pos2(apply_rect.max.x, bar.min.y), bar.max);

    let apply_resp = ui.interact(apply_rect, ui.scope_id().with("curve-apply-bar"), if segments > 0 { Sense::click() } else { Sense::hover() });
    let auto_resp = ui.interact(auto_rect, ui.scope_id().with("curve-auto-toggle"), Sense::click()).on_hover_text(tl!("Apply while editing"));

    app.auto_mut().add("curves.apply", apply_rect, tl!("Apply"));
    app.auto_mut().add("curves.liveApply", auto_rect, tl!("Apply while editing"));

    let bg = if segments > 0 && apply_resp.hovered() {
        Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 44)
    } else if segments > 0 {
        Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 26)
    } else {
        t.control_well
    };
    let bd = if segments > 0 { Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 120) } else { t.separator };
    p.rect(bar, 7.0, bg, Stroke::new(1.0, bd), egui::StrokeKind::Inside);

    let label = match segments {
        0 => tl!("Select keyframes in Effect Controls").to_string(),
        1 => tl!("Apply to 1 segment").to_string(),
        n => tlf!("Apply to {n} segments", n = n),
    };
    let text_col = if segments > 0 { t.text } else { t.text_dim };
    let text_area = apply_rect.shrink2(vec2(if compact { 6.0 } else { 9.0 }, 3.0));
    let font = if segments > 0 { Tokens::semibold(if compact { 10.5 } else { 11.5 }) } else { Tokens::ui(if compact { 9.5 } else { 11.0 }) };
    let galley = p.layout(label, font, text_col, text_area.width().max(40.0));
    p.with_clip_rect(text_area).galley(pos2(text_area.left(), text_area.center().y - galley.size().y * 0.5), galley, text_col);

    // Subtle divider between apply text and AUTO toggle
    p.line_segment([pos2(auto_rect.left(), bar.top() + 5.0), pos2(auto_rect.left(), bar.bottom() - 5.0)], Stroke::new(1.0, t.separator.gamma_multiply(0.7)));

    if auto_resp.clicked() {
        store.live = !store.live;
    }
    let chk_sz = if compact { 13.5 } else { 15.0 };
    let chk = Rect::from_center_size(pos2(auto_rect.center().x, auto_rect.top() + if compact { 11.5 } else { 13.0 }), vec2(chk_sz, chk_sz));
    if store.live {
        p.rect_filled(chk, 3.5, t.accent);
        p.line_segment(
            [pos2(chk.left() + 3.0, chk.center().y + 0.5), pos2(chk.center().x - 0.5, chk.bottom() - 3.0)],
            Stroke::new(1.7, Color32::from_rgb(20, 14, 18)),
        );
        p.line_segment(
            [pos2(chk.center().x - 0.5, chk.bottom() - 3.0), pos2(chk.right() - 2.8, chk.top() + 3.0)],
            Stroke::new(1.7, Color32::from_rgb(20, 14, 18)),
        );
    } else {
        p.rect(chk, 3.5, t.panel_bg, Stroke::new(1.2, if auto_resp.hovered() { t.text_dim } else { t.separator }), egui::StrokeKind::Inside);
    }
    p.text(
        pos2(auto_rect.center().x, auto_rect.bottom() - if compact { 7.5 } else { 8.5 }),
        Align2::CENTER_CENTER,
        "AUTO",
        Tokens::semibold(if compact { 8.0 } else { 8.5 }),
        if store.live { t.accent } else { t.text_dim },
    );

    if apply_resp.clicked() || (released && store.live && segments > 0) {
        apply(app, store.curve);
    }
}

fn active_collection_label(store: &Store) -> String {
    match store.collection.as_str() {
        COL_SAVED => format!("{} ({})", tl!("My Curves"), store.saved_in(None).len()),
        COL_FAV => format!("★ {} ({})", tl!("Favorites"), count_favorites(store)),
        COL_ALL => format!("{} ({})", tl!("All Built-in"), FAMILIES.len() * 3),
        other => {
            if let Some(f) = other.strip_prefix(FOLDER_PREFIX) {
                format!("{f} ({})", store.saved_in(Some(f)).len())
            } else if let Some((family, variants)) = FAMILIES.iter().find(|(f, _)| *f == other) {
                format!("{} ({})", crate::t(family), variants.len())
            } else {
                other.to_string()
            }
        }
    }
}

fn save_bar(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store) {
    let t = app.tokens();
    ui.add_space(4.0);
    egui::Frame::NONE.fill(t.control_well).stroke(Stroke::new(1.0, t.separator)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(5, 4)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let hint = match store.active_folder() {
                    Some(f) => tlf!("Save in {folder}…", folder = f),
                    None => tl!("Curve name…").to_string(),
                };
                let n = ui.add(egui::TextEdit::singleline(&mut store.name).hint_text(hint).desired_width((ui.available_width() - 68.0).max(52.0)));
                app.auto_mut().add("curves.presetName", n.rect, tl!("Name"));
                let can = !store.name.trim().is_empty();
                let s = ui.add_enabled(can, egui::Button::new(egui::RichText::new(tl!("Save")).size(10.5)));
                app.auto_mut().add("curves.savePreset", s.rect, tl!("Save Curve"));
                if s.clicked() || (can && n.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    let draft = store.name.clone();
                    store.save_current(&draft);
                }
                if ui.small_button("✕").clicked() {
                    store.save_open = false;
                }
            });
        },
    );
}

fn compact_folder_bar(ui: &mut egui::Ui, store: &mut Store, t: &Tokens) {
    ui.add_space(4.0);
    egui::Frame::NONE.fill(t.control_well).stroke(Stroke::new(1.0, t.separator)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(5, 4)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let r = ui
                    .add(egui::TextEdit::singleline(&mut store.folder_draft).hint_text(tl!("Folder…")).desired_width((ui.available_width() - 64.0).max(48.0)));
                let can = !store.folder_draft.trim().is_empty();
                let add = ui.add_enabled(can, egui::Button::new(egui::RichText::new(tl!("Add")).size(10.5)));
                if add.clicked() || (can && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    let d = store.folder_draft.clone();
                    store.add_folder(&d);
                } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    store.folder_open = false;
                    store.folder_draft.clear();
                }
                if ui.small_button("✕").clicked() {
                    store.folder_open = false;
                    store.folder_draft.clear();
                }
            });
        },
    );
}

/// Compact header for docked/small windows: collection dropdown + `+` save button.
fn compact_library_header(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store) {
    let t = app.tokens();
    let mut delete_folder: Option<String> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let combo_w = (ui.available_width() - 28.0).max(76.0);
        let selected = active_collection_label(store);
        legacy_dropdown::Dropdown::from_id_salt("curve-col-combo").width(combo_w).selected_text(egui::RichText::new(selected).size(11.0)).show_ui(ui, |ui| {
            let saved_cnt = store.saved_in(None).len();
            let fav_cnt = count_favorites(store);
            ui.selectable_value(&mut store.collection, COL_SAVED.to_string(), format!("{} ({saved_cnt})", tl!("My Curves")));
            ui.selectable_value(&mut store.collection, COL_FAV.to_string(), format!("★ {} ({fav_cnt})", tl!("Favorites")));

            let folders = store.folders.clone();
            for f in &folders {
                let key = format!("{FOLDER_PREFIX}{f}");
                let cnt = store.saved_in(Some(f)).len();
                let resp = ui.selectable_value(&mut store.collection, key, format!("📁 {f} ({cnt})"));
                resp.context_menu(|ui| {
                    if ui.button(tl!("Delete folder")).clicked() {
                        delete_folder = Some(f.clone());
                        ui.close();
                    }
                });
            }
            if ui.button(format!("+ {}", tl!("New folder"))).clicked() {
                store.folder_open = true;
                store.save_open = false;
                store.folder_draft.clear();
                ui.close();
            }

            ui.separator();
            ui.selectable_value(&mut store.collection, COL_ALL.to_string(), format!("{} ({})", tl!("All Built-in"), FAMILIES.len() * 3));
            for (family, variants) in FAMILIES {
                ui.selectable_value(&mut store.collection, family.to_string(), format!("{} ({})", crate::t(family), variants.len()));
            }
        });

        let btn = ui
            .add_sized(
                [24.0, 22.0],
                egui::Button::new(egui::RichText::new("+").size(12.5).strong().color(t.accent))
                    .fill(Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 28))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 110))),
            )
            .on_hover_text(tl!("Save here"));
        app.auto_mut().add("curves.toggleSave", btn.rect, tl!("Save here"));
        if btn.clicked() {
            store.save_open = !store.save_open;
            if store.save_open {
                store.folder_open = false;
            }
        }
    });
    if let Some(f) = delete_folder {
        store.delete_folder(&f);
    }
    if store.save_open {
        save_bar(app, ui, store);
    } else if store.folder_open {
        compact_folder_bar(ui, store, &t);
    }
}

/// Prototype 4 right-hand Curve Library: shows the full collection sidebar rail beside the
/// thumbnail grid when wide, and folds the rail into a compact collection dropdown when docked
/// in a smaller panel so curves, collections, folders, favorites and Save stay visible at once.
fn library_proto4(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store, segments: usize) {
    let t = app.tokens();
    let wide = ui.available_width() >= WIDE_LIBRARY_RAIL;

    if !wide {
        compact_library_header(app, ui, store);
        ui.add_space(5.0);
        curve_grid(app, ui, store, segments, true);
        return;
    }

    // Wide header row: "Collections" + "+ Save here" button
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tl!("Collections")).color(t.text_dim).size(11.5).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save_lbl = format!("+ {}", tl!("Save here"));
            let btn = ui.add(
                egui::Button::new(egui::RichText::new(save_lbl).size(11.0).color(t.accent))
                    .fill(Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 28))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 110))),
            );
            app.auto_mut().add("curves.toggleSave", btn.rect, tl!("Save here"));
            if btn.clicked() {
                store.save_open = !store.save_open;
            }
        });
    });

    if store.save_open {
        save_bar(app, ui, store);
    }

    ui.add_space(6.0);

    // Split body: Left collection rail + Right curve grid
    let avail = ui.available_rect_before_wrap();
    let rail_w = (avail.width() * 0.40).clamp(118.0, 144.0);
    let body_h = avail.height().max(120.0);
    let rail_rect = Rect::from_min_size(avail.min, vec2(rail_w, body_h));
    let grid_rect = Rect::from_min_max(pos2((rail_rect.max.x + 8.0).min(avail.max.x), avail.min.y), pos2(avail.max.x, avail.min.y + body_h));

    let mut rail_ui = ui.new_child(egui::UiBuilder::new().max_rect(rail_rect).id_salt("curve-col-rail"));
    rail_ui.set_clip_rect(rail_ui.clip_rect().intersect(rail_rect));
    collection_rail(app, &mut rail_ui, store);

    let mut grid_ui = ui.new_child(egui::UiBuilder::new().max_rect(grid_rect).id_salt("curve-col-grid"));
    grid_ui.set_clip_rect(grid_ui.clip_rect().intersect(grid_rect));
    curve_grid(app, &mut grid_ui, store, segments, false);
}

/// Lay out a single line of text with clean `…` truncation when wider than `max_width`.
fn layout_truncated(painter: &egui::Painter, text: String, font_id: egui::FontId, color: Color32, max_width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font_id, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(8.0));
    painter.layout_job(job)
}

fn collection_rail(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store) {
    let t = app.tokens();
    egui::Frame::NONE.fill(t.control_well).stroke(Stroke::new(1.0, t.separator)).corner_radius(7.0).inner_margin(egui::Margin::same(5)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("curve-rail-scroll").auto_shrink([false, false]).show(ui, |ui| {
            let mut delete_folder: Option<String> = None;
            let saved_root_count = store.saved_in(None).len();
            let fav_count = count_favorites(store);

            collection_row(ui, app, store, &t, COL_SAVED, tl!("My Curves"), saved_root_count, false);
            collection_row(ui, app, store, &t, COL_FAV, &format!("★ {}", tl!("Favorites")), fav_count, false);

            let folders = store.folders.clone();
            for f in &folders {
                let key = format!("{FOLDER_PREFIX}{f}");
                let cnt = store.saved_in(Some(f)).len();
                let resp = collection_row(ui, app, store, &t, &key, f, cnt, true);
                resp.context_menu(|ui| {
                    if ui.button(tl!("Delete folder")).clicked() {
                        delete_folder = Some(f.clone());
                        ui.close();
                    }
                });
            }
            if let Some(f) = delete_folder {
                store.delete_folder(&f);
            }

            // "+ New folder" button or inline folder input
            ui.add_space(2.0);
            if store.folder_open {
                let r = ui.add(egui::TextEdit::singleline(&mut store.folder_draft).hint_text(tl!("Folder…")).desired_width(ui.available_width()));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) && !store.folder_draft.trim().is_empty() {
                    let d = store.folder_draft.clone();
                    store.add_folder(&d);
                } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    store.folder_open = false;
                    store.folder_draft.clear();
                }
            } else {
                let add_lbl = format!("+ {}", tl!("New folder"));
                let btn = ui.add_sized([ui.available_width(), 20.0], egui::Button::new(egui::RichText::new(add_lbl).size(10.0).color(t.text_dim)).frame(false));
                if btn.clicked() {
                    store.folder_open = true;
                    store.folder_draft.clear();
                }
            }

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            collection_row(ui, app, store, &t, COL_ALL, tl!("All Built-in"), FAMILIES.len() * 3, false);
            for (family, variants) in FAMILIES {
                collection_row(ui, app, store, &t, family, crate::t(family), variants.len(), false);
            }
        });
    });
}

fn curve_grid(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, store: &mut Store, segments: usize, compact: bool) {
    let t = app.tokens();
    let mut pick: Option<(Curve, bool)> = None;
    let mut toggle_fav: Option<String> = None;
    let mut remove_saved: Option<String> = None;
    let mut move_saved: Option<(String, Option<String>)> = None;

    egui::ScrollArea::vertical().id_salt("curve-grid-scroll").auto_shrink([false, false]).show(ui, |ui| {
        let cards = visible_cards(store);
        if cards.is_empty() {
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                let msg = if store.collection == COL_FAV { tl!("No favorite curves yet") } else { tl!("No saved curves here yet") };
                ui.label(egui::RichText::new(msg).color(t.text_dim).size(11.0));
                ui.add_space(6.0);
                if store.collection != COL_FAV && ui.button(format!("+ {}", tl!("Save Curve"))).clicked() {
                    store.save_open = true;
                    store.folder_open = false;
                }
            });
            return;
        }

        let grid_w = ui.available_width().max(110.0);
        let cols = if grid_w >= 260.0 {
            3
        } else if grid_w >= 116.0 {
            2
        } else {
            1
        };
        let spacing = if compact { 5.0 } else { 7.0 };
        let card_w = ((grid_w - spacing * (cols as f32 - 1.0)) / cols as f32).max(52.0);
        let card_h = if compact { 54.0 } else { 62.0 };
        let label_h = if compact { 15.0 } else { 17.0 };

        for chunk in cards.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                for card in chunk {
                    let (resp, painter) = ui.allocate_painter(vec2(card_w, card_h), Sense::click());
                    let r = resp.rect;
                    let on = same_curve(store.curve, card.curve);
                    let is_fav = store.is_favorite(&card.key);
                    let bg = if on {
                        Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 24)
                    } else if resp.hovered() {
                        t.hover
                    } else {
                        t.control_well
                    };
                    painter.rect(r, 6.0, bg, Stroke::new(1.0, if on { t.accent } else { t.separator }), egui::StrokeKind::Inside);

                    let thumb_rect = Rect::from_min_max(r.min + vec2(2.0, 2.0), pos2(r.max.x - 2.0, r.max.y - label_h));
                    thumb(&painter, thumb_rect, card.curve, if on { t.accent } else { t.text }, t.text_faint.gamma_multiply(0.4));

                    // Curve name centered cleanly along the bottom of the card with ellipsis if long
                    let name_rect = Rect::from_min_max(pos2(r.min.x + 4.0, r.max.y - label_h), pos2(r.max.x - 4.0, r.max.y - 2.0));
                    let name_col = if on { t.accent } else { t.text_dim };
                    let g = layout_truncated(&painter, card.label.clone(), Tokens::ui(if compact { 9.5 } else { 10.0 }), name_col, name_rect.width());
                    let gx = (name_rect.center().x - g.size().x * 0.5).max(name_rect.left());
                    painter.with_clip_rect(name_rect).galley(pos2(gx, name_rect.center().y - g.size().y * 0.5), g, name_col);

                    // Star favorite indicator / toggle top-right
                    let star_rect = Rect::from_min_size(pos2(r.max.x - 16.0, r.min.y + 2.0), vec2(14.0, 14.0));
                    let star_resp = ui.interact(star_rect, ui.scope_id().with(("curve-star", &card.key)), Sense::click());
                    if is_fav || resp.hovered() || star_resp.hovered() {
                        let star_col = if is_fav {
                            t.accent
                        } else if star_resp.hovered() {
                            t.text
                        } else {
                            t.text_faint
                        };
                        painter.text(star_rect.center(), Align2::CENTER_CENTER, if is_fav { "★" } else { "☆" }, Tokens::ui(10.0), star_col);
                    }
                    if star_resp.clicked() {
                        toggle_fav = Some(card.key.clone());
                    }

                    if resp.has_focus() {
                        painter.rect_stroke(r, 6.0, Stroke::new(1.5, t.focus), egui::StrokeKind::Inside);
                    }
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &card.tooltip));
                    if ui.is_rect_visible(r) {
                        app.auto_mut().add(&format!("curves.preset.{}", card.key), r, &card.tooltip);
                    }

                    let resp = resp.on_hover_text(tlf!("{name} — double-click applies", name = card.tooltip));
                    if resp.clicked() && !star_resp.clicked() {
                        pick = Some((card.curve, false));
                    }
                    if resp.double_clicked() {
                        pick = Some((card.curve, true));
                    }

                    let folders = store.folders.clone();
                    resp.context_menu(|ui| {
                        let fav_lbl = if is_fav { tl!("Remove from Favorites") } else { tl!("Add to Favorites") };
                        if ui.button(fav_lbl).clicked() {
                            toggle_fav = Some(card.key.clone());
                            ui.close();
                        }
                        if let Some(saved_name) = &card.saved_name {
                            if !folders.is_empty() {
                                ui.menu_button(tl!("Move to folder"), |ui| {
                                    if ui.button(tl!("My Curves")).clicked() {
                                        move_saved = Some((saved_name.clone(), None));
                                        ui.close();
                                    }
                                    for f in &folders {
                                        if ui.button(f).clicked() {
                                            move_saved = Some((saved_name.clone(), Some(f.clone())));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                            if ui.button(tl!("Delete")).clicked() {
                                remove_saved = Some(saved_name.clone());
                                ui.close();
                            }
                        }
                    });
                }
            });
            ui.add_space(spacing);
        }
    });

    if let Some(key) = toggle_fav {
        store.toggle_favorite(&key);
    }
    if let Some(name) = remove_saved {
        store.delete_saved(&name);
    }
    if let Some((name, dest)) = move_saved {
        match dest {
            Some(f) => {
                store.saved_folders.insert(name, f);
            }
            None => {
                store.saved_folders.remove(&name);
            }
        }
    }
    if let Some((c, now)) = pick {
        store.curve = c;
        if (now || store.live) && segments > 0 {
            apply(app, c);
        }
    }
}

struct LibraryCard {
    key: String,
    label: String,
    tooltip: String,
    curve: Curve,
    saved_name: Option<String>,
}

fn short_variant(variant: &str) -> &str {
    match variant {
        "Ease In" => "In",
        "Ease Out" => "Out",
        "Ease In-Out" => "In-Out",
        other => other,
    }
}

fn count_favorites(store: &Store) -> usize {
    let mut n = 0;
    for (name, _) in &store.saved {
        if store.is_favorite(&format!("saved.{name}")) {
            n += 1;
        }
    }
    for (family, variants) in FAMILIES {
        for (variant, _) in variants {
            if store.is_favorite(&format!("{family} {variant}")) {
                n += 1;
            }
        }
    }
    n
}

fn visible_cards(store: &Store) -> Vec<LibraryCard> {
    let mut out = Vec::new();
    match store.collection.as_str() {
        COL_SAVED => {
            for (name, c) in store.saved_in(None) {
                out.push(LibraryCard { key: format!("saved.{name}"), label: name.clone(), tooltip: name.clone(), curve: c, saved_name: Some(name) });
            }
        }
        COL_FAV => {
            for (name, c) in &store.saved {
                let key = format!("saved.{name}");
                if store.is_favorite(&key) {
                    out.push(LibraryCard { key, label: name.clone(), tooltip: name.clone(), curve: *c, saved_name: Some(name.clone()) });
                }
            }
            for (family, variants) in FAMILIES {
                for (variant, c) in variants {
                    let key = format!("{family} {variant}");
                    if store.is_favorite(&key) {
                        let label = format!("{} {}", crate::t(family), crate::t(short_variant(variant)));
                        let tooltip = format!("{} {}", crate::t(family), crate::t(variant));
                        out.push(LibraryCard { key, label, tooltip, curve: c, saved_name: None });
                    }
                }
            }
        }
        COL_ALL => {
            for (family, variants) in FAMILIES {
                for (variant, c) in variants {
                    let key = format!("{family} {variant}");
                    let label = format!("{} {}", crate::t(family), crate::t(short_variant(variant)));
                    let tooltip = format!("{} {}", crate::t(family), crate::t(variant));
                    out.push(LibraryCard { key, label, tooltip, curve: c, saved_name: None });
                }
            }
        }
        other => {
            if let Some(folder) = other.strip_prefix(FOLDER_PREFIX) {
                for (name, c) in store.saved_in(Some(folder)) {
                    out.push(LibraryCard { key: format!("saved.{name}"), label: name.clone(), tooltip: name.clone(), curve: c, saved_name: Some(name) });
                }
            } else if let Some((family, variants)) = FAMILIES.iter().find(|(f, _)| *f == other) {
                for (variant, c) in *variants {
                    let key = format!("{family} {variant}");
                    let label = crate::t(short_variant(variant)).to_string();
                    let tooltip = crate::t(variant).to_string();
                    out.push(LibraryCard { key, label, tooltip, curve: c, saved_name: None });
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn collection_row(
    ui: &mut egui::Ui,
    app: &mut impl MakuPanelHost,
    store: &mut Store,
    t: &Tokens,
    key: &str,
    label: &str,
    count: usize,
    is_folder: bool,
) -> egui::Response {
    let w = ui.available_width().max(60.0);
    let (resp, p) = ui.allocate_painter(vec2(w, 22.0), Sense::click());
    let r = resp.rect;
    let active = store.collection == key;
    if active {
        p.rect_filled(r, 5.0, Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 38));
    } else if resp.hovered() {
        p.rect_filled(r, 5.0, t.hover);
    }
    let fg = if active {
        t.accent
    } else if resp.hovered() {
        t.text
    } else {
        t.text_dim
    };
    let count_str = count.to_string();
    let cnt_r = p.text(pos2(r.max.x - 6.0, r.center().y), Align2::RIGHT_CENTER, count_str, Tokens::mono(9.5), t.text_faint);
    let mut lx = r.min.x + 6.0;
    if is_folder {
        icons::paint(&p, Rect::from_center_size(pos2(lx + 5.0, r.center().y), vec2(10.0, 10.0)), icons::Icon::Folder, fg);
        lx += 14.0;
    }
    let clip = Rect::from_min_max(pos2(lx, r.min.y), pos2((cnt_r.min.x - 4.0).max(lx), r.max.y));
    let font = if active { Tokens::semibold(10.5) } else { Tokens::ui(10.5) };
    let g = layout_truncated(&p, label.to_string(), font, fg, clip.width());
    p.with_clip_rect(clip).galley(pos2(lx, r.center().y - g.size().y * 0.5), g, fg);
    if ui.is_rect_visible(r) {
        app.auto_mut().add(&format!("curves.collection.{key}"), r, label);
    }
    if resp.clicked() {
        store.collection = key.to_string();
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestHost {
        session: filmcraft_engine::Session,
        tokens: Tokens,
        auto: filmcraft_ui_theme::automation::Registry,
        status: String,
        keyframes: Vec<KeyframeRef>,
    }

    impl Default for TestHost {
        fn default() -> Self {
            Self {
                session: filmcraft_engine::Session::default(),
                tokens: Tokens::for_kind(filmcraft_ui_theme::theme::ThemeKind::Dark),
                auto: Default::default(),
                status: String::new(),
                keyframes: Vec::new(),
            }
        }
    }

    impl MakuPanelHost for TestHost {
        fn session(&self) -> &filmcraft_engine::Session {
            &self.session
        }
        fn session_mut(&mut self) -> &mut filmcraft_engine::Session {
            &mut self.session
        }
        fn tokens(&self) -> Tokens {
            self.tokens
        }
        fn auto_mut(&mut self) -> &mut filmcraft_ui_theme::automation::Registry {
            &mut self.auto
        }
        fn set_status(&mut self, status: String) {
            self.status = status;
        }
        fn keyframe_selection(&self) -> &[KeyframeRef] {
            &self.keyframes
        }
        fn invoke_menu(&mut self, _ctx: &egui::Context, _id: &str, _params: serde_json::Value) -> Result<serde_json::Value, String> {
            Ok(serde_json::Value::Null)
        }
        fn open_settings(&mut self, _page: &str) {}
        fn open_url(&mut self, _ctx: &egui::Context, _url: &str) {}
        fn open_path(&mut self, _ctx: &egui::Context, _path: &std::path::Path) -> Result<(), String> {
            Ok(())
        }
        fn run_heavy_status(
            &mut self,
            _id: &str,
            _params: serde_json::Value,
            _on_done: Box<dyn FnOnce(&Result<serde_json::Value, String>) -> String>,
        ) -> Result<serde_json::Value, String> {
            Ok(serde_json::Value::Null)
        }
    }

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

    #[test]
    fn folders_saved_curves_and_favorites_stay_consistent() {
        let mut s = Store::default();
        s.add_folder("Texto");
        assert_eq!(s.collection, "folder:Texto");
        s.curve = [0.2, 1.3, 0.5, 1.0];
        s.save_current("Pop");
        assert_eq!(s.saved_in(Some("Texto")).len(), 1);
        assert_eq!(s.saved_in(None).len(), 0);
        s.toggle_favorite("saved.Pop");
        s.toggle_favorite("Basic Ease In-Out");
        assert_eq!(count_favorites(&s), 2);
        // Deleting a folder moves its curves back to My Curves instead of losing them.
        s.delete_folder("Texto");
        assert_eq!(s.collection, COL_SAVED);
        assert_eq!(s.saved_in(None).len(), 1);
        s.delete_saved("Pop");
        assert_eq!(count_favorites(&s), 1);
    }

    #[test]
    fn compact_docked_layout_fits_without_clipping() {
        // Typical docked panel (~385x290 inner 369x278 -> left editor ~185x278)
        let docked = EditorLayout::fit(185.0, 278.0);
        assert!(docked.compact);
        assert!(docked.side >= 130.0, "graph side too small: {}", docked.side);
        assert!(docked.total_height() <= 278.5, "clipped height: {}", docked.total_height());
        assert!(docked.top_pad() >= docked.btn_sz + 14.0, "floating buttons overlap curve anchor");

        // Medium panel (~540x430 inner 524x418 -> left editor ~220x418)
        let medium = EditorLayout::fit(220.0, 418.0);
        assert!(medium.total_height() <= 418.5, "clipped height: {}", medium.total_height());

        // Tighter docked panel (~320x240 inner 304x228 -> left editor ~168x228)
        let tight = EditorLayout::fit(168.0, 228.0);
        assert!(tight.side >= 90.0, "graph side too small: {}", tight.side);
        assert!(tight.total_height() <= 228.5, "clipped height: {}", tight.total_height());

        // Wide panel (editor ~264x360)
        let wide = EditorLayout::fit(264.0, 360.0);
        assert!(!wide.compact);
        assert!(wide.total_height() <= 360.5, "clipped height: {}", wide.total_height());
    }

    #[test]
    fn rendered_widgets_stay_inside_panel_rect_across_sizes() {
        for (w, h) in [(320.0_f32, 240.0_f32), (385.0, 290.0), (490.0, 380.0), (540.0, 430.0), (660.0, 400.0)] {
            let ctx = egui::Context::default();
            let mut app = TestHost::default();
            let panel = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h));
            let raw = egui::RawInput { screen_rect: Some(panel), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                app.auto.begin_frame();
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                    show(&mut app, ui, panel);
                });
            });
            out.textures_delta.clear();
            for id in ["curves.mirror", "curves.value.x1", "curves.value.x2", "curves.value.y1", "curves.value.y2", "curves.apply", "curves.liveApply"] {
                let Some(el) = app.auto.find_current(id) else {
                    panic!("missing {id} at {w}x{h}");
                };
                let [x, y, ew, eh] = el.rect;
                assert!(x >= 7.5 && y >= 5.5 && x + ew <= w - 7.5 && y + eh <= h - 5.5, "{id} clipped at {w}x{h}: rect={:?}", el.rect);
            }
            // All 4 coordinates must stay side-by-side on one single row.
            let coords: Vec<[f32; 4]> =
                ["curves.value.x1", "curves.value.x2", "curves.value.y1", "curves.value.y2"].iter().map(|id| app.auto.find_current(id).unwrap().rect).collect();
            for pair in coords.windows(2) {
                assert!((pair[0][1] - pair[1][1]).abs() < 0.5, "coordinates not on one row at {w}x{h}: {coords:?}");
                assert!(pair[0][0] + pair[0][2] <= pair[1][0] + 0.5, "coordinates overlapped at {w}x{h}: {coords:?}");
            }
            // Also verify AUTO toggle never overlaps the library cards/collections on the right.
            let auto_el = app.auto.find_current("curves.liveApply").unwrap();
            let preset_el = app.auto.find_current("curves.preset.Basic Ease In").unwrap();
            assert!(
                auto_el.rect[0] + auto_el.rect[2] <= preset_el.rect[0] + 0.5,
                "AUTO bar {:?} overlapped preset {:?} at {w}x{h}",
                auto_el.rect,
                preset_el.rect
            );
        }
    }
}
