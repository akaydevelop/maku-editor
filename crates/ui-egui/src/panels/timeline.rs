//! The Timeline panel host.
//!
//! The panel itself is the framework's `Timeline`; this module maps the app's sequence, saved view
//! values and settings onto it each pass and applies the edits it reports, as engine commands.

use craft::behavior::columns::ColumnWidth;
use craft::timeline::FollowMode;
use craft::timeline::ui::LabelPalette;
use craft::timeline::ui::ruler::SplitMarks as UiSplitMarks;
use craft::timeline::ui::ruler::{RenderBarState, RenderSpan};
use craft::timeline::ui::stack;
use craft::timeline::ui::view::WheelScroll;
use craft::timeline::ui::{Timeline, TimelineTool};
use egui::Rect;
use filmcraft_project::{ItemId, Label, Sequence};
use filmcraft_time::TimeRange;

use crate::FilmcraftApp;
use crate::panels::labels;
use crate::state::Tool;

mod clips;
mod drops;
mod edits;
mod empty;
pub(super) mod lines;
mod menus;
pub(super) mod model;
mod preview;
mod probe;
pub(crate) mod replay;
use maku_ui_timeline as sweep;
mod toolbar;
mod waveforms;

#[cfg(test)]
pub(crate) use menus::{CLIP_MENU, EDIT_POINT_TYPES};
pub(crate) use probe::{hit_json, locate};
pub(crate) use waveforms::request_peaks;

/// Waveform peaks are kept per audio stream: (item, index into the media's `audio_streams`).
pub type PeakKey = (ItemId, usize);

/// Session state of the Timeline.
#[derive(Default)]
pub struct TlState {
    /// Retain only the last sequence's render spans, without keeping the project alive.
    bar_project: std::sync::Weak<filmcraft_project::Project>,
    bar: craft_preview_policy::snapshot::Snapshot<(ItemId, u64), filmcraft_engine::previews::BarSpan>,
    /// The active sequence's clip metadata and lazily sampled volume lines.
    clip_index: std::cell::RefCell<Option<std::sync::Arc<model::ClipIndex>>>,
    /// The cached waveform peaks.
    pub peaks: waveforms::PeakCache,
    /// The Duplicate Frame Markers.
    pub duplicates: clips::DuplicateCache,
    /// The thumbnail tiles the clip painter wants and the textures `clips::pump` uploaded for them.
    pub thumbs: clips::ThumbWants,
    /// The live gesture preview.
    pub preview: preview::Preview,
    /// The open Timeline menu.
    pub menus: menus::TimelineMenus,
    /// Last frame's rows, for the control channel's point queries.
    pub rows: Vec<craft::timeline::ui::TimelineRow>,
    /// Last frame's time axis.
    pub axis: Option<craft::timeline::ui::TimeAxis>,
    /// Last frame's edge zones, `None` before the first shown pass.
    pub zones: Option<craft::timeline::EdgeZones>,
    /// The sequence the cached rows, axis and zones lay out.
    pub laid_out: Option<ItemId>,
    /// Mod: the marquee a drag from the empty room under or over the tracks sweeps.
    pub sweep: sweep::Sweep,
    /// Mod: the last drawing, which passes during playback repeat with the playhead moved (`replay`).
    pub replay: replay::Replay,
    /// The image sequence length of the numbered still being dragged.
    pub(crate) sequence_probe: Option<drops::SequenceProbe>,
    /// The OS files of the current drag whose older probe was dropped, so each is probed anew.
    pub(crate) drag_probed: std::collections::BTreeSet<String>,
}

impl TlState {
    /// Forget cached waveform peaks, duplicate markers and wanted thumbnails: they are keyed by item id, and ids repeat
    /// across projects (opening another project would otherwise show the old project's).
    pub fn reset_media_caches(&mut self) {
        self.bar.clear();
        *self.clip_index.get_mut() = None;
        self.peaks.clear();
        self.duplicates.clear();
        self.thumbs.clear();
        self.replay.clear();
    }

    /// Whether the cached rows, axis and zones lay out `sequence`: after a switch to another sequence
    /// they hold the old one's tracks and time mapping until the Timeline is shown again.
    pub fn lays_out(&self, sequence: Option<ItemId>) -> bool {
        sequence.is_some() && self.laid_out == sequence
    }
}

