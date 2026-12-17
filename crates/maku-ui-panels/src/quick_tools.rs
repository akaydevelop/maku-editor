//! Mod: Quick Tools panel, FilmCraft's native counterpart of a quick-tools bar extension: a row of
//! icon buttons, each running a command (the same as its menu item, so dialogs such as Nest… still
//! ask) or applying an effect to the selected clips (Shift-click also applies the button's second
//! effect). The buttons come from Settings ▸ Quick Tools (`quickTools.buttons`), which the gear
//! button at the end opens.
//!
//! Automation ids: `quickTools.button.<n>` (label: the action's name), `quickTools.settings`; on
//! the Settings page `settings.quickTools.<n>.<icon|action|modifier|up|remove>`,
//! `settings.quickTools.add`, `settings.quickTools.reset`.

use egui::{Rect, vec2};
use filmcraft_engine::quick_tools::{QuickButton, QuickToolsPrefs};
use filmcraft_project::{EffectKind, effect_defs, find_effect};
use filmcraft_time::Tick;
use filmcraft_ui_theme::icons::{self, Icon};
use filmcraft_ui_theme::legacy_dropdown;
use serde_json::{Value, json};

use crate::MakuPanelHost;

/// Commands a button can run (create items and everyday edits).
const COMMANDS: [&str; 18] = [
    "file.newSequence",
    "file.newAdjustmentLayer",
    "file.newColorMatte",
    "file.newBin",
    "graphics.newText",
    "clip.nest",
    "clip.insertFrameHoldSegment",
    "clip.makeSubclip",
    "clip.speedDuration",
    "sequence.addEdit",
    "sequence.addEditAllTracks",
    "sequence.lift",
    "sequence.extract",
    "sequence.matchFrame",
    "markers.add",
    "edit.duplicate",
    "frames.copyFrame",
    "project.reorganize",
];

/// Icons a button can show.
const ICONS: [Icon; 40] = [
    Icon::Sequence,
    Icon::Adjust,
    Icon::Square,
    Icon::Type,
    Icon::Nest,
    Icon::FreezeFrame,
    Icon::Folder,
    Icon::Film,
    Icon::Razor,
    Icon::Lift,
    Icon::Extract,
    Icon::Marker,
    Icon::Camera,
    Icon::Copy,
    Icon::Paste,
    Icon::Automate,
    Icon::Clock,
    Icon::Stopwatch,
    Icon::Glow,
    Icon::Shake,
    Icon::Bounce,
    Icon::Waves,
    Icon::Distort,
    Icon::Blur,
    Icon::Shadow,
    Icon::Palette,
    Icon::Sparkle,
    Icon::Fx,
    Icon::Sun,
    Icon::Moon,
    Icon::Star,
    Icon::Eye,
    Icon::Speaker,
    Icon::Mic,
    Icon::Audio,
    Icon::Image,
    Icon::Captions,
    Icon::Link,
    Icon::Grid,
    Icon::Wrench,
];

fn icon_of(name: &str) -> Option<Icon> {
    serde_json::from_value(json!(name)).ok()
}

