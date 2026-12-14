//! Mod: Settings ▸ Re-Organize, the rule editor for the template the Project panel's
//! Re-Organize button applies (`project.reorganize`). FilmCraft's own take on a rule-based project
//! organiser: each rule matches what an item is, its extension, a piece of its name, whether it is
//! used and whether it is offline, and moves it to a bin and/or gives it a label.
//!
//! The rules are edited in the Settings draft (`organize.rules`) and saved with OK, like every
//! other preference. Automation ids: `settings.organize.preset.<n>`, `settings.organize.rule.<n>.
//! <kind|ext|name|unused|offline|bin|label|up|remove>`, `settings.organize.addRule`.

use egui::vec2;
use filmcraft_engine::organize::{KINDS, OrganizePrefs, Rule};
use filmcraft_project::Label;
use serde_json::Value;

use crate::FilmcraftApp;

fn rule(kind: &str, unused: Option<bool>, offline: Option<bool>, bin: &str, label: &str) -> Rule {
    Rule {
        kind: Some(kind.into()),
        extensions: Vec::new(),
        name_contains: None,
        unused,
        offline,
        bin: (!bin.is_empty()).then(|| bin.to_string()),
        label: (!label.is_empty()).then(|| label.to_string()),
    }
}

/// (name, hint, rules) of the starting points.
fn presets() -> Vec<(&'static str, &'static str, Vec<Rule>)> {
    vec![
        ("By Type", "Footage, audio, stills, sequences and graphics each in their own bin", OrganizePrefs::default().rules),
        (
            "Clean Up Unused",
            "Media that no sequence uses goes to an Unused bin",
            vec![
                rule("video", Some(true), None, "_Unused", "Brown"),
                rule("audio", Some(true), None, "_Unused", "Brown"),
                rule("image", Some(true), None, "_Unused", "Brown"),
            ],
        ),
        ("Flag Offline", "Offline media gets a label so it stands out", vec![rule("any", None, Some(true), "", "Rose")]),
    ]
}

fn kind_label(k: &str) -> &'static str {
    match k {
        "video" => "Video",
        "audio" => "Audio",
        "image" => "Still Image",
        "synthetic" => "Generated",
        "sequence" => "Sequence",
        "subclip" => "Subclip",
        "adjustment" => "Adjustment Layer",
        "script" => "Script",
        _ => "Any Item",
    }
}