/// Each native viewport begins its own pass. Claim header/lane Shift+wheel gestures in the viewport
/// that drew the rows, before the framework routes them to the scrolling panes.
/// Mod: Shift+wheel over headers resizes only that track; over lanes resizes that half's kind.
#[derive(Default)]
pub(crate) struct HeaderWheel {
    last: Option<(egui::ViewportId, u64, egui::LayerId, ItemId)>,
    area: Option<Rect>,
    headers: Vec<(Rect, filmcraft_project::TrackId, craft::timeline::TrackKind)>,
    lanes: Vec<(Rect, craft::timeline::TrackKind)>,
    pointer: Option<egui::Pos2>,
    pending: Vec<(Option<filmcraft_project::TrackId>, craft::timeline::TrackKind, f32)>,
}

impl egui::Plugin for HeaderWheel {
    fn debug_name(&self) -> &'static str {
        "filmcraft.timeline.header_wheel"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        use egui::{Event, MouseWheelUnit};
        let ctx = ui.ctx();
        let Some((viewport, frame, layer, _)) = self.last else { return };
        if viewport != ctx.viewport_id() {
            return;
        }
        self.pending.clear();
        if frame + 1 != ctx.cumulative_frame_nr()
            || !ctx.input(|i| i.focused && i.raw.events.iter().any(|e| matches!(e, Event::MouseWheel { modifiers, .. } if modifiers.shift_only())))
        {
            return;
        }
        let mut pointer = self.pointer;
        let mut consumed = false;
        let mut events = ctx.input_mut(|i| std::mem::take(&mut i.raw.events));
        events.retain(|event| {
            let (unit, delta) = match event {
                Event::PointerMoved(p) => {
                    pointer = Some(*p);
                    return true;
                }
                Event::PointerGone => {
                    pointer = None;
                    return true;
                }
                Event::MouseWheel { unit, delta, modifiers, .. } if modifiers.shift_only() => (*unit, *delta),
                _ => return true,
            };

            let Some(p) = pointer.filter(|p| ctx.layer_id_at(*p) == Some(layer)) else { return true };
            // Some devices deliver Shift + a vertical wheel as a horizontal delta.
            let amount = if delta.y != 0.0 { delta.y } else { delta.x };
            let lines = match unit {
                MouseWheelUnit::Point => amount / 40.0,
                MouseWheelUnit::Line => amount,
                MouseWheelUnit::Page => amount * 5.0,
            };
            if !lines.is_finite() || lines == 0.0 {
                return true;
            }
            if let Some(&(_, track, kind)) = self.headers.iter().find(|(r, _, _)| r.contains(p)) {
                self.pending.push((Some(track), kind, lines));
                consumed = true;
                return false;
            }
            if let Some(&(_, kind)) = self.lanes.iter().find(|(r, _)| r.contains(p)) {
                self.pending.push((None, kind, lines));
                consumed = true;
                return false;
            }
            if self.area.is_some_and(|area| area.contains(p))
                && let Some(&(_, kind)) = self.lanes.iter().min_by(|(a, _), (b, _)| (a.center().y - p.y).abs().total_cmp(&(b.center().y - p.y).abs()))
            {
                self.pending.push((None, kind, lines));
                consumed = true;
                return false;
            }
            true
        });
        ctx.input_mut(|i| {
            i.raw.events = events;
            if consumed {
                i.events.retain(|e| !matches!(e, Event::MouseWheel { modifiers, .. } if modifiers.shift_only()));
                i.smooth_scroll_delta = egui::Vec2::ZERO;
            }
        });
    }
}

impl HeaderWheel {
    fn apply(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context, seq_id: ItemId, seq: &Sequence) -> bool {
        use super::keyboard::HEIGHT_STEP;
        use filmcraft_project::TrackKind;
        if !self.last.is_some_and(|(v, _, _, id)| v == ctx.viewport_id() && id == seq_id) || app.control_input_only {
            return false;
        }
        let kind_of = |k: craft::timeline::TrackKind| match k {
            craft::timeline::TrackKind::Video => Some(TrackKind::Video),
            craft::timeline::TrackKind::Audio => Some(TrackKind::Audio),
            _ => None,
        };
        let mut applied = false;
        for (track, ckind, lines) in self.pending.drain(..) {
            let Some(kind) = kind_of(ckind) else { continue };
            let delta = HEIGHT_STEP * lines;
            match track {
                Some(tid) => app.ui.timeline.adjust_track_height(tid, kind, delta),
                None => app.ui.timeline.adjust_kind_heights(seq, kind, delta),
            }
            applied = true;
            ctx.request_repaint();
        }
        applied
    }
}