fn icon_name(i: Icon) -> String {
    serde_json::to_value(i).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// The icon a button shows: its own, else one that fits its action.
fn shown_icon(b: &QuickButton) -> Icon {
    icon_of(&b.icon).unwrap_or(if b.action.starts_with("command:") { Icon::Wrench } else { Icon::Fx })
}

fn effect_name(id: &str) -> String {
    find_effect(id).map(|d| crate::t(d.name).to_string()).unwrap_or_else(|| id.to_string())
}

fn command_name(id: &str) -> String {
    filmcraft_engine::commands::command_specs()
        .iter()
        .find(|c| c.id == id)
        .map(|c| crate::t(c.label).trim_end_matches('…').to_string())
        .unwrap_or_else(|| id.to_string())
}

/// "Glow+" or "New Sequence", for tooltips and lists.
fn action_name(action: &str) -> String {
    match action.split_once(':') {
        Some(("command", id)) => command_name(id),
        Some(("effect", id)) => effect_name(id),
        _ => action.to_string(),
    }
}

/// Effects a button can apply: every video and audio effect a clip can take.
fn effect_choices() -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&str, &str)> =
        effect_defs().iter().filter(|d| matches!(d.kind, EffectKind::Video | EffectKind::Audio) && !d.intrinsic).map(|d| (d.id, d.name)).collect();
    v.sort_by(|a, b| a.1.cmp(b.1));
    v
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 6.0))).id_salt("quick-tools"));
    let ui = &mut child;
    let buttons = app.session().prefs.quick_tools.buttons.clone();
    let shift = ui.input(|i| i.modifiers.shift);
    let mut run: Option<(usize, bool)> = None;
    let size = 30.0;
    egui::ScrollArea::vertical().id_salt("quick-tools-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (n, b) in buttons.iter().enumerate() {
                let name = action_name(&b.action);
                let tip = match &b.modifier {
                    Some(m) if b.action.starts_with("effect:") => tlf!("{name} — Shift-click also adds {second}", name, second = effect_name(m)),
                    _ => name.clone(),
                };
                let r = icons::button(ui, shown_icon(b), size, false, &t, &tip);
                if r.clicked() {
                    run = Some((n, shift));
                }
                app.auto_mut().add(&format!("quickTools.button.{n}"), r.rect, &name);
            }
            let r = icons::button(ui, Icon::Gear, size, false, &t, tl!("Choose the buttons (Settings › Quick Tools)"));
            if r.clicked() {
                app.open_settings("quickTools");
            }
            app.auto_mut().add("quickTools.settings", r.rect, tl!("Quick Tools settings"));
        });
        if buttons.is_empty() {
            ui.label(egui::RichText::new(tl!("No buttons: the gear adds some.")).color(t.text_dim).size(11.0));
        }
    });
    let Some((idx, shift)) = run else { return };
    let Some(b) = buttons.get(idx) else { return };
    match b.action.split_once(':') {
        Some(("command", id)) => {
            if matches!(id, "file.newAdjustmentLayer" | "file.newColorMatte" | "graphics.newText")
                && let Some(place) = selection_placement(app)
            {
                run_smart_generator(app, id, &b.action, place);
                return;
            }
            let ctx = ui.ctx().clone();
            if let Err(e) = app.invoke_menu(&ctx, id, json!({})) {
                app.set_status(e);
            }
        }
        Some(("effect", id)) => {
            let clips: Vec<u64> = app.session().state.selection.iter().map(|c| c.0).collect();
            if clips.is_empty() {
                app.set_status(tl!("Select clips in the Timeline first").into());
                return;
            }
            let mut effects = vec![id.to_string()];
            if shift && let Some(m) = &b.modifier {
                effects.push(m.clone());
            }
            let label = format!("Apply {}", action_name(&b.action));
            app.session_mut().begin_undo_group(Some(label));
            let mut failed = None;
            for e in effects {
                if let Err(err) = app.session_mut().execute("effects.apply", json!({"clips": clips, "effect": e})) {
                    failed = Some(err.to_string());
                    break;
                }
            }
            let _ = app.session_mut().end_undo_group(failed.is_some());
            if let Some(err) = failed {
                app.set_status(err);
            }
        }
        _ => {}
    }
}

