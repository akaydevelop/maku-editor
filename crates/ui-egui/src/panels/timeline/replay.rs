//! Mod: while a sequence plays and nothing but the playhead changes, the Timeline repeats its last drawing instead of
//! laying out every track and clip again (well over 100 ms a pass on a long sequence with thousands of cuts). Paused,
//! it repeats the drawing as it was while the playhead stays put, so work in other panels (the curve editor, a
//! drag in Effect Controls) does not pay for a full Timeline pass on every frame.
//!
//! A full pass records what the Timeline painted on its layer. A later pass replays it when the drawing could only
//! differ by the playhead: same sequence revision, selection, view, size, theme and tool, no input anywhere in the
//! window, the pointer away from the Timeline, no menu, drag or gesture, every thumbnail loaded, and the playhead still
//! in view. The replay moves the shapes drawn in the playhead's colour at its old x (the line over the tracks and the
//! ruler's head) to its new x, and lays the timecode readout out again with the new time. What arrives meanwhile
//! (waveforms, duplicate markers, thumbnails, render bars) forces a full pass, and one still runs at least every
//! `REFRESH` for anything nothing reports.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::epaint::{ClippedShape, ColorMode, Shape};
use egui::{Color32, LayerId, Pos2, Rect};
use web_time::{Duration, Instant};

use crate::FilmcraftApp;

/// The longest a replay may stand in for the full pass. A full pass on a long sequence costs several frames, so a
/// short limit shows as a regular stutter in playback.
const REFRESH: Duration = Duration::from_secs(10);

/// How far from the playhead's x a shape in its colour may stand and still be the playhead's (the ruler's head is wider
/// than the line).
const NEAR: f32 = 14.0;

/// The recorded drawing of the last full pass.
#[derive(Default)]
pub struct Replay {
    last: Option<Recorded>,
}

struct Recorded {
    key: u64,
    layer: LayerId,
    /// Everything but the playhead and the readout, tessellated once: a replay only copies the triangles.
    still: Vec<ClippedShape>,
    /// The shapes drawn in the playhead's colour at its x, painted over the rest.
    moving: Vec<ClippedShape>,
    /// The timecode readout; `None` in a paused drawing, which keeps it among the still shapes.
    readout: Option<(Rect, egui::epaint::TextShape)>,
    /// Drawn during playback; a paused drawing is replayed only as it was, with the playhead where it was then.
    playing: bool,
    playhead: filmcraft_time::Tick,
    /// The pointer was away from the Timeline when this was drawn.
    pointer_away: bool,
    playhead_x: f32,
    lane_left: f32,
    lane_right: f32,
    format: craft::timeline::TimeFormat,
    at: Instant,
}

/// What the pass about to start is recording.
pub(super) struct Recording {
    layer: LayerId,
    from: usize,
}

impl Replay {
    /// Forget the drawing: the next pass is a full one.
    pub fn clear(&mut self) {
        self.last = None;
    }
}