/// The framework tool for the app's tool; the monitor-only tools press as the Selection tool.
pub(super) fn timeline_tool(tool: Tool) -> TimelineTool {
    match tool {
        Tool::TrackSelectForward => TimelineTool::TrackSelectForward,
        Tool::TrackSelectBackward => TimelineTool::TrackSelectBackward,
        Tool::Ripple => TimelineTool::Ripple,
        Tool::Rolling => TimelineTool::Rolling,
        Tool::RateStretch => TimelineTool::RateStretch,
        Tool::Remix => TimelineTool::Remix,
        Tool::Razor => TimelineTool::Razor,
        Tool::Slip => TimelineTool::Slip,
        Tool::Slide => TimelineTool::Slide,
        Tool::Pen => TimelineTool::Pen,
        Tool::Hand => TimelineTool::Hand,
        Tool::Zoom => TimelineTool::Zoom,
        _ => TimelineTool::Selection,
    }
}

/// The user's label colours in `Label::ALL` order, which tracks and clips tint with.
fn label_palette(app: &FilmcraftApp) -> LabelPalette {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let prefs = &app.session.prefs.labels;
    LabelPalette::new(std::array::from_fn(|i| {
        let c = labels::rgba(prefs, Label::ALL[i], None);
        egui::Color32::from_rgb(byte(c.r), byte(c.g), byte(c.b))
    }))
}

/// The first clip into a sequence that was fitted while empty fits it again, unless the zoom was
/// changed in between; any other change of the zoom, or content, ends the wait.
fn refit_after_first_clip(v: &mut crate::state::TimelineView, empty: bool) {
    if let Some(fitted) = v.fit_empty
        && (!empty || v.time.points_per_second != fitted)
    {
        v.fit_requested |= v.time.points_per_second == fitted;
        v.fit_empty = None;
    }
}

/// The work area bar's tooltip: its start, end and duration in the sequence's time display, as production's said.
fn work_area_tip(seq: &Sequence) -> String {
    let Some(area) = seq.work_area else { return tl!("Work Area Bar").into() };
    let settings = &seq.settings;
    let fmt = |tick| filmcraft_time::format_time(tick, settings.frame_rate, settings.drop_frame, settings.display, 48000);
    [tlf!("Start: {tc}", tc = fmt(area.start)), tlf!("End: {tc}", tc = fmt(area.end())), tlf!("Duration: {tc}", tc = fmt(area.duration))].join("\n")
}

/// The render bar under the ruler: the engine's render state of each stretch of `seq` (or the one a control hold
/// set), green for a rendered preview, yellow for one that should play in real time and red for one that needs
/// rendering. A stretch that plays natively draws nothing.
fn render_bar(app: &mut FilmcraftApp, seq: ItemId) -> Vec<RenderSpan> {
    use filmcraft_engine::previews::BarState;
    let project = &app.session.project;
    let owner = std::sync::Arc::downgrade(project);
    if !app.tl.bar_project.ptr_eq(&owner) {
        app.tl.bar.clear();
        app.tl.bar_project = owner;
    }
    let previews = &app.session.previews;
    let revision = previews.generation.load(std::sync::atomic::Ordering::Acquire);
    let bar = match &app.holds.render_bar {
        Some(held) => std::sync::Arc::from(held.as_slice()),
        None => app.tl.bar.read((seq, revision), || previews.bar(project, seq)),
    };
    bar.iter()
        .filter_map(|span| {
            let (state, tooltip) = match span.state {
                BarState::None => return None,
                BarState::Yellow => (RenderBarState::RealTime, tl!("Unrendered: should play back in real time")),
                BarState::Red => (RenderBarState::NeedsRender, tl!("Unrendered: render to play back in real time")),
                BarState::Green => (RenderBarState::Rendered, tl!("Rendered preview")),
            };
            (span.end > span.start).then(|| RenderSpan::new(TimeRange::new(span.start, span.end - span.start), state, tooltip))
        })
        .collect()
}

