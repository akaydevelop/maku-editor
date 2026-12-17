//! Mod: a drag from the Timeline's empty room, above or below the tracks where no row is, sweeps a marquee. craft's
//! lanes only start one on a track row, so a sweep that begins under the last track did nothing.
//!
//! The press must land on craft's own empty-room part (`headerRoom`), so the ruler, the pane divider, the scrollbars
//! and the header column keep their drags. Shift adds to the selection the sweep started from; Esc restores it.

use craft::behavior::SelectionChange;
use craft::timeline::ClipId;
use craft::timeline::ui::{TimeAxis, TimelineRow};
use egui::{Color32, LayerId, Order, Pos2, Rect, Stroke, StrokeKind};
use filmcraft_project::{Sequence, TrackId};

/// The pointer travel before a press in the empty room becomes a sweep.
const START_DISTANCE: f32 = 4.0;

/// A sweep under way, from its press to its release.
#[derive(Default)]
pub struct Sweep {
    origin: Option<Pos2>,
    /// The selection when the press went down, for Shift and Esc.
    base: Vec<u64>,
    add: bool,
    active: bool,
    /// The selection the sweep last sent, so it sends only changes.
    sent: Option<Vec<u64>>,
}

impl Sweep {
    /// Mod: whether a sweep is pressed or running (`replay` then draws in full).
    pub fn active(&self) -> bool {
        self.origin.is_some() || self.active
    }
}

/// Whether `at` is on craft's empty room in the time area (not the header column's).
fn in_time_room(ctx: &egui::Context, at: Pos2, rows: &[TimelineRow]) -> bool {
    let lane_left = rows.iter().map(|row| row.lane_left).fold(f32::INFINITY, f32::min);
    if !lane_left.is_finite() || at.x < lane_left || rows.iter().any(|row| row.visible.contains(at)) {
        return false;
    }
    craft::ui::runtime::pointer::shapes_at(ctx, at).iter().any(|(_, part)| part.is_some_and(|part| part.key.name() == "headerRoom"))
}

/// The clips of `seq` the rect `area` touches on the rows it crosses.
fn swept(seq: &Sequence, rows: &[TimelineRow], axis: &TimeAxis, area: Rect) -> Vec<u64> {
    let mut hits = Vec::new();
    for row in rows {
        if row.visible.height() <= 0.0 || row.visible.bottom() < area.top() || row.visible.top() > area.bottom() {
            continue;
        }
        let Some(track) = seq.track(TrackId(row.track.0)) else { continue };
        for item in &track.items {
            let (x0, x1) = (axis.x_of(item.start, row.lane_left), axis.x_of(item.start + item.duration, row.lane_left));
            if x1 >= area.left() && x0 <= area.right() {
                hits.push(item.id.0);
            }
        }
    }
    hits
}

/// Runs the sweep for this pass over the Timeline in `rect` and paints it; returns the selection change it asks for.
pub fn run(
    sweep: &mut Sweep,
    ui: &egui::Ui,
    rect: Rect,
    seq: &Sequence,
    (rows, axis): (&[TimelineRow], Option<&TimeAxis>),
    selection: &[u64],
    sweeps: bool,
) -> Option<SelectionChange<ClipId>> {
    let ctx = ui.ctx();
    let (pressed, down, released, origin, pos, shift, escape) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.pointer.press_origin(),
            i.pointer.interact_pos(),
            i.modifiers.shift,
            i.key_pressed(egui::Key::Escape),
        )
    });
    if pressed {
        *sweep = Sweep::default();
        if let Some(at) = origin.filter(|at| sweeps && rect.contains(*at) && in_time_room(ctx, *at, rows)) {
            *sweep = Sweep { origin: Some(at), base: selection.to_vec(), add: shift, ..Sweep::default() };
        }
    }
    let (Some(start), Some(axis)) = (sweep.origin, axis) else { return None };
    if escape && sweep.active {
        let base = std::mem::take(&mut sweep.base);
        *sweep = Sweep::default();
        return Some(select(base));
    }
    if !down && !released {
        *sweep = Sweep::default();
        return None;
    }
    let pos = pos.unwrap_or(start);
    if !sweep.active && start.distance(pos) < START_DISTANCE {
        if released {
            *sweep = Sweep::default();
        }
        return None;
    }
    sweep.active = true;
    let area = Rect::from_two_pos(start, pos);
    let mut picked = if sweep.add { sweep.base.clone() } else { Vec::new() };
    for id in swept(seq, rows, axis, area) {
        if !picked.contains(&id) {
            picked.push(id);
        }
    }
    if released {
        *sweep = Sweep::default();
    } else {
        paint(ui, rect, area);
        ctx.request_repaint();
    }
    if sweep.sent.as_ref() == Some(&picked) || (!released && sweep.sent.is_none() && picked == selection) {
        return None;
    }
    if !released {
        sweep.sent = Some(picked.clone());
    }
    Some(select(picked))
}

fn select(ids: Vec<u64>) -> SelectionChange<ClipId> {
    if ids.is_empty() { SelectionChange::Clear } else { SelectionChange::Set(ids.into_iter().map(ClipId).collect()) }
}

/// The sweep's rect: a faint accent wash inside an accent edge.
fn paint(ui: &egui::Ui, clip: Rect, area: Rect) {
    let env = craft::ui::runtime::env::Env::of(ui);
    let edge = Color32::from(craft::theme::color::Srgba::from(env.tokens.tokens().color.accent.solid));
    let painter = ui.ctx().layer_painter(LayerId::new(Order::Foreground, ui.scope_id().with("maku.sweep"))).with_clip_rect(clip);
    painter.rect(area, 0.0, edge.gamma_multiply(0.14), Stroke::new(1.0, edge), StrokeKind::Inside);
}

pub mod model;