/// Everything besides the playhead that the Timeline's drawing depends on, hashed.
fn key(app: &FilmcraftApp, ui: &egui::Ui, rect: Rect) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let ctx = ui.ctx();
    for v in [rect.min.x, rect.min.y, rect.max.x, rect.max.y, ctx.pixels_per_point()] {
        v.to_bits().hash(&mut h);
    }
    // The look: craft's resolved token set key and egui's style visuals, hashed directly.
    craft::ui::runtime::env::Env::of(ui).tokens.key().hash(&mut h);
    let style = ctx.global_style();
    let v = &style.visuals;
    (
        v.dark_mode,
        v.override_text_color,
        v.weak_text_alpha.to_bits(),
        v.weak_text_color,
        v.hyperlink_color,
        v.faint_bg_color,
        v.extreme_bg_color,
        v.window_fill,
        v.panel_fill,
    )
        .hash(&mut h);
    (
        v.selection.bg_fill,
        v.selection.stroke.color,
        v.selection.stroke.width.to_bits(),
        v.text_cursor.stroke.color,
        v.text_cursor.stroke.width.to_bits(),
        v.widgets.noninteractive.bg_fill,
        v.widgets.noninteractive.fg_stroke.color,
        v.widgets.inactive.bg_fill,
        v.widgets.active.bg_fill,
    )
        .hash(&mut h);
    // The panel's own colours, which a focus change fades (the dock's dimming of unfocused panels).
    app.tokens.hash_into(&mut h);
    // Render bars and waveform caches: a render in progress shows its own, a finished one adds previews,
    // and newly arrived overview peaks or zoomed detail PCM windows redraw the clips right away.
    match &app.holds.render_bar {
        None => 0usize.hash(&mut h),
        Some(spans) => {
            1u8.hash(&mut h);
            spans.len().hash(&mut h);
            for span in spans {
                (span.start.0, span.end.0, std::mem::discriminant(&span.state)).hash(&mut h);
            }
        }
    }
    app.session.previews.count().hash(&mut h);
    app.tl.peaks.revision().hash(&mut h);
    (Arc::as_ptr(&app.session.project) as usize).hash(&mut h);
    app.session.revision.hash(&mut h);
    app.session.state.active_sequence.map(|id| id.0).hash(&mut h);
    app.session.state.selection.len().hash(&mut h);
    for clip in &app.session.state.selection {
        clip.0.hash(&mut h);
    }
    app.session.state.caption_selection.len().hash(&mut h);
    for clip in &app.session.state.caption_selection {
        clip.0.hash(&mut h);
    }
    app.session.state.transition_selection.len().hash(&mut h);
    for trn in &app.session.state.transition_selection {
        trn.0.hash(&mut h);
    }
    app.session.state.edit_points.len().hash(&mut h);
    for ep in &app.session.state.edit_points {
        (ep.clip.0, ep.out, std::mem::discriminant(&ep.kind)).hash(&mut h);
    }
    app.session.state.gap_selection.map(|g| (g.track.0, g.range.start.0, g.range.duration.0)).hash(&mut h);
    (
        app.session.state.snapping,
        app.session.state.linked_selection,
        app.session.state.sequences_as_clips,
        app.session.state.show_duplicate_frame_markers,
        app.session.state.show_through_edits,
        app.ui.extras.dynamic_waveforms,
        app.session.prefs.timeline.auto_scroll.as_str(),
        app.session.prefs.trim.selection_tool_roll_ripple,
    )
        .hash(&mut h);
    std::mem::discriminant(&app.ui.tool).hash(&mut h);
    // The view, the track heights and the header width, as the session saves them.
    let tv = &app.ui.timeline;
    (
        tv.time.start.0,
        tv.time.points_per_second.to_bits(),
        tv.v_scroll.to_bits(),
        tv.a_scroll.to_bits(),
        tv.split.to_bits(),
        tv.video_track_h.to_bits(),
        tv.audio_track_h.to_bits(),
        tv.header_w.to_bits(),
    )
        .hash(&mut h);
    (tv.show_thumbnails, tv.thumbnail_mode, tv.show_waveforms, tv.show_video_names, tv.show_audio_names, tv.follow).hash(&mut h);
    tv.track_lanes.hash(&mut h);
    tv.track_heights.len().hash(&mut h);
    for (k, v) in &tv.track_heights {
        (k, v.to_bits()).hash(&mut h);
    }
    // The tessellated text reads the font atlas at its size then.
    ctx.fonts(|fonts| fonts.font_image_size()).hash(&mut h);
    h.finish()
}

/// Whether anything this pass could reach the Timeline: input anywhere in the window, the pointer over it, a drag.
fn quiet(app: &FilmcraftApp, ui: &egui::Ui, rect: Rect) -> bool {
    let ctx = ui.ctx();
    // Mod (Maku): a pointer that only moves elsewhere in the window is no input for the Timeline (its recorded drawing was
    // made with the pointer away too), so moving the mouse over other panels keeps the replay instead of forcing a full pass.
    let input_quiet = ctx.input(|i| {
        i.events.iter().all(|event| match event {
            egui::Event::PointerMoved(at) => !rect.contains(*at),
            egui::Event::MouseMoved(_) => true,
            _ => false,
        }) && i.smooth_scroll_delta == egui::Vec2::ZERO
            && !i.pointer.any_down()
            && !i.pointer.any_released()
            && i.pointer.hover_pos().is_none_or(|p| !rect.contains(p))
    });
    input_quiet
        && !egui::DragAndDrop::has_any_payload(ctx)
        && app.tl.preview.tip().is_none()
        && app.tl.preview.new_tracks().is_empty()
        && !app.tl.menus.is_open()
        && !app.tl.sweep.active()
        && !app.tl.thumbs.pending(&app.frames)
        && !app.tl.peaks.busy()
        && !app.tl.duplicates.busy()
        // An open accessibility tree is built every pass: replaying would drop the Timeline's nodes from it.
        && ctx.accesskit_node_builder(ui.scope_id(), |_| ()).is_none()
}