/// Mod: Shift + wheel resizes tracks (the wheel is taken from craft, which would scroll with it): over a track header
/// only that track, over the lanes every video or every audio track, by the half under the pointer.
fn shift_wheel_resizes_tracks(app: &mut FilmcraftApp, ui: &egui::Ui, rect: Rect, seq: &Sequence) {
    use craft::timeline::TrackKind as CKind;
    use filmcraft_project::{TrackId, TrackKind};
    let Some(p) = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p)) else { return };
    let rows = &app.tl.rows;
    let Some(lane_left) = rows.first().map(|row| row.lane_left) else { return };
    let line = ui.ctx().options(|o| o.input_options.line_scroll_speed);
    let delta = ui.ctx().input_mut(|input| {
        let mut delta = 0.0;
        let page = input.viewport_rect().height();
        input.events.retain(|event| match event {
            egui::Event::MouseWheel { unit, delta: d, modifiers, .. } if modifiers.shift && !modifiers.command && !modifiers.alt => {
                // Some drivers turn Shift + vertical wheel into a sideways one: take whichever axis moved.
                let d = if d.y.abs() >= d.x.abs() { d.y } else { d.x };
                // A mouse reports whole lines (1 per notch): in points, as egui scrolls, so a notch is a visible step.
                delta += match unit {
                    egui::MouseWheelUnit::Point => d,
                    egui::MouseWheelUnit::Line => d * line,
                    egui::MouseWheelUnit::Page => d * page,
                };
                false
            }
            _ => true,
        });
        // egui sums the wheel before the app runs: take the consumed motion out of it too, or the view scrolls.
        if delta != 0.0 {
            input.smooth_scroll_delta = egui::Vec2::ZERO;
        }
        delta
    });
    if delta == 0.0 {
        return;
    }
    let step = delta * 0.25;
    let under = rows.iter().find(|row| row.visible.contains(p));
    let kind_of = |kind: CKind| match kind {
        CKind::Video => Some(TrackKind::Video),
        CKind::Audio => Some(TrackKind::Audio),
        _ => None,
    };
    if p.x < lane_left {
        if let Some(row) = under
            && let Some(kind) = kind_of(row.kind)
        {
            app.ui.timeline.adjust_track_height(TrackId(row.track.0), kind, step);
        }
        return;
    }
    // In the lanes: the half by the nearest row, so the empty room above or below a half counts as that half.
    let nearest = under.or_else(|| {
        rows.iter().filter(|row| row.visible.height() > 0.0).min_by(|a, b| {
            let gap = |row: &&craft::timeline::ui::TimelineRow| (row.visible.center().y - p.y).abs();
            gap(a).total_cmp(&gap(b))
        })
    });
    if let Some(kind) = nearest.and_then(|row| kind_of(row.kind)) {
        app.ui.timeline.adjust_kind_heights(seq, kind, step);
    }
}