/// Settings ▸ Quick Tools: the buttons, on the draft's `quickTools.buttons`.
pub fn settings_page(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, values: &mut Value) {
    let t = app.tokens();
    let Some(slot) = values.pointer_mut("/quickTools/buttons") else { return };
    let mut buttons: Vec<QuickButton> = serde_json::from_value(slot.clone()).unwrap_or_default();
    let before = buttons.clone();
    let effects = effect_choices();
    // The button the detail edits, kept between passes.
    let picked_id = egui::Id::unique("maku.quickTools.picked");
    let mut picked = ui.data(|d| d.get_temp::<usize>(picked_id)).unwrap_or(0).min(buttons.len().saturating_sub(1));

    ui.horizontal_top(|ui| {
        // ---- the list: one row per button, in the bar's order
        let list_w = 170.0;
        ui.allocate_ui_with_layout(vec2(list_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(list_w);
            let frame = egui::Frame::new().stroke(egui::Stroke::new(1.0, t.separator)).corner_radius(t.radius_sm).inner_margin(egui::Margin::same(1));
            frame.show(ui, |ui| {
                ui.set_width(list_w - 2.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if buttons.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(tl!("No buttons")).color(t.text_dim));
                    ui.add_space(6.0);
                }
                for (n, b) in buttons.iter().enumerate() {
                    let (rect, r) = ui.allocate_exact_size(vec2(list_w - 2.0, 28.0), egui::Sense::click());
                    let on = n == picked;
                    let k = ui.ctx().animate_bool_with_time(egui::Id::unique(("maku.quickTools.row", n)), on, 0.12);
                    let painter = ui.painter();
                    if r.hovered() && !on {
                        painter.rect_filled(rect, 0.0, t.hover);
                    }
                    if k > 0.0 {
                        painter.rect_filled(rect, 0.0, t.accent.gamma_multiply(0.16 * k));
                        painter.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, t.accent.gamma_multiply(k));
                    }
                    let icon_rect = Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), vec2(16.0, 16.0));
                    let ink = if on { t.text } else { t.text_dim };
                    icons::paint(painter, icon_rect, shown_icon(b), if on { t.accent } else { t.icon });
                    let name = action_name(&b.action);
                    let galley = painter.layout(name.clone(), egui::FontId::proportional(12.0), ink, rect.width() - 40.0);
                    painter.galley(egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0), galley, ink);
                    if r.clicked() {
                        picked = n;
                    }
                    let r = crate::accessible_name(r, &name);
                    app.auto_mut().add(&format!("settings.quickTools.{n}"), r.rect, &name);
                }
            });
        });
        ui.add_space(12.0);

        // ---- the detail of the picked button
        let Some(b) = buttons.get_mut(picked) else { return };
        ui.vertical(|ui| {
            let field = |ui: &mut egui::Ui, text: &str| {
                ui.label(egui::RichText::new(text).size(11.0).color(t.text_dim));
            };
            field(ui, tl!("Icon"));
            let icon = shown_icon(b);
            let per_row = (((ui.available_width() + 4.0) / 32.0).floor() as usize).clamp(6, 12);
            egui::Grid::new("maku.quickTools.icons").spacing(vec2(4.0, 4.0)).min_col_width(28.0).show(ui, |ui| {
                for (k, i) in ICONS.iter().enumerate() {
                    let name = icon_name(*i);
                    let on = *i == icon;
                    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 26.0), egui::Sense::click());
                    let fill = if on {
                        t.accent
                    } else if r.hovered() {
                        t.hover
                    } else {
                        t.control_surface
                    };
                    ui.painter().rect_filled(rect, t.radius_sm, fill);
                    let ink = if on { t.panel_bg } else { t.icon };
                    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(15.0, 15.0)), *i, ink);
                    let r = r.on_hover_text(&name);
                    if r.clicked() {
                        b.icon = name.clone();
                    }
                    app.auto_mut().add(&format!("settings.quickTools.{picked}.icon.{name}"), r.rect, &name);
                    if k % per_row == per_row - 1 {
                        ui.end_row();
                    }
                }
            });
            ui.add_space(8.0);
            field(ui, tl!("Action"));
            let c = legacy_dropdown::Dropdown::from_id_salt(("qt-action", picked)).width(240.0).selected_text(action_name(&b.action)).show_ui(ui, |ui| {
                ui.label(egui::RichText::new(tl!("Commands")).strong());
                for id in COMMANDS {
                    let a = format!("command:{id}");
                    if ui.selectable_label(b.action == a, command_name(id)).clicked() {
                        b.action = a;
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new(tl!("Effects")).strong());
                for (id, name) in &effects {
                    let a = format!("effect:{id}");
                    if ui.selectable_label(b.action == a, crate::t(name)).clicked() {
                        b.action = a;
                    }
                }
            });
            app.auto_mut().add(&format!("settings.quickTools.{picked}.action"), c.response.rect, &action_name(&b.action));
            // Only an effect takes a second one on Shift-click: a command shows no such field.
            if b.action.starts_with("effect:") {
                ui.add_space(8.0);
                field(ui, tl!("Shift-click also adds"));
                let none = tl!("No second effect").to_string();
                let shown = b.modifier.as_deref().map(effect_name).unwrap_or_else(|| none.clone());
                let c = legacy_dropdown::Dropdown::from_id_salt(("qt-mod", picked)).width(240.0).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(b.modifier.is_none(), &none).clicked() {
                        b.modifier = None;
                    }
                    for (id, name) in &effects {
                        if ui.selectable_label(b.modifier.as_deref() == Some(id), crate::t(name)).clicked() {
                            b.modifier = Some((*id).to_string());
                        }
                    }
                });
                app.auto_mut().add(&format!("settings.quickTools.{picked}.modifier"), c.response.rect, tl!("Shift-click also adds"));
            } else {
                b.modifier = None;
            }
        });
    });

    // ---- the picked button's order and removal, then the list's own actions
    ui.add_space(8.0);
    let count = buttons.len();
    ui.horizontal(|ui| {
        let r = ui.add_enabled(picked > 0 && count > 0, egui::Button::new(tl!("Move Up")));
        if r.clicked() {
            buttons.swap(picked, picked - 1);
            picked -= 1;
        }
        app.auto_mut().add("settings.quickTools.up", r.rect, tl!("Move Up"));
        let r = ui.add_enabled(picked + 1 < count, egui::Button::new(tl!("Move Down")));
        if r.clicked() {
            buttons.swap(picked, picked + 1);
            picked += 1;
        }
        app.auto_mut().add("settings.quickTools.down", r.rect, tl!("Move Down"));
        let r = ui.add_enabled(count > 0, egui::Button::new(tl!("Remove")));
        if r.clicked() {
            buttons.remove(picked);
            picked = picked.min(buttons.len().saturating_sub(1));
        }
        app.auto_mut().add("settings.quickTools.remove", r.rect, tl!("Remove"));
        ui.separator();
        let r = ui.button(tl!("Add Button"));
        if r.clicked() {
            buttons.push(QuickButton::default());
            picked = buttons.len() - 1;
        }
        app.auto_mut().add("settings.quickTools.add", r.rect, tl!("Add Button"));
        let r = ui.button(tl!("Default Buttons")).on_hover_text(tl!("Back to the default buttons"));
        if r.clicked() {
            buttons = QuickToolsPrefs::default().buttons;
            picked = 0;
        }
        app.auto_mut().add("settings.quickTools.reset", r.rect, tl!("Default Buttons"));
    });
    ui.data_mut(|d| d.insert_temp(picked_id, picked));
    if buttons != before {
        *slot = serde_json::to_value(&buttons).unwrap_or_default();
    }
}