/// A three-way filter button that cycles any → yes → no.
fn tri(app: &mut FilmcraftApp, ui: &mut egui::Ui, id: &str, v: &mut Option<bool>, labels: [&str; 3]) {
    let i = match v {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    let r = ui.selectable_label(v.is_some(), labels[i]).on_hover_text(tl!("Click to change"));
    if r.clicked() {
        *v = match v {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
    }
    app.auto.add(id, r.rect, labels[i]);
}

/// A text field over an optional string (empty = none).
fn opt_text(app: &mut FilmcraftApp, ui: &mut egui::Ui, id: &str, v: &mut Option<String>, width: f32, hint: &str, name: &str) {
    let mut s = v.clone().unwrap_or_default();
    let r = ui.add(egui::TextEdit::singleline(&mut s).desired_width(width).hint_text(hint));
    if r.changed() {
        *v = (!s.is_empty()).then_some(s);
    }
    app.auto.add(id, r.rect, name);
}

fn parse_ext(s: &str) -> Vec<String> {
    s.split([',', ' ', ';']).map(|e| e.trim().trim_start_matches('.')).filter(|e| !e.is_empty()).map(str::to_string).collect()
}

/// The rule editor, on the draft's `organize.rules`.
pub fn settings_page(app: &mut FilmcraftApp, ui: &mut egui::Ui, values: &mut Value) {
    let t = app.tokens;
    let Some(slot) = values.pointer_mut("/organize/rules") else { return };
    let mut rules: Vec<Rule> = serde_json::from_value(slot.clone()).unwrap_or_default();
    let before = rules.clone();
    ui.horizontal_wrapped(|ui| {
        ui.label(tl!("Start from:"));
        for (n, (name, hint, preset)) in presets().into_iter().enumerate() {
            let r = ui.button(crate::i18n::t(name)).on_hover_text(crate::i18n::t(hint));
            if r.clicked() {
                rules = preset;
            }
            app.auto.add(&format!("settings.organize.preset.{n}"), r.rect, crate::i18n::t(name));
        }
    });
    ui.add_space(4.0);
    let (mut remove, mut up) = (None, None);
    let ext_key = egui::Id::unique("organize-ext-text");
    let mut ext_text: Vec<String> = ui.data(|d| d.get_temp(ext_key)).unwrap_or_default();
    ext_text.resize(rules.len(), String::new());
    for (n, r) in rules.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).inner_margin(6.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(format!("{}", n + 1)).strong());
                let u =
                    ui.add_enabled_ui(n > 0, |ui| crate::icons::button(ui, crate::icons::Icon::ArrowUp, 18.0, false, &t, tl!("Check this rule earlier"))).inner;
                if n > 0 && u.clicked() {
                    up = Some(n);
                }
                app.auto.add(&format!("settings.organize.rule.{n}.up"), u.rect, tl!("Check this rule earlier"));
                let x = crate::icons::button(ui, crate::icons::Icon::Close, 18.0, false, &t, tl!("Remove this rule"));
                if x.clicked() {
                    remove = Some(n);
                }
                app.auto.add(&format!("settings.organize.rule.{n}.remove"), x.rect, tl!("Remove this rule"));
                let shown = r.kind.clone().unwrap_or_else(|| "any".into());
                let c = crate::legacy_dropdown::Dropdown::from_id_salt(("org-kind", n)).width(110.0).selected_text(crate::i18n::t(kind_label(&shown))).show_ui(
                    ui,
                    |ui| {
                        for k in KINDS {
                            if ui.selectable_label(shown == k, crate::i18n::t(kind_label(k))).clicked() {
                                r.kind = Some(k.to_string());
                            }
                        }
                    },
                );
                app.auto.add(&format!("settings.organize.rule.{n}.kind"), c.response.rect, tl!("Kind"));
                // extensions: the typed text stays as typed (spaces included) while it parses to the list
                let mut text = if parse_ext(&ext_text[n]) == r.extensions { ext_text[n].clone() } else { r.extensions.join(" ") };
                let e = ui.add(egui::TextEdit::singleline(&mut text).desired_width(80.0).hint_text(tl!("ext: mp4 mov")));
                if e.changed() {
                    r.extensions = parse_ext(&text);
                }
                ext_text[n] = text;
                app.auto.add(&format!("settings.organize.rule.{n}.ext"), e.rect, tl!("Extensions"));
                opt_text(app, ui, &format!("settings.organize.rule.{n}.name"), &mut r.name_contains, 90.0, tl!("name has…"), tl!("Name contains"));
                tri(app, ui, &format!("settings.organize.rule.{n}.unused"), &mut r.unused, [tl!("Used or not"), tl!("Unused"), tl!("Used")]);
                tri(app, ui, &format!("settings.organize.rule.{n}.offline"), &mut r.offline, [tl!("Online or not"), tl!("Offline"), tl!("Online")]);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("→");
                let w = (ui.available_width() - 130.0).clamp(60.0, 180.0);
                opt_text(app, ui, &format!("settings.organize.rule.{n}.bin"), &mut r.bin, w, tl!("bin, e.g. Footage/Drone"), tl!("Bin"));
                let none = tl!("No label");
                let shown = r.label.as_deref().map(|l| crate::i18n::t(l).to_string()).unwrap_or_else(|| none.to_string());
                let c = crate::legacy_dropdown::Dropdown::from_id_salt(("org-label", n)).width(110.0).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(r.label.is_none(), none).clicked() {
                        r.label = None;
                    }
                    for l in Label::ALL {
                        let col = {
                            let [r, g, b] = app.session.prefs.labels.rgb(l);
                            egui::Color32::from_rgb(r, g, b)
                        };
                        ui.horizontal(|ui| {
                            let (sw, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                            ui.painter().rect_filled(sw, 2.0, col);
                            if ui.selectable_label(r.label.as_deref() == Some(l.name()), crate::i18n::t(l.name())).clicked() {
                                r.label = Some(l.name().to_string());
                            }
                        });
                    }
                });
                app.auto.add(&format!("settings.organize.rule.{n}.label"), c.response.rect, tl!("Label"));
            });
            if r.bin.is_none() && r.label.is_none() {
                ui.label(egui::RichText::new(tl!("Give a bin or a label, or this rule does nothing.")).color(t.text_dim).size(10.5));
            }
        });
    }
    if let Some(n) = remove {
        rules.remove(n);
        ext_text.remove(n);
    }
    if let Some(n) = up.filter(|n| *n > 0 && *n < rules.len()) {
        rules.swap(n, n - 1);
        ext_text.swap(n, n - 1);
    }
    let r = ui.button(tl!("Add Rule"));
    if r.clicked() {
        rules.push(Rule { kind: Some("any".into()), ..Rule::default() });
    }
    app.auto.add("settings.organize.addRule", r.rect, tl!("Add Rule"));
    ui.data_mut(|d| d.insert_temp(ext_key, ext_text));
    if rules != before {
        *slot = serde_json::to_value(&rules).unwrap_or_default();
    }
}