/// Draw the Timeline over `rect` and apply what the user did. With no (or a damaged) active
/// sequence it shows the empty state.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let ctx = ui.ctx().clone();
    // Mod: during playback, the last drawing with the playhead moved, when nothing else can have changed.
    // Mod: counted for perf.stats
    app.ui_timings.accesskit = ctx.accesskit_node_builder(ui.scope_id(), |_| ()).is_some();
    if replay::try_replay(app, ui, rect) {
        app.ui_timings.timeline_replays += 1;
        return;
    }
    app.ui_timings.timeline_full += 1;
    clips::pump(app, &ctx);
    drops::pump_probes(app, &ctx);
    // The project snapshot is an `Arc` clone: the sequence stays readable while commands mutate the session.
    let project = app.session.project.clone();
    app.tl.preview.keep_for(app.session.state.active_sequence);
    let Some((seq_id, seq)) = app.session.state.active_sequence.and_then(|id| Some((id, project.sequence(id)?))) else {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| empty::show(app, ui));
        return;
    };
    let wheel_input = ctx.plugin_or_default::<HeaderWheel>();
    let wheel_handled = wheel_input.lock().apply(app, &ctx, seq_id, seq);
    refit_after_first_clip(&mut app.ui.timeline, seq.duration().seconds() <= 0.0);
    if !wheel_handled {
        shift_wheel_resizes_tracks(app, ui, rect, seq);
    }
    let recording = replay::record(ui);
    let tip = app.tl.preview.tip();
    let palette = label_palette(app);
    let render_bar = render_bar(app, seq_id);
    let storage = model::Storage::new(app, seq);
    let (output, (view, v_scroll, a_scroll)) = {
        let shared: &FilmcraftApp = app;
        let duplicates = shared.tl.duplicates.markers(shared, &ctx);
        let paint_shared = clips::PaintShared { palette: &palette, duplicates: &duplicates };
        let mut model = model::SequenceModel::new(shared, seq, &storage);
        let tv = &shared.ui.timeline;
        let prefs = &shared.session.prefs;
        let follow = match prefs.timeline.auto_scroll.as_str() {
            _ if !tv.follow => FollowMode::None,
            "noScroll" => FollowMode::None,
            "smoothScroll" => FollowMode::Center,
            _ => FollowMode::Page,
        };
        // Mod: the wheel and Ctrl + wheel move the Timeline sideways, Alt + wheel zooms.
        let wheel = WheelScroll::TimeAndCmd;
        let mut split = UiSplitMarks::default();
        (split.video_in, split.video_out) = (seq.split.video_in, seq.split.video_out);
        (split.audio_in, split.audio_out) = (seq.split.audio_in, seq.split.audio_out);
        let nest_on = !shared.session.state.sequences_as_clips;
        let caption_count = seq.caption_tracks.len();
        let show_captions = tv.show_captions;
        // A sequence with no saved view is fitted when it is first shown.
        let fit = tv.fit_requested;
        let output = craft::ui::runtime::env::with_env(
            ui,
            |scope| {
                scope.values.set(palette.clone());
                // Tracks scrolled under the ruler or over the Mix row show a thin line and the slightest shade at that
                // edge, so the clips there stay clear.
                scope.values.set(craft::ui::style::ScrollFades::Slight);
            },
            |ui| {
                let timeline = Timeline::new(tl!("Timeline"), &mut model)
                    .automation_key("timeline")
                    .fit(fit)
                    // The ids scripts read a track's lock, output and mute switches by (timeline.track.V1.locked).
                    .switch_parts([(stack::LOCK, "locked"), (stack::OUTPUT, "enabled"), (stack::MUTE, "muted")])
                    .tool(timeline_tool(shared.ui.tool))
                    .snap(shared.session.state.snapping)
                    .linked_selection(shared.session.state.linked_selection)
                    .no_modifier_trims(prefs.trim.selection_tool_roll_ripple)
                    .follow(follow, shared.playback.playing)
                    .header_width(ColumnWidth::Fixed(tv.header_w))
                    .divider(tv.split)
                    .content(move |cx, face, visible, info| clips::paint(shared, cx, face, visible, info, &paint_shared))
                    .wheel_scroll(wheel)
                    .toolbar_lead(move |ui: &mut egui::Ui| {
                        let mut lead = vec![toolbar::nest(ui, nest_on)];
                        if caption_count > 0 {
                            lead.push(toolbar::captions(ui, show_captions, caption_count));
                        }
                        lead
                    })
                    .split_marks(split)
                    .render_bar(&render_bar)
                    .work_area_tooltip(work_area_tip(seq))
                    .gesture_bands(drops::move_bands(shared.tl.preview.new_tracks()))
                    .drops::<crate::drag::DragPayload>(drops::rule(shared))
                    .drops::<craft::ui::runtime::drag::OsFiles>(drops::files_rule(shared));
                match tip {
                    Some(tip) => timeline.drag_tip(tip),
                    None => timeline,
                }
                .show_at(ui, rect)
            },
        );
        (output, model.finish())
    };
    let tv = &mut app.ui.timeline;
    (tv.time, tv.v_scroll, tv.a_scroll) = (view, v_scroll, a_scroll);

    let response = output.response;
    if output.axis.is_some() {
        let tv = &mut app.ui.timeline;
        if tv.fit_requested {
            // An empty sequence fits its 1 s minimum: remember that zoom, so its first clip fits again.
            tv.fit_empty = (seq.duration().seconds() <= 0.0).then_some(tv.time.points_per_second);
        }
        app.ui.timeline.fit_requested = false;
        let mut wheel = wheel_input.lock();
        wheel.pending.clear();
        wheel.last = (!app.control_input_only).then_some((ctx.viewport_id(), ctx.cumulative_frame_nr(), ui.layer_id(), seq_id));
        wheel.pointer = ctx.pointer_hover_pos();
        let clip = rect.intersect(ui.clip_rect());
        wheel.area = clip.is_positive().then_some(clip);
        wheel.headers.clear();
        wheel.lanes.clear();
        for row in &output.rows {
            if !matches!(row.kind, craft::timeline::TrackKind::Video | craft::timeline::TrackKind::Audio) {
                continue;
            }
            let vis = row.visible.intersect(clip);
            let mut header = vis;
            header.max.x = header.max.x.min(row.lane_left);
            if header.is_positive() {
                wheel.headers.push((header, filmcraft_project::TrackId(row.track.0), row.kind));
            }
            let mut lane = vis;
            lane.min.x = lane.min.x.max(row.lane_left);
            if lane.is_positive() {
                wheel.lanes.push((lane, row.kind));
            }
        }
        app.tl.rows = output.rows;
        app.tl.axis = output.axis;
        app.tl.zones = Some(output.zones);
        app.tl.laid_out = Some(seq_id);
    }
    if let Some(toolbar) = &output.toolbar {
        toolbar::after(app, ui.ctx(), toolbar);
        toolbar::settings(app, ui, &toolbar.settings);
    }
    if let Some(error) = &output.timecode_error {
        app.ui.status = craft::ui::runtime::env::Env::of(ui).words::<craft::timeline::ui::TimecodeWords>().message(error);
    }
    edits::apply(app, &ctx, output.edits);
    // Mod: craft starts a marquee only on a track row; a drag from the empty room sweeps one too.
    let sweeps = !matches!(app.ui.tool, Tool::Razor | Tool::Hand | Tool::Zoom | Tool::Pen | Tool::TrackSelectForward | Tool::TrackSelectBackward);
    let needs_selection = sweeps && ctx.input(|i| i.pointer.primary_pressed());
    let selection: Vec<u64> = if needs_selection { app.session.state.selection.iter().map(|c| c.0).collect() } else { Vec::new() };
    let tl = &mut app.tl;
    if let Some(change) = sweep::run(&mut tl.sweep, ui, rect, seq, (&tl.rows, tl.axis.as_ref()), &selection, sweeps) {
        edits::select(app, &change, false);
    }
    track_separators(ui, rect, &app.tl.rows);
    selected_outlines(app, ui, rect, seq);
    if let Some(time) = output.toolbar.as_ref().and_then(|toolbar| menus::time_field(ui, response.rect, toolbar)) {
        super::time_display::menu(app, ui, &time, "timeline.timecode");
    }
    menus::show(app, ui, &response);
    let settings = &seq.settings;
    let format = craft::timeline::TimeFormat::timecode(settings.frame_rate).drop_frame(settings.drop_frame).display(settings.display);
    replay::finish(app, ui, rect, recording, format);
}

