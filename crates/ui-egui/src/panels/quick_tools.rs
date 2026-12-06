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
    let (mut remove, mut up) = (None, None);
    for (n, b) in buttons.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            // icon picker: the button's icon opens a grid of icons
            let icon = shown_icon(b);
            let r = crate::icons::button(ui, icon, 26.0, true, &t, tl!("Choose the icon"));
            app.auto.add(&format!("settings.quickTools.{n}.icon"), r.rect, &icon_name(icon));
            egui::Popup::from_toggle_button_response(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                egui::Grid::new(("qt-icon-grid", n)).spacing(vec2(2.0, 2.0)).show(ui, |ui| {
                    for (k, i) in ICONS.iter().enumerate() {
                        let name = icon_name(*i);
                        let c = crate::icons::button(ui, *i, 26.0, *i == icon, &t, &name);
                        if c.clicked() {
                            b.icon = name.clone();
                            ui.close();
                        }
                        app.auto.add(&format!("settings.quickTools.{n}.icon.{name}"), c.rect, &name);
                        if k % 8 == 7 {
                            ui.end_row();
                        }
                    }
                });
            });
            let c = crate::legacy_dropdown::Dropdown::from_id_salt(("qt-action", n)).width(190.0).selected_text(action_name(&b.action)).show_ui(ui, |ui| {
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
            app.auto.add(&format!("settings.quickTools.{n}.action"), c.response.rect, &action_name(&b.action));
            if b.action.starts_with("effect:") {
                let none = tl!("No second effect").to_string();
                let shown = b.modifier.as_deref().map(effect_name).unwrap_or_else(|| none.clone());
                let c = crate::legacy_dropdown::Dropdown::from_id_salt(("qt-mod", n)).width(150.0).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(b.modifier.is_none(), &none).clicked() {
                        b.modifier = None;
                    }
                    for (id, name) in &effects {
                        if ui.selectable_label(b.modifier.as_deref() == Some(id), crate::i18n::t(name)).clicked() {
                            b.modifier = Some((*id).to_string());
                        }
                    }
                });
                app.auto.add(&format!("settings.quickTools.{n}.modifier"), c.response.rect, tl!("Shift-click also adds"));
            } else {
                b.modifier = None;
            }
            let u = ui.add_enabled_ui(n > 0, |ui| crate::icons::button(ui, Icon::ArrowUp, 20.0, false, &t, tl!("Move left"))).inner;
            if n > 0 && u.clicked() {
                up = Some(n);
            }
            app.auto.add(&format!("settings.quickTools.{n}.up"), u.rect, tl!("Move left"));
            let x = crate::icons::button(ui, Icon::Close, 20.0, false, &t, tl!("Remove this button"));
            if x.clicked() {
                remove = Some(n);
            }
            app.auto.add(&format!("settings.quickTools.{n}.remove"), x.rect, tl!("Remove this button"));
        });
    }
    if let Some(n) = remove {
        buttons.remove(n);
    }
    if let Some(n) = up.filter(|n| *n > 0 && *n < buttons.len()) {
        buttons.swap(n, n - 1);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let r = ui.button(tl!("Add Button"));
        if r.clicked() {
            buttons.push(QuickButton::default());
        }
        app.auto.add("settings.quickTools.add", r.rect, tl!("Add Button"));
        let r = ui.button(tl!("Default Buttons")).on_hover_text(tl!("Back to the default buttons"));
        if r.clicked() {
            buttons = QuickToolsPrefs::default().buttons;
        }
        app.auto.add("settings.quickTools.reset", r.rect, tl!("Default Buttons"));
    });
    if buttons != before {
        *slot = serde_json::to_value(&buttons).unwrap_or_default();
    }
}