/// Replays the last drawing with the playhead moved, when nothing else can have changed. `false`: run the full pass.
pub(super) fn try_replay(app: &FilmcraftApp, ui: &egui::Ui, rect: Rect) -> bool {
    if std::env::var_os("MAKU_NO_TIMELINE_REPLAY").is_some() {
        return false;
    }
    let Some(last) = &app.tl.replay.last else { return false };
    let playing = app.playback.playing;
    if last.playing != playing
        || !last.pointer_away
        || last.at.elapsed() >= REFRESH
        || last.layer != ui.layer_id()
        || !quiet(app, ui, rect)
        || last.key != key(app, ui, rect)
    {
        return false;
    }
    let playhead = app.shown_playhead();
    if !playing {
        // Paused, the drawing is the same only with the playhead where it was.
        if playhead != last.playhead {
            return false;
        }
        ui.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(last.layer);
            for clipped in &last.still {
                list.add(clipped.clip_rect, clipped.shape.clone());
            }
        });
        return true;
    }
    let Some(readout_was) = &last.readout else { return false };
    let Some(axis) = &app.tl.axis else { return false };
    let x = axis.x_of(playhead, last.lane_left);
    // Out of view the full pass pages the view along (follow), and the line is not drawn.
    if !(x >= last.lane_left && x <= last.lane_right) {
        return false;
    }
    let ctx = ui.ctx();
    let ppp = ctx.pixels_per_point();
    let dx = ((x - last.playhead_x) * ppp).round() / ppp;
    // The readout's new text, laid out as the old one was.
    let (readout_clip, old_readout) = readout_was;
    let text = craft::timeline::timecode::format_time(playhead, &last.format);
    let readout = if old_readout.galley.text() == text {
        None
    } else {
        let mut job = (*old_readout.galley.job).clone();
        let [section] = job.sections.as_mut_slice() else { return false };
        section.byte_range = egui::text::ByteIndex(0)..egui::text::ByteIndex(text.len());
        job.text = text;
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        let mut shape = old_readout.clone();
        shape.galley = galley;
        Some(shape)
    };
    let readout = readout.unwrap_or_else(|| old_readout.clone());
    ctx.graphics_mut(|graphics| {
        let list = graphics.entry(last.layer);
        for clipped in &last.still {
            list.add(clipped.clip_rect, clipped.shape.clone());
        }
        for clipped in &last.moving {
            let mut shape = clipped.shape.clone();
            shape.translate(egui::vec2(dx, 0.0));
            list.add(clipped.clip_rect, shape);
        }
        list.add(*readout_clip, Shape::Text(readout));
    });
    true
}

/// Starts recording the pass's drawing.
pub(super) fn record(ui: &egui::Ui) -> Recording {
    let layer = ui.layer_id();
    let from = ui.ctx().graphics_mut(|graphics| graphics.entry(layer).next_idx().0);
    Recording { layer, from }
}

/// Keeps the pass's drawing for replays.
pub(super) fn finish(app: &mut FilmcraftApp, ui: &egui::Ui, rect: Rect, recording: Recording, format: craft::timeline::TimeFormat) {
    app.tl.replay.last = None;
    if std::env::var_os("MAKU_NO_TIMELINE_REPLAY").is_some() {
        return;
    }
    if !app.playback.playing {
        keep_paused(app, ui, rect, recording, format);
        return;
    }
    let (Some(axis), Some(lane_left)) = (&app.tl.axis, app.tl.rows.first().map(|row| row.lane_left)) else { return };
    let lane_right = app.tl.rows.iter().map(|row| row.visible.right()).fold(f32::MIN, f32::max);
    let playhead = app.shown_playhead();
    let playhead_x = axis.x_of(playhead, lane_left);
    if !(playhead_x >= lane_left && playhead_x <= lane_right) {
        return;
    }
    let mut shapes = Vec::new();
    let whole = ui.ctx().graphics(|graphics| {
        if let Some(list) = graphics.get(recording.layer) {
            for clipped in list.all_entries().skip(recording.from) {
                // A shape moved after tessellation (an animated area) cannot be replayed as it was.
                if clipped.transform_after_tessellation != egui::emath::TSTransform::IDENTITY {
                    return false;
                }
                flatten(clipped, clipped.shape.clone(), &mut shapes);
            }
        }
        true
    });
    if !whole {
        return;
    }
    // The playhead's line: a vertical line at its x, the tallest there. Its colour finds the ruler's head as well.
    let line = shapes.iter().filter_map(|clipped| vertical_at(&clipped.shape, playhead_x)).max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((height, color)) = line else { return };
    if height < rect.height() * 0.25 {
        return;
    }
    let moving: Vec<usize> = shapes
        .iter()
        .enumerate()
        .filter(|(_, clipped)| {
            let bounds = clipped.shape.visual_bounding_rect();
            bounds.is_finite() && bounds.width() <= 2.0 * NEAR && (bounds.center().x - playhead_x).abs() <= NEAR && colors(&clipped.shape).contains(&color)
        })
        .map(|(at, _)| at)
        .collect();
    // The readout shows the playhead's time: the one text that does.
    let text = craft::timeline::timecode::format_time(playhead, &format);
    let mut readouts = shapes.iter().enumerate().filter(|(_, clipped)| matches!(&clipped.shape, Shape::Text(t) if t.galley.text() == text));
    let (Some((readout_at, _)), None) = (readouts.next(), readouts.next()) else { return };
    let Shape::Text(readout) = shapes[readout_at].shape.clone() else { return };
    let readout = (shapes[readout_at].clip_rect, readout);
    let (mut still, mut moved) = (Vec::with_capacity(shapes.len()), Vec::with_capacity(moving.len()));
    for (at, clipped) in shapes.into_iter().enumerate() {
        if at == readout_at {
            continue;
        }
        if moving.binary_search(&at).is_ok() { moved.push(clipped) } else { still.push(clipped) }
    }
    let ctx = ui.ctx();
    let still = tessellated(ctx, still);
    app.tl.replay.last = Some(Recorded {
        key: key(app, ui, rect),
        layer: recording.layer,
        still,
        moving: moved,
        readout: Some(readout),
        playing: true,
        playhead,
        pointer_away: ctx.input(|i| i.pointer.hover_pos().is_none_or(|p| !rect.contains(p))),
        playhead_x,
        lane_left,
        lane_right,
        format,
        at: Instant::now(),
    });
}