fn draw_clip_outline(
    ui: &egui::Ui,
    rect: Rect,
    axis: &craft::timeline::ui::TimeAxis,
    row: &craft::timeline::ui::TimelineRow,
    span: TimeRange,
    stroke: egui::Stroke,
    (square_start, square_end): (bool, bool),
) {
    let lane = Rect::from_min_max(egui::pos2(row.lane_left, row.rect.top()), row.rect.max);
    let (x0, x1) = (axis.x_of(span.start, row.lane_left), axis.x_of(span.end(), row.lane_left));
    let body = Rect::from_min_max(egui::pos2(x0, lane.top()), egui::pos2(x1, lane.bottom())).intersect(lane);
    if body.width() > 0.0 {
        // Mod: the outline traces the body craft paints, inside its 1 px breathing gap and 3 px corners, so it never
        // squares off a rounded clip. The gap is at a clip's end only: its start stays flush. A side that meets another
        // clip or the lane's edge is square.
        let corners = craft::timeline::ui::clip_corners(square_start || body.left() <= lane.left() + 0.5, square_end || body.right() >= lane.right() - 0.5);
        let paint = |v: f32, lo: f32, hi: f32, plus: bool| -> f32 {
            let inward = if plus { v > lo + 0.5 } else { v < hi - 0.5 };
            if inward { v + if plus { craft::timeline::ui::CLIP_INSET } else { -craft::timeline::ui::CLIP_INSET } } else { v }
        };
        let body = Rect::from_min_max(
            egui::pos2(body.left(), paint(body.top(), lane.top(), lane.bottom(), true)),
            egui::pos2(paint(body.right(), lane.left(), lane.right(), false), paint(body.bottom(), lane.top(), lane.bottom(), false)),
        );
        let painter = ui.painter().with_clip_rect(row.visible.intersect(rect).intersect(lane));
        painter.rect_stroke(body, corners, stroke, egui::StrokeKind::Inside);
    }
}

