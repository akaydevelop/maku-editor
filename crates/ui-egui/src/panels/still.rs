//! Mod: while a sequence plays, a panel that nothing but the playhead could change repeats its last drawing instead of
//! laying out every widget again, as the Timeline does (`timeline::replay`). A full pass records what the panel painted
//! on its layer, tessellated once; a later pass replays it when the caller's `key` (what the panel shows) and the look
//! are the same, no input reached the window's panel, and the drawing is younger than [`REFRESH`], which catches what
//! arrives meanwhile (a thumbnail) without a key for it. Paused, or while a text field is being edited, the panel is
//! drawn as ever; an open accessibility tree is built every pass, so it is drawn then too.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::epaint::ClippedShape;
use egui::{LayerId, Rect};
use web_time::{Duration, Instant};

use crate::FilmcraftApp;

/// The longest a replay may stand in for a full pass.
const REFRESH: Duration = Duration::from_millis(500);

struct Recorded {
    key: u64,
    layer: LayerId,
    shapes: Vec<ClippedShape>,
    at: Instant,
}

/// Whether nothing in this pass could reach the panel: input in its rect, a drag, a text field in edit.
fn quiet(ctx: &egui::Context, rect: Rect) -> bool {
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
    input_quiet && !egui::DragAndDrop::has_any_payload(ctx) && !ctx.text_edit_focused()
}

/// The look and the place the drawing depends on, hashed with the caller's `key`.
fn full_key(app: &FilmcraftApp, ctx: &egui::Context, rect: Rect, key: u64) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    for v in [rect.min.x, rect.min.y, rect.max.x, rect.max.y, ctx.pixels_per_point()] {
        v.to_bits().hash(&mut h);
    }
    format!("{:?}", ctx.global_style().visuals).hash(&mut h);
    // The panel's colours, which a focus change fades (the dock's dimming of unfocused panels).
    format!("{:?}", app.tokens).hash(&mut h);
    ctx.fonts(|fonts| fonts.font_image_size()).hash(&mut h);
    h.finish()
}

/// Draws a panel with `draw`, or while a sequence plays and `key` is as it was, repeats the last drawing. `id` (its name and number) names the
/// panel's drawing, `rect` is its body.
pub(crate) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, id: (&str, u32), rect: Rect, key: u64, draw: impl FnOnce(&mut FilmcraftApp, &mut egui::Ui)) {
    let ctx = ui.ctx().clone();
    let slot = egui::Id::unique(("maku-still", id.0, id.1));
    if !app.playback.playing || ui.is_sizing_pass() || craft::ui::runtime::measure::active(&ctx) || std::env::var_os("MAKU_NO_STILL_REPLAY").is_some() {
        if !app.playback.playing {
            ctx.data_mut(|d| d.insert_temp(slot, None::<Arc<Recorded>>));
        }
        draw(app, ui);
        return;
    }
    let layer = ui.layer_id();
    let key = full_key(app, &ctx, rect, key);
    // An open accessibility tree is built every pass: replaying would drop the panel's nodes from it.
    let tree_open = ctx.accesskit_node_builder(ui.scope_id(), |_| ()).is_some();
    if !tree_open
        && let Some(last) = ctx.data(|d| d.get_temp::<Option<Arc<Recorded>>>(slot)).flatten()
        && last.key == key
        && last.layer == layer
        && last.at.elapsed() < REFRESH
        && quiet(&ctx, rect)
    {
        ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for clipped in &last.shapes {
                list.add(clipped.clip_rect, clipped.shape.clone());
            }
        });
        return;
    }
    ctx.data_mut(|d| d.insert_temp(slot, None::<Arc<Recorded>>));
    let from = ctx.graphics_mut(|graphics| graphics.entry(layer).next_idx().0);
    draw(app, ui);
    // Pointer over the panel: its next pass is a full one again, so nothing is kept for it.
    if tree_open || !quiet(&ctx, rect) {
        return;
    }
    let mut shapes = Vec::new();
    let whole = ctx.graphics(|graphics| {
        let Some(list) = graphics.get(layer) else { return true };
        for clipped in list.all_entries().skip(from) {
            // A shape moved after tessellation (an animated area) cannot be replayed as it was.
            if clipped.transform_after_tessellation != egui::emath::TSTransform::IDENTITY {
                return false;
            }
            super::timeline::replay::flatten(clipped, clipped.shape.clone(), &mut shapes);
        }
        true
    });
    if whole {
        let shapes = super::timeline::replay::tessellated(&ctx, shapes);
        ctx.data_mut(|d| d.insert_temp(slot, Some(Arc::new(Recorded { key, layer, shapes, at: Instant::now() }))));
    }
}
