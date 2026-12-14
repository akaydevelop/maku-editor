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
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::Icon;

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
    find_effect(id).map(|d| crate::i18n::t(d.name).to_string()).unwrap_or_else(|| id.to_string())
}

fn command_name(id: &str) -> String {
    filmcraft_engine::commands::command_specs()
        .iter()
        .find(|c| c.id == id)
        .map(|c| crate::i18n::t(c.label).trim_end_matches('…').to_string())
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

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 6.0))).id_salt("quick-tools"));
    let ui = &mut child;
    let buttons = app.session.prefs.quick_tools.buttons.clone();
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
                let r = crate::icons::button(ui, shown_icon(b), size, false, &t, &tip);
                if r.clicked() {
                    run = Some((n, shift));
                }
                app.auto.add(&format!("quickTools.button.{n}"), r.rect, &name);
            }
            let r = crate::icons::button(ui, Icon::Gear, size, false, &t, tl!("Choose the buttons (Settings › Quick Tools)"));
            if r.clicked() {
                let _ = crate::panels::settings::open(app, "quickTools");
            }
            app.auto.add("quickTools.settings", r.rect, tl!("Quick Tools settings"));
        });
        if buttons.is_empty() {
            ui.label(egui::RichText::new(tl!("No buttons: the gear adds some.")).color(t.text_dim).size(11.0));
        }
    });
    let Some((idx, shift)) = run else { return };
    let Some(b) = buttons.get(idx) else { return };
    match b.action.split_once(':') {
        Some(("command", id)) => {
            let ctx = ui.ctx().clone();
            if let Err(e) = crate::menus::invoke(app, &ctx, id, json!({})) {
                app.ui.status = e;
            }
        }
        Some(("effect", id)) => {
            let clips: Vec<u64> = app.session.state.selection.iter().map(|c| c.0).collect();
            if clips.is_empty() {
                app.ui.status = tl!("Select clips in the Timeline first").into();
                return;
            }
            let mut effects = vec![id.to_string()];
            if shift && let Some(m) = &b.modifier {
                effects.push(m.clone());
            }
            let label = format!("Apply {}", action_name(&b.action));
            app.session.begin_undo_group(Some(label));
            let mut failed = None;
            for e in effects {
                if let Err(err) = app.session.execute("effects.apply", json!({"clips": clips, "effect": e})) {
                    failed = Some(err.to_string());
                    break;
                }
            }
            let _ = app.session.end_undo_group(failed.is_some());
            if let Some(err) = failed {
                app.ui.status = err;
            }
        }
        _ => {}
    }
}

/// Settings ▸ Quick Tools: the buttons, on the draft's `quickTools.buttons`.
pub fn settings_page(app: &mut FilmcraftApp, ui: &mut egui::Ui, values: &mut Value) {
    let t = app.tokens;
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
                    crate::icons::paint(painter, icon_rect, shown_icon(b), if on { t.accent } else { t.icon });
                    let name = action_name(&b.action);
                    let galley = painter.layout(name.clone(), egui::FontId::proportional(12.0), ink, rect.width() - 40.0);
                    painter.galley(egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0), galley, ink);
                    if r.clicked() {
                        picked = n;
                    }
                    let r = crate::widgets::accessible_name(r, &name);
                    app.auto.add(&format!("settings.quickTools.{n}"), r.rect, &name);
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
                    crate::icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(15.0, 15.0)), *i, ink);
                    let r = r.on_hover_text(&name);
                    if r.clicked() {
                        b.icon = name.clone();
                    }
                    app.auto.add(&format!("settings.quickTools.{picked}.icon.{name}"), r.rect, &name);
                    if k % per_row == per_row - 1 {
                        ui.end_row();
                    }
                }
            });
            ui.add_space(8.0);
            field(ui, tl!("Action"));
            let c =
                crate::legacy_dropdown::Dropdown::from_id_salt(("qt-action", picked)).width(240.0).selected_text(action_name(&b.action)).show_ui(ui, |ui| {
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
                        if ui.selectable_label(b.action == a, crate::i18n::t(name)).clicked() {
                            b.action = a;
                        }
                    }
                });
            app.auto.add(&format!("settings.quickTools.{picked}.action"), c.response.rect, &action_name(&b.action));
            // Only an effect takes a second one on Shift-click: a command shows no such field.
            if b.action.starts_with("effect:") {
                ui.add_space(8.0);
                field(ui, tl!("Shift-click also adds"));
                let none = tl!("No second effect").to_string();
                let shown = b.modifier.as_deref().map(effect_name).unwrap_or_else(|| none.clone());
                let c = crate::legacy_dropdown::Dropdown::from_id_salt(("qt-mod", picked)).width(240.0).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(b.modifier.is_none(), &none).clicked() {
                        b.modifier = None;
                    }
                    for (id, name) in &effects {
                        if ui.selectable_label(b.modifier.as_deref() == Some(id), crate::i18n::t(name)).clicked() {
                            b.modifier = Some((*id).to_string());
                        }
                    }
                });
                app.auto.add(&format!("settings.quickTools.{picked}.modifier"), c.response.rect, tl!("Shift-click also adds"));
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
        app.auto.add("settings.quickTools.up", r.rect, tl!("Move Up"));
        let r = ui.add_enabled(picked + 1 < count, egui::Button::new(tl!("Move Down")));
        if r.clicked() {
            buttons.swap(picked, picked + 1);
            picked += 1;
        }
        app.auto.add("settings.quickTools.down", r.rect, tl!("Move Down"));
        let r = ui.add_enabled(count > 0, egui::Button::new(tl!("Remove")));
        if r.clicked() {
            buttons.remove(picked);
            picked = picked.min(buttons.len().saturating_sub(1));
        }
        app.auto.add("settings.quickTools.remove", r.rect, tl!("Remove"));
        ui.separator();
        let r = ui.button(tl!("Add Button"));
        if r.clicked() {
            buttons.push(QuickButton::default());
            picked = buttons.len() - 1;
        }
        app.auto.add("settings.quickTools.add", r.rect, tl!("Add Button"));
        let r = ui.button(tl!("Default Buttons")).on_hover_text(tl!("Back to the default buttons"));
        if r.clicked() {
            buttons = QuickToolsPrefs::default().buttons;
            picked = 0;
        }
        app.auto.add("settings.quickTools.reset", r.rect, tl!("Default Buttons"));
    });
    ui.data_mut(|d| d.insert_temp(picked_id, picked));
    if buttons != before {
        *slot = serde_json::to_value(&buttons).unwrap_or_default();
    }
}