/// Mod: a selected clip outlined in near-white, as Maku always drew it: craft's video look strokes it in
/// `text.on_strong`, which Maku sets to the dark ink on its pink, so the outline is painted over again, inside the
/// clip's edge at the same width.
fn selected_outlines(app: &FilmcraftApp, ui: &egui::Ui, rect: Rect, seq: &Sequence) {
    let (Some(axis), selection) = (app.tl.axis.as_ref(), &app.session.state.selection) else { return };
    if selection.is_empty() {
        return;
    }
    let rows_by_track: std::collections::HashMap<u64, &craft::timeline::ui::TimelineRow> =
        app.tl.rows.iter().filter(|row| row.visible.height() > 0.0).map(|row| (row.track.0, row)).collect();
    if rows_by_track.is_empty() {
        return;
    }
    let selected: std::collections::HashSet<filmcraft_project::ClipId> = selection.iter().copied().collect();
    let env = craft::ui::runtime::env::Env::of(ui);
    let tokens = env.tokens.tokens();
    // Maku's selected clip: a near-white frame (craft's `text.on_strong` is Maku's dark ink on the pink).
    let stroke = egui::Stroke::new(tokens.stroke.thick, egui::Color32::from_gray(0xeb));
    let preview = &app.tl.preview;
    let running = preview.is_running();
    for tr in seq.all_tracks() {
        if !running && !rows_by_track.contains_key(&tr.id.0) {
            continue;
        }
        for item in &tr.items {
            if !selected.contains(&item.id) {
                continue;
            }
            // Where a running gesture shows the clip; a trim's delta reshapes it in ways only craft knows, so its outline
            // stays craft's until the gesture ends.
            let (start, duration, track) = match preview.span(item.id) {
                Some((start, duration, track)) => (start, duration, track.unwrap_or(tr.id)),
                None if running && preview.delta(item.id).is_some() => continue,
                None => (item.start, item.duration, tr.id),
            };
            if let Some(row) = rows_by_track.get(&track.0) {
                // Mod: square on a side that meets another clip, as craft paints the clip under the outline.
                let span = TimeRange::new(start, duration);
                let others = seq.all_tracks().filter(|other| other.id == track).flat_map(|other| other.items.iter()).filter(|o| o.id != item.id);
                let (mut square_start, mut square_end) = (false, false);
                for other in others {
                    let other = TimeRange::new(other.start, other.duration);
                    square_start |= other.end() == span.start;
                    square_end |= other.start == span.end();
                }
                draw_clip_outline(ui, rect, axis, row, span, stroke, (square_start, square_end));
            }
        }
    }
}

/// Mod: a hairline in `line.divider` between the tracks, across the headers and the lanes (craft draws none).
fn track_separators(ui: &egui::Ui, rect: Rect, rows: &[craft::timeline::ui::TimelineRow]) {
    let env = craft::ui::runtime::env::Env::of(ui);
    let color = egui::Color32::from(craft::theme::color::Srgba::from(env.tokens.tokens().color.line.divider));
    let painter = ui.painter().with_clip_rect(rect);
    let stroke = egui::Stroke::new(1.0, color);
    let px = 1.0 / ui.ctx().pixels_per_point();
    for row in rows.iter().filter(|row| row.visible.height() > 0.0) {
        for y in [row.rect.top(), row.rect.bottom()] {
            if y >= row.visible.top() - 0.5 && y <= row.visible.bottom() + 0.5 {
                // Snapped to a physical pixel so the line stays one crisp pixel at any scale.
                let y = (y / px).round() * px - px * 0.5;
                // Mod: the rule stops at the lane's end, so it never crosses the docked scroll bar.
                painter.hline(row.rect.left()..=row.lane_right.min(row.rect.right()), y, stroke);
            }
        }
    }
}
