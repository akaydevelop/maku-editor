//! Mod: Dialogue Leveler panel, FilmCraft's native counterpart of a dialogue-levelling extension,
//! kept simple: pick what the audio is for, press Level. It rides the Volume of the selected audio
//! clips towards that style's level with `audio.levelDialogue` (one undo step); agents can pass
//! every setting to that command.
//!
//! Automation ids: `leveler.style.<dialogue|podcast|broadcast>`, `leveler.apply`.

use egui::{Rect, vec2};
use serde_json::{Value, json};

use crate::MakuPanelHost;

/// (id, name, what it is for, command parameters).
fn styles() -> [(&'static str, &'static str, &'static str, Value); 3] {
    [
        ("dialogue", "Video", "Speech in a film or online video (-18 dB)", json!({"targetDb": -18.0, "peakDb": -1.0})),
        ("podcast", "Podcast", "Voices that stay loud and even (-16 dB)", json!({"targetDb": -16.0, "peakDb": -1.0, "windowS": 3.0, "maxGainDb": 12.0})),
        (
            "broadcast",
            "TV",
            "Quieter, gentler levels for television (-23 dB)",
            json!({"targetDb": -23.0, "peakDb": -2.0, "windowS": 3.0, "maxGainDb": 10.0, "riseDbPerS": 2.0, "fallDbPerS": 12.0}),
        ),
    ]
}

#[derive(Clone, Default)]
struct LastRun(String);

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LevelerPrefs {
    style: String,
}

impl Default for LevelerPrefs {
    fn default() -> Self {
        Self { style: "dialogue".into() }
    }
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens();
    let ctx = ui.ctx().clone();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))).id_salt("dialogue-leveler"));
    let ui = &mut child;
    let key = egui::Id::unique("dialogue-leveler-style");
    let last_key = egui::Id::unique("dialogue-leveler-last");
    let mut prefs: LevelerPrefs = crate::panel_store::load(&ctx, app.session().prefs_path.as_deref(), "dialogue_leveler.json", key);
    let style = &mut prefs.style;
    let all = styles();
    let n = app.session().state.selection.len();
    let mut go = false;
    ui.label(tl!("Evens out speech: quiet lines come up, loud ones come down."));
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        for (id, name, hint, _) in &all {
            let r = ui.selectable_label(style == id, crate::t(name)).on_hover_text(crate::t(hint));
            if r.clicked() {
                *style = (*id).to_string();
            }
            app.auto_mut().add(&format!("leveler.style.{id}"), r.rect, crate::t(name));
        }
    });
    if let Some((_, _, hint, _)) = all.iter().find(|s| s.0 == *style) {
        ui.label(egui::RichText::new(crate::t(hint)).color(t.text_dim).size(11.0));
    }
    ui.add_space(8.0);
    let r = ui
        .add_enabled(n > 0, egui::Button::new(egui::RichText::new(tl!("Level Selected Clips")).strong()).min_size(vec2(180.0, 30.0)))
        .on_hover_text(tl!("Writes Volume keyframes on the selected audio clips (replacing their old ones); one undo step"));
    if r.clicked() {
        go = true;
    }
    app.auto_mut().add("leveler.apply", r.rect, tl!("Level Selected Clips"));
    if n == 0 {
        ui.label(egui::RichText::new(tl!("Select audio clips in the Timeline")).color(t.text_dim).size(11.0));
    }
    if let Some(LastRun(text)) = ui.data(|d| d.get_temp::<LastRun>(last_key)) {
        ui.add(egui::Label::new(egui::RichText::new(text).color(t.text_dim).size(11.0)).wrap());
    }
    let chosen_style = prefs.style.clone();
    crate::panel_store::save(&ctx, app.session().prefs_path.as_deref(), "dialogue_leveler.json", key, prefs);
    if go {
        let p = all.iter().find(|s| s.0 == chosen_style).map(|s| s.3.clone()).unwrap_or_else(|| json!({}));
        let ctx_done = ctx.clone();
        let res = app.run_heavy_status(
            "audio.levelDialogue",
            p,
            Box::new(move |r| {
                let text = match r {
                    Ok(v) => summary(v),
                    Err(e) => e.clone(),
                };
                ctx_done.data_mut(|d| d.insert_temp(last_key, LastRun(text.clone())));
                text
            }),
        );
        if let Err(e) = res {
            app.set_status(e.clone());
            ctx.data_mut(|d| d.insert_temp(last_key, LastRun(e)));
        }
    }
}

/// "2 clips levelled (+1.4 to +14.7 dB, 9 keyframes)".
fn summary(r: &Value) -> String {
    let clips = r["clips"].as_array().cloned().unwrap_or_default();
    let done: Vec<&Value> = clips.iter().filter(|c| c.get("keyframes").is_some()).collect();
    let skipped = clips.len() - done.len();
    let keys: u64 = done.iter().filter_map(|c| c["keyframes"].as_u64()).sum();
    let lo = done.iter().filter_map(|c| c["minGainDb"].as_f64()).fold(f64::INFINITY, f64::min);
    let hi = done.iter().filter_map(|c| c["maxGainDb"].as_f64()).fold(f64::NEG_INFINITY, f64::max);
    let mut s = tlf!("{n} clip(s) levelled ({lo} to {hi} dB, {k} keyframes)", n = done.len(), lo = format!("{lo:+.1}"), hi = format!("{hi:+.1}"), k = keys);
    if done.iter().any(|c| c["limitedAtVolumeMax"].as_bool() == Some(true)) {
        s.push_str("; ");
        s.push_str(tl!("some gain was capped at the Volume maximum (+15 dB)"));
    }
    if skipped > 0 {
        s.push_str("; ");
        s.push_str(&tlf!("{n} silent clip(s) skipped", n = skipped));
    }
    s
}