/// Keeps a paused pass's drawing whole: replayed only while the playhead stays where it is, nothing in it moves.
fn keep_paused(app: &mut FilmcraftApp, ui: &egui::Ui, rect: Rect, recording: Recording, format: craft::timeline::TimeFormat) {
    let mut shapes = Vec::new();
    let whole = ui.ctx().graphics(|graphics| {
        if let Some(list) = graphics.get(recording.layer) {
            for clipped in list.all_entries().skip(recording.from) {
                if clipped.transform_after_tessellation != egui::emath::TSTransform::IDENTITY {
                    return false;
                }
                flatten(clipped, clipped.shape.clone(), &mut shapes);
            }
        }
        true
    });
    if !whole {
        return;
    }
    let ctx = ui.ctx();
    let still = tessellated(ctx, shapes);
    app.tl.replay.last = Some(Recorded {
        key: key(app, ui, rect),
        layer: recording.layer,
        still,
        moving: Vec::new(),
        readout: None,
        playing: false,
        playhead: app.shown_playhead(),
        pointer_away: ctx.input(|i| i.pointer.hover_pos().is_none_or(|p| !rect.contains(p))),
        playhead_x: 0.0,
        lane_left: 0.0,
        lane_right: 0.0,
        format,
        at: Instant::now(),
    });
}

/// Triangles once: each primitive keeps its clip rect and texture.
pub(crate) fn tessellated(ctx: &egui::Context, shapes: Vec<ClippedShape>) -> Vec<ClippedShape> {
    ctx.tessellate(shapes, ctx.pixels_per_point())
        .into_iter()
        .map(|primitive| {
            let shape = match primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => Shape::mesh(mesh),
                egui::epaint::Primitive::Callback(callback) => Shape::Callback(callback),
            };
            ClippedShape { clip_rect: primitive.clip_rect, shape, transform_after_tessellation: egui::emath::TSTransform::IDENTITY }
        })
        .collect()
}

pub(crate) fn flatten(of: &ClippedShape, shape: Shape, out: &mut Vec<ClippedShape>) {
    match shape {
        Shape::Vec(shapes) => shapes.into_iter().for_each(|shape| flatten(of, shape, out)),
        Shape::Noop => {}
        shape => out.push(ClippedShape { shape, ..of.clone() }),
    }
}

/// A vertical line at `x`: its height and colour.
fn vertical_at(shape: &Shape, x: f32) -> Option<(f32, Color32)> {
    let near = |a: Pos2, b: Pos2| (a.x - x).abs() <= 1.0 && (b.x - x).abs() <= 1.0;
    match shape {
        Shape::LineSegment { points: [a, b], stroke } if near(*a, *b) => Some(((a.y - b.y).abs(), stroke.color)),
        Shape::Path(path) if path.points.len() == 2 && near(path.points[0], path.points[1]) => match path.stroke.color {
            ColorMode::Solid(color) => Some(((path.points[0].y - path.points[1].y).abs(), color)),
            ColorMode::UV(_) => None,
        },
        _ => None,
    }
}

/// The colours a shape paints in.
fn colors(shape: &Shape) -> Vec<Color32> {
    match shape {
        Shape::LineSegment { stroke, .. } => vec![stroke.color],
        Shape::Path(path) => {
            let mut out = vec![path.fill];
            if let ColorMode::Solid(color) = path.stroke.color {
                out.push(color);
            }
            out
        }
        Shape::Rect(rect) => vec![rect.fill, rect.stroke.color],
        Shape::Circle(circle) => vec![circle.fill, circle.stroke.color],
        Shape::Mesh(mesh) => mesh.vertices.first().map(|v| v.color).into_iter().collect(),
        _ => Vec::new(),
    }
}