/// Runs a Quick Tools generator (`file.newAdjustmentLayer`, `file.newColorMatte`, `graphics.newText`)
/// spanning the currently selected timeline clips on the first free video track above them.
fn run_smart_generator(app: &mut impl MakuPanelHost, id: &str, action: &str, place: (Tick, Tick, usize, bool)) {
    let (start, end, track_idx, need_new_track) = place;
    let label = format!("Add {}", action_name(action));
    let dur = end - start;
    let secs = dur.seconds().max(0.01);
    app.session_mut().begin_undo_group(Some(label));
    let res = (|| -> Result<(), String> {
        if need_new_track {
            app.session_mut().execute("sequence.addTracks", json!({"video": 1})).map_err(|e| e.to_string())?;
        }
        let track_name = format!("V{}", track_idx + 1);
        match id {
            "file.newAdjustmentLayer" | "file.newColorMatte" => {
                let created = app.session_mut().execute(id, json!({"seconds": secs})).map_err(|e| e.to_string())?;
                let item_id = created["item"].as_u64().ok_or_else(|| format!("{id} returned no item"))?;
                app.session_mut()
                    .execute("timeline.place", json!({"item": item_id, "track": track_name, "time": start.0, "duration": dur.0}))
                    .map_err(|e| e.to_string())?;
            }
            "graphics.newText" => {
                app.session_mut()
                    .execute("graphics.newText", json!({"text": "New Text", "newClip": true, "seconds": secs, "track": track_idx, "time": start.0}))
                    .map_err(|e| e.to_string())?;
            }
            _ => {}
        }
        Ok(())
    })();
    let _ = app.session_mut().end_undo_group(res.is_err());
    if let Err(err) = res {
        app.set_status(err);
    }
}

/// Computes `(min_start, max_end, track_idx, need_new_track)` from the active sequence's selected
/// timeline clips, returning `None` when nothing valid is selected so callers fall back to playhead
/// placement.
fn selection_placement(app: &impl MakuPanelHost) -> Option<(Tick, Tick, usize, bool)> {
    let s = app.session();
    if s.state.selection.is_empty() {
        return None;
    }
    let seq = s.active_sequence()?;
    let mut min_start: Option<Tick> = None;
    let mut max_end: Option<Tick> = None;
    let mut max_v_track: Option<usize> = None;
    for &clip_id in &s.state.selection {
        if let Some((track_id, it)) = seq.find_item(clip_id) {
            let st = it.start;
            let en = it.end();
            min_start = Some(min_start.map_or(st, |m| m.min(st)));
            max_end = Some(max_end.map_or(en, |m| m.max(en)));
            if let Some(vi) = seq.video_tracks.iter().position(|t| t.id == track_id) {
                max_v_track = Some(max_v_track.map_or(vi, |m| m.max(vi)));
            }
        }
    }
    let (Some(start), Some(end)) = (min_start, max_end) else {
        return None;
    };
    if end <= start {
        return None;
    }
    let search_from = match max_v_track {
        Some(vi) => vi + 1,
        None => 0,
    };
    let chosen = (search_from..seq.video_tracks.len()).find(|&idx| {
        let track = &seq.video_tracks[idx];
        !track.locked && !track.items.iter().any(|it| it.start < end && it.end() > start)
    });
    match chosen {
        Some(idx) => Some((start, end, idx, false)),
        None => Some((start, end, seq.video_tracks.len(), true)),
    }
}
